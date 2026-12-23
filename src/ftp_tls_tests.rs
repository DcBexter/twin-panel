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
