use super::*;
use rustls::{pki_types::PrivatePkcs8KeyDer, RootCertStore, ServerConfig, ServerConnection, StreamOwned};
use std::io::Cursor;

fn accept(listener: &TcpListener) -> TcpStream {
    listener.set_nonblocking(true).unwrap();
    let until = Instant::now() + Duration::from_secs(8);
    loop {
        match listener.accept() {
            Ok((s, _)) => {
                s.set_nonblocking(false).unwrap();
                s.set_read_timeout(Some(IO_TIMEOUT)).unwrap();
                s.set_write_timeout(Some(IO_TIMEOUT)).unwrap();
                return s;
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock && Instant::now() < until => {
                std::thread::sleep(Duration::from_millis(5))
            }
            Err(e) => panic!("{e}"),
        }
    }
}

fn greeting(listener: &TcpListener) -> TcpStream {
    let mut socket = accept(listener);
    socket.write_all(b"220 test\r\n").unwrap();
    let mut auth = [0; 10];
    socket.read_exact(&mut auth).unwrap();
    assert_eq!(&auth, b"AUTH TLS\r\n");
    socket
}

#[test]
fn ftps_never_logs_in_after_tls_refusal() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || {
        let mut socket = greeting(&listener);
        socket.write_all(b"500 TLS unavailable\r\n").unwrap();
        assert_eq!(socket.read(&mut [0; 16]).unwrap(), 0);
    });
    let conf = Conf { tls: true, ..Conf::default() };
    assert!(Ftp::open("127.0.0.1", port, "example", "test", conf).is_err());
    server.join().unwrap();
}

#[test]
fn ftps_verifies_certificate_and_encrypts_login_download_and_upload() {
    let cert = rcgen::generate_simple_self_signed(vec!["127.0.0.1".into()]).unwrap();
    let mut roots = RootCertStore::empty();
    roots.add(cert.cert.der().clone()).unwrap();
    let server_config = Arc::new(
        ServerConfig::builder_with_provider(transport::crypto())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(
                vec![cert.cert.der().clone()],
                PrivatePkcs8KeyDer::from(cert.signing_key.serialize_der()).into(),
            )
            .unwrap(),
    );
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || {
        let tls = |socket| StreamOwned::new(ServerConnection::new(server_config.clone()).unwrap(), socket);
        for _ in 0..2 {
            let mut socket = greeting(&listener);
            socket.write_all(b"234 TLS\r\n").unwrap();
            assert!(tls(socket).read(&mut [0; 64]).is_err());
        }
        let mut socket = greeting(&listener);
        socket.write_all(b"234 TLS\r\n").unwrap();
        let mut control = BufReader::new(tls(socket));
        let mut exchange = |cmd: &str, reply: &str| {
            let mut line = String::new();
            if !cmd.is_empty() {
                control.read_line(&mut line).unwrap();
                assert_eq!(line.trim_end(), cmd);
            }
            writeln!(control.get_mut(), "{reply}\r").unwrap();
            control.get_mut().flush().unwrap();
        };
        for (cmd, reply) in [
            ("USER example", "331 login"),
            ("PASS test", "230 OK"),
            ("PBSZ 0", "200 OK"),
            ("PROT P", "200 OK"),
            ("OPTS UTF8 ON", "200 OK"),
            ("TYPE I", "200 OK"),
        ] {
            exchange(cmd, reply);
        }
        for transfer in ["RETR /file", "STOR /copy"] {
            let data_listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let port = data_listener.local_addr().unwrap().port();
            exchange("PASV", &format!("227 (127,0,0,1,{},{})", port >> 8, port & 255));
            let socket = accept(&data_listener);
            exchange(transfer, "150 opening");
            let mut data = tls(socket);
            if transfer.starts_with("RETR") {
                data.write_all(b"test bytes").unwrap();
                data.conn.send_close_notify();
                data.flush().unwrap();
            } else {
                let mut copy = Vec::new();
                data.read_to_end(&mut copy).unwrap();
                assert_eq!(copy, b"test bytes");
                data.conn.send_close_notify();
                data.flush().unwrap();
            }
            drop(data);
            // The final 226 is sent before the next command.
            exchange("", "226 done");
        }
    });
    let conf = Conf { tls: true, ..Conf::default() };
    let host = "127.0.0.1";
    assert!(Ftp::open(host, port, "example", "test", conf.clone()).is_err());
    let wrong = Security::with_roots("wrong.example", roots.clone(), &Trust::default()).unwrap();
    assert!(Ftp::open_channel(host, port, "example", "test", conf.clone(), Some(wrong)).is_err());
    let security = Security::with_roots(host, roots, &Trust::default()).unwrap();
    let mut ftp = Ftp::open_channel(host, port, "example", "test", conf, Some(security)).unwrap();
    let mut bytes = vec![];
    ftp.get("/file", &mut bytes, None).unwrap();
    assert_eq!(bytes, b"test bytes");
    ftp.put_at("/copy", &mut Cursor::new(bytes), 0).unwrap();
    server.join().unwrap();
}

