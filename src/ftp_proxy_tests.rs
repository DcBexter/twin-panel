use super::*;

/// A SOCKS4a firewall server on 127.0.0.1: each connection gets its request, reports the user id and
/// the target it was asked for, then the bytes are relayed to that target. (The control and the data connection both come.)
fn socks4_server() -> (u16, std::sync::mpsc::Receiver<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for c in listener.incoming() {
            let (tx, mut c) = (tx.clone(), c.unwrap());
            std::thread::spawn(move || {
                let mut head = [0u8; 8];
                c.read_exact(&mut head).unwrap();
                // the user id and the host name, each ends with a NUL
                let mut rest = Vec::new();
                let mut nuls = 0;
                while nuls < 2 {
                    let mut b = [0u8];
                    c.read_exact(&mut b).unwrap();
                    nuls += usize::from(b[0] == 0);
                    rest.push(b[0]);
                }
                assert_eq!((head[0], head[1], &head[4..8]), (4, 1, &[0, 0, 0, 1][..]));
                let target_port = u16::from_be_bytes([head[2], head[3]]);
                let text = String::from_utf8_lossy(&rest).to_string();
                let mut parts = text.split('\0');
                let (user, host) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
                tx.send(format!("{user} {host}:{target_port}")).unwrap();
                let target = TcpStream::connect((host, target_port)).unwrap();
                c.write_all(&[0, 90, 0, 0, 0, 0, 0, 0]).unwrap();
                let (mut up, mut down) = (c.try_clone().unwrap(), target.try_clone().unwrap());
                std::thread::spawn(move || {
                    let _ = std::io::copy(&mut up, &mut down);
                    let _ = down.shutdown(std::net::Shutdown::Write);
                });
                let _ = std::io::copy(&mut target.try_clone().unwrap(), &mut c);
                // the other handle of the socket keeps it open: the end must be sent on purpose
                let _ = c.shutdown(std::net::Shutdown::Write);
            });
        }
    });
    (port, rx)
}

#[test]
fn an_ftp_connection_goes_through_socks4a() {
    let (ftp_port, _fs) = fake_server(&[("/a.txt", b"x")]);
    let (proxy_port, seen) = socks4_server();
    let proxy = Proxy {
        kind: ProxyKind::Socks4,
        host: "127.0.0.1".into(),
        port: proxy_port,
        user: "me".into(),
        pass: String::new(),
    };
    let conf = Conf { proxy: Some(proxy), ..Default::default() };
    let mut ftp = Ftp::connect("127.0.0.1", ftp_port, "user", "secret", conf, &AtomicBool::new(false)).unwrap();
    assert_eq!(seen.recv().unwrap(), format!("me 127.0.0.1:{ftp_port}"));
    // the listing needs its own (data) connection, through the firewall too
    assert_eq!(ftp.list("/").unwrap().len(), 1);
    assert!(seen.recv().unwrap().starts_with("me 127.0.0.1:"));
}

#[test]
fn chmod_and_the_raw_command_talk_to_the_server() {
    let (port, fs) = fake_server(&[("/pub/a.txt", b"hello")]);
    fs.lock().unwrap().insert("/.seen".into(), Some(Vec::new()));
    let mut ftp = Ftp::connect("127.0.0.1", port, "user", "secret", Conf::default(), &AtomicBool::new(false)).unwrap();
    ftp.chmod("/pub/a.txt", 0o640).unwrap();
    assert!(ftp.chmod("/pub/none", 0o600).is_err());
    assert_eq!(ftp.raw("OPTS UTF8 ON").unwrap(), "200 ok");
    // a command with a data connection would hang the talk: it is refused before anything is sent
    assert!(ftp.raw("list").is_err());
    let seen = fs.lock().unwrap()["/.seen"].clone().unwrap();
    let seen = String::from_utf8_lossy(&seen).to_string();
    assert!(seen.contains("SITE CHMOD 640 /pub/a.txt\n"), "{seen}");
    assert!(!seen.to_ascii_uppercase().contains("LIST"), "{seen}");
}