/// What a server needs for TLS, and its certificate's SHA-256; `ask` = it wants a client certificate from that authority.
fn server_side(ask: Option<RootCertStore>) -> (Arc<ServerConfig>, String) {
    let cert = rcgen::generate_simple_self_signed(vec!["127.0.0.1".into()]).unwrap();
    let print = <sha2::Sha256 as sha2::Digest>::digest(cert.cert.der()).iter().map(|b| format!("{b:02x}")).collect();
    let make = ServerConfig::builder_with_provider(transport::crypto()).with_safe_default_protocol_versions().unwrap();
    let make = match ask {
        Some(roots) => {
            let check =
                rustls::server::WebPkiClientVerifier::builder_with_provider(Arc::new(roots), transport::crypto());
            make.with_client_cert_verifier(check.build().unwrap())
        }
        None => make.with_no_client_auth(),
    };
    let key = PrivatePkcs8KeyDer::from(cert.signing_key.serialize_der()).into();
    (Arc::new(make.with_single_cert(vec![cert.cert.der().clone()], key).unwrap()), print)
}

/// A server that begins with TLS at once and takes one login per connection. Returns its port, its certificate's
/// SHA-256, and what each connection came to.
fn implicit_server(ask: Option<RootCertStore>) -> (u16, String, std::sync::mpsc::Receiver<bool>) {
    let (config, print) = server_side(ask);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for s in listener.incoming().flatten() {
            let mut io = BufReader::new(StreamOwned::new(ServerConnection::new(config.clone()).unwrap(), s));
            let mut talk = || -> io::Result<bool> {
                io.get_mut().write_all(b"220 hello\r\n")?;
                let mut line = String::new();
                while io.read_line(&mut line)? > 0 {
                    let answer: &[u8] = if line.starts_with("USER") { b"331 pass\r\n" } else { b"230 ok\r\n" };
                    io.get_mut().write_all(answer)?;
                    line.clear();
                }
                Ok(true)
            };
            // the client may end without a goodbye: a finished handshake is what counts
            let _ = talk();
            let _ = tx.send(!io.get_ref().conn.is_handshaking());
        }
    });
    (port, print, rx)
}

fn open_with(port: u16, trust: Trust) -> io::Result<Ftp> {
    let conf = Conf { tls: true, implicit: Some(true), trust, ..Conf::default() };
    Ftp::open("127.0.0.1", port, "example", "test", conf)
}

#[test]
fn only_the_accepted_certificate_counts_and_a_changed_one_is_told() {
    let (port, print, rx) = implicit_server(None);
    let bad = BadCert::of(&open_with(port, Trust::default()).err().unwrap()).unwrap();
    assert_eq!((&bad.print, bad.why), (&print, Why::Issuer));
    assert!(!rx.recv().unwrap());
    let pin = |p: &str| Trust { pin: Some(p.into()), ..Default::default() };
    drop(open_with(port, pin(&print)).unwrap());
    assert!(rx.recv().unwrap());
    let bad = BadCert::of(&open_with(port, pin(&"0".repeat(64))).err().unwrap()).unwrap();
    assert_eq!((&bad.print, bad.why), (&print, Why::Changed));
}

#[test]
fn a_client_certificate_is_shown_to_a_server_that_asks() {
    let me = rcgen::generate_simple_self_signed(vec!["me".into()]).unwrap();
    let mut roots = RootCertStore::empty();
    roots.add(me.cert.der().clone()).unwrap();
    let (port, print, rx) = implicit_server(Some(roots));
    let dir = tempfile::tempdir().unwrap();
    let both = dir.path().join("me.pem");
    let pem = |kind: &str, der: &[u8]| format!("-----BEGIN {kind}-----\n{}\n-----END {kind}-----\n", base64(der));
    let text = pem("CERTIFICATE", me.cert.der()) + &pem("PRIVATE KEY", &me.signing_key.serialize_der());
    std::fs::write(&both, text).unwrap();
    let mut trust = Trust { pin: Some(print), ..Default::default() };
    assert!(open_with(port, trust.clone()).is_err());
    assert!(!rx.recv().unwrap());
    trust.cert = both.display().to_string();
    drop(open_with(port, trust.clone()).unwrap());
    assert!(rx.recv().unwrap());
    // a file without a certificate is an error that names it, before anything is sent
    trust.cert = dir.path().join("none.pem").display().to_string();
    assert!(open_with(port, trust).err().unwrap().to_string().contains("none.pem"));
}

/// A server that begins with TLS at once and plays its part in a direct transfer without moving any data; `knows` = the
/// one of CPSV and SSCN it can do. Returns the open connection to it, and what it was told.
fn playing_server(knows: &'static str) -> (Ftp, Arc<Mutex<Vec<String>>>) {
    let (config, print) = server_side(None);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let told = Arc::new(Mutex::new(Vec::new()));
    let list = told.clone();
    std::thread::spawn(move || {
        let mut io = BufReader::new(StreamOwned::new(ServerConnection::new(config).unwrap(), accept(&listener)));
        io.get_mut().write_all(b"220 hello\r\n").unwrap();
        let mut line = String::new();
        while io.read_line(&mut line).is_ok_and(|n| n > 0) {
            let answer = match line.split_whitespace().next().unwrap_or("") {
                "USER" => "331 pass",
                "CPSV" | "SSCN" if !line.starts_with(knows) => "500 unknown",
                "PASV" | "CPSV" => "227 (10,9,8,7,1,2)",
                "RETR" | "STOR" => "150 go\r\n226 done",
                _ => "200 ok",
            };
            list.lock().unwrap().push(line.trim_end().to_string());
            io.get_mut().write_all(format!("{answer}\r\n").as_bytes()).unwrap();
            line.clear();
        }
    });
    let ftp = open_with(port, Trust { pin: Some(print), ..Default::default() }).unwrap();
    told.lock().unwrap().clear();
    (ftp, told)
}

#[test]
fn servers_talk_to_each_other_only_encrypted() {
    let go = AtomicBool::new(false);
    let lines = |t: &Arc<Mutex<Vec<String>>>| std::mem::take(&mut *t.lock().unwrap()).join("|");
    // the port comes from the server, the address does not
    let come = "PORT 127,0,0,1,1,2";
    for (one, two, said_a, said_b) in [
        ("CPSV", "-", "CPSV|RETR /a.bin".to_string(), format!("{come}|STOR /b.bin")),
        ("-", "SSCN", "CPSV|PASV|RETR /a.bin".into(), format!("SSCN ON|{come}|STOR /b.bin|SSCN OFF")),
        ("SSCN", "-", "CPSV|SSCN ON|PASV|RETR /a.bin|SSCN OFF".into(), format!("SSCN ON|{come}|STOR /b.bin")),
    ] {
        let ((mut a, told_a), (mut b, told_b)) = (playing_server(one), playing_server(two));
        direct(&mut a, &mut b, ("/a.bin", "/b.bin"), &go).unwrap();
        assert_eq!((lines(&told_a), lines(&told_b)), (said_a, said_b));
    }
    // nobody can play the client, or one of them is reached without TLS: no file moves
    let ((mut a, told_a), (mut b, told_b)) = (playing_server("-"), playing_server("-"));
    assert!(direct(&mut a, &mut b, ("/a.bin", "/b.bin"), &go).is_err());
    let (port, _fs) = fake_server(&[]);
    let mut plain = Ftp::open("127.0.0.1", port, "me", "x", Conf::default()).unwrap();
    assert!(direct(&mut a, &mut plain, ("/a.bin", "/b.bin"), &go).is_err());
    let said = lines(&told_a) + &lines(&told_b);
    assert!(!said.contains("PORT") && !said.contains("RETR") && !said.contains("STOR"), "{said}");
}