#[test]
fn mlsd_times_are_utc_links_and_modes_are_read() {
    let it = parse_mlsd("type=file;size=5;modify=20200112143300;unix.mode=0640; a.txt", 0).unwrap();
    assert_eq!((it.name.as_str(), it.is_dir, it.size, it.mode), ("a.txt", false, 5, Some(0o640)));
    // 14:33:00 UTC is this Unix time
    assert_eq!(it.mtime, 1_578_839_580);
    // a server 60 minutes ahead sends 15:33 for the same moment
    assert_eq!(parse_mlsd("type=file;modify=20200112153300; b", 60).unwrap().mtime, 1_578_839_580);
    let link = parse_mlsd("type=OS.unix=slink:/pub/x; lnk", 0).unwrap();
    assert_eq!((link.name.as_str(), link.is_dir, link.link.as_deref()), ("lnk", false, Some("/pub/x")));
    assert!(parse_mlsd("type=cdir; .", 0).is_none());
}

#[test]
fn listing_rights_and_links_are_read() {
    let (y, m) = (2024, 6);
    let l = parse_line("lrwxrwxrwx 1 o g 11 Jan 12 2020 link name -> some/target dir", y, m).unwrap();
    assert_eq!(l.link.as_deref(), Some("some/target dir"));
    let f = parse_line("-rw-r--r-- 1 o g 123 Jan 12 2020 file", y, m).unwrap();
    assert_eq!((f.mode, f.link), (Some(0o644), None));
    // s counts as execute, a capital S does not
    assert_eq!(parse_line("drwsr-xr-t 2 o g 4096 Jan 12 2020 d", y, m).unwrap().mode, Some(0o755));
    assert_eq!(parse_line("-rwSr--r-- 1 o g 1 Jan 12 2020 f", y, m).unwrap().mode, Some(0o644));
}

/// Logs in through a firewall server that speaks FTP; returns what it was told. `answers` in order, "230 ok" after them.
fn told_to_proxy(kind: ProxyKind, answers: &'static [&'static str]) -> (bool, Vec<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || {
        let mut w = listener.accept().unwrap().0;
        let rd = BufReader::new(w.try_clone().unwrap());
        w.write_all(b"220 firewall\r\n").unwrap();
        let mut said = Vec::new();
        for (n, line) in rd.lines().map_while(Result::ok).enumerate() {
            said.push(line);
            if w.write_all(format!("{}\r\n", answers.get(n).unwrap_or(&"230 ok")).as_bytes()).is_err() {
                break;
            }
        }
        said
    });
    let proxy = Proxy { kind, host: "127.0.0.1".into(), port, user: "fw".into(), pass: "gate".into() };
    let conf = Conf { proxy: Some(proxy), ..Default::default() };
    let ftp = Ftp::connect("files.example", 2121, "me", "secret", conf, &AtomicBool::new(false));
    let ok = ftp.is_ok();
    drop(ftp);
    (ok, server.join().unwrap())
}

#[test]
fn firewall_servers_with_a_login_get_the_server_named() {
    let all = &["331 pass", "230 in", "331 pass", "230 in"];
    let (ok, said) = told_to_proxy(ProxyKind::User, all);
    assert!(ok);
    assert_eq!(said[..4], ["USER fw", "PASS gate", "USER me@files.example:2121", "PASS secret"]);
    let more = &["331 pass", "230 in", "220 connected", "331 pass", "230 in"];
    for (kind, word) in [(ProxyKind::Site, "SITE"), (ProxyKind::Open, "OPEN")] {
        let (ok, said) = told_to_proxy(kind, more);
        assert!(ok);
        assert_eq!(
            said[..5],
            ["USER fw", "PASS gate", &format!("{word} files.example:2121"), "USER me", "PASS secret"]
        );
    }
    // what is to be encrypted does not go this way, and the firewall does not even hear of it
    for kind in [ProxyKind::User, ProxyKind::Site, ProxyKind::Open] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();
        let proxy = Proxy { kind, host: "127.0.0.1".into(), port, user: "fw".into(), pass: "gate".into() };
        let conf = Conf { tls: true, proxy: Some(proxy), ..Default::default() };
        assert!(Ftp::connect("127.0.0.1", 21, "me", "secret", conf, &AtomicBool::new(false)).is_err());
        assert!(listener.accept().is_err());
    }
    // the firewall does not go there: the server's login stays here
    let (ok, said) = told_to_proxy(ProxyKind::Site, &["331 pass", "230 in", "500 no"]);
    assert!(!ok && !said.iter().any(|l| l.contains("secret") || l == "USER me"), "{said:?}");
}
