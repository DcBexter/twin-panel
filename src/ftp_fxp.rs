//! Files that go from one server straight to another (FXP): one server waits for the data connection, the other one
//! is told its address and comes. Many servers refuse that; the caller then sends the file through this computer.
//!
//! What the waiting server says about its address is not passed on: it could name any computer, and the other server
//! would knock there for it. Only the port is taken from it, the address is the one this program is connected to.
//!
//! With TLS the data is encrypted between the servers, too, but hardly any server checks the other one's certificate.
use super::{
    expect, invalid, io, near, parse_epsv, parse_pasv, port_line, AtomicBool, Duration, Ftp, IpAddr, Ordering,
    IO_TIMEOUT,
};

/// The time a server has to turn down a transfer before the other one is told to start.
const REFUSAL: Duration = Duration::from_secs(1);

/// From how far an address can be reached: 0 anywhere, 1 its own network, 2 its own computer.
fn reach(ip: IpAddr) -> u8 {
    let ip = ip.to_canonical();
    // the addresses providers share among their customers
    let shared = matches!(ip, IpAddr::V4(v) if v.octets()[0] == 100 && v.octets()[1] & 0xc0 == 64);
    match ip {
        ip if ip.is_loopback() => 2,
        ip if near(ip) || shared => 1,
        _ => 0,
    }
}

fn no<T>(why: &str) -> io::Result<T> {
    Err(invalid(format!("no direct transfer: {why}")))
}

/// Whether the two connections are of a kind that can work together.
fn fitting(a: &mut Ftp, b: &mut Ftp, (from, to): (&str, &str)) -> io::Result<()> {
    if a.conf.proxy.is_some() || b.conf.proxy.is_some() {
        return no("one goes through a firewall server");
    }
    if a.security.is_some() != b.security.is_some() {
        return no("only one of the servers is reached encrypted");
    }
    if a.set_kind(from)? || b.set_kind(to)? {
        return no("the file travels as text");
    }
    Ok(())
}

/// Sends the file `from` of the server `a` to the server `b` as `to`. After an error nobody knows how much of it
/// arrived; the connections may be gone then, and are made anew by the next use.
pub fn direct(a: &mut Ftp, b: &mut Ftp, (from, to): (&str, &str), stop: &AtomicBool) -> io::Result<()> {
    fitting(a, b, (from, to))?;
    if a.packed != b.packed {
        for c in [&mut *a, &mut *b].into_iter().filter(|c| c.packed) {
            c.ok("MODE S", 2)?;
            c.packed = false;
        }
    }
    let lines = [format!("RETR {from}"), format!("STOR {to}")];
    let mut both = [a, b];
    let far = [reach(both[0].peer), reach(both[1].peer)];
    let mut res = no("neither server can reach the other one");
    // the one that waits (`p`) must be in reach of the other one (`q`)
    for (p, q) in [(0, 1), (1, 0)] {
        if far[p] > far[q] {
            continue;
        }
        let mut turned = [false; 2];
        res = meet(&mut both, (p, q), &mut turned).and_then(|_| carry(&mut both, (p, q), &lines, stop));
        for (c, _) in both.iter_mut().zip(turned).filter(|t| t.1) {
            // left on, it would spoil the next transfer with this computer
            if c.ok("SSCN OFF", 2).is_err() {
                c.hang_up();
            }
        }
        // the other way round only makes sense while nothing has begun
        if res.is_ok() || stop.load(Ordering::Relaxed) || both.iter().any(|c| c.gone) {
            break;
        }
    }
    res
}

/// `p` opens a port and `q` is told to come there. With TLS one of them has to play the client: CPSV asks that of the
/// waiting one, SSCN of either; `turned` = who was switched over.
fn meet(both: &mut [&mut Ftp; 2], (p, q): (usize, usize), turned: &mut [bool; 2]) -> io::Result<()> {
    if both[p].security.is_none() {
        let port = both[p].wait_port("PASV")?;
        return come(both, (p, q), port);
    }
    if let Ok(port) = both[p].wait_port("CPSV") {
        return come(both, (p, q), port);
    }
    for i in [q, p] {
        if both[i].ok("SSCN ON", 2).is_ok() {
            turned[i] = true;
            let port = both[p].wait_port("PASV")?;
            return come(both, (p, q), port);
        }
    }
    no("neither server can play the client of the encryption (CPSV, SSCN)")
}

fn come(both: &mut [&mut Ftp; 2], (p, q): (usize, usize), port: u16) -> io::Result<()> {
    let line = port_line(both[p].peer.to_canonical(), port);
    both[q].ok(&line, 2).map(|_| ())
}

/// The transfer itself, once both know where to meet.
fn carry(both: &mut [&mut Ftp; 2], (p, q): (usize, usize), lines: &[String; 2], stop: &AtomicBool) -> io::Result<()> {
    // the one that comes begins; that it cannot do this file is known before the other one waits for it
    both[q].say(&lines[q])?;
    let early = both[q].heard(REFUSAL)?;
    if early {
        both[q].reply().and_then(|r| expect(r, 1))?;
    }
    let res = both[p].say(&lines[p]).and_then(|_| finish(both, (p, (!early).then_some(q)), stop));
    if res.is_err() {
        // one may still wait for the other: only a new connection is good for anything
        both.iter_mut().for_each(|c| c.hang_up());
    }
    res
}

/// Waits until both say that they are done. `late` = the one that has not said yet that it begins.
// ponytail: no time limit and no progress, the servers alone know how far they are; a server that waits for the
// other one gives up by itself, and "cancel" ends it here
fn finish(both: &mut [&mut Ftp; 2], (p, late): (usize, Option<usize>), stop: &AtomicBool) -> io::Result<()> {
    for i in late.into_iter().chain([p]) {
        both[i].reply().and_then(|r| expect(r, 1))?;
    }
    let mut open = [true; 2];
    while open.contains(&true) {
        for i in 0..2 {
            if stop.load(Ordering::Relaxed) {
                return Err(io::Error::other("cancelled"));
            }
            if open[i] && both[i].heard(Duration::from_millis(100))? {
                both[i].reply().and_then(|r| expect(r, 2))?;
                open[i] = false;
            }
        }
    }
    Ok(())
}

impl Ftp {
    /// The port this server waits at for a data connection.
    fn wait_port(&mut self, how: &str) -> io::Result<u16> {
        if self.peer.to_canonical().is_ipv4() {
            let l = self.ok(how, 2)?;
            return parse_pasv(&l).ok_or_else(|| invalid("bad PASV reply"));
        }
        if how != "PASV" {
            return no("CPSV knows no IPv6");
        }
        let l = self.ok("EPSV", 2)?;
        parse_epsv(&l).ok_or_else(|| invalid("bad EPSV reply"))
    }

    /// Whether the server says something within `wait`, or hung up.
    fn heard(&mut self, wait: Duration) -> io::Result<bool> {
        if !self.ctl.buffer().is_empty() {
            return Ok(true);
        }
        let s = &self.ctl.get_ref().socket;
        s.set_read_timeout(Some(wait))?;
        let got = s.peek(&mut [0]);
        s.set_read_timeout(Some(IO_TIMEOUT))?;
        match got {
            Ok(_) => Ok(true),
            Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => Ok(false),
            Err(e) => Err(e),
        }
    }

    /// Ends the connection at once; the next command fails.
    fn hang_up(&mut self) {
        self.gone = true;
        let _ = self.ctl.get_ref().socket.shutdown(std::net::Shutdown::Both);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ftp::{fake_server, Conf, FakeFs};
    use std::time::Instant;

    #[test]
    fn a_private_address_is_no_place_to_send_others_to() {
        let far = |s: &str| reach(s.parse().unwrap());
        assert_eq!([far("127.0.0.1"), far("::1"), far("::ffff:127.0.0.1")], [2; 3]);
        assert_eq!([far("192.168.1.5"), far("100.64.0.9"), far("fd00::1"), far("169.254.1.1")], [1; 4]);
        assert_eq!([far("8.8.8.8"), far("100.128.0.1"), far("2001:db8::1")], [0; 3]);
    }

    fn open(port: u16, conf: Conf) -> Ftp {
        Ftp::connect("127.0.0.1", port, "user", "secret", conf, &AtomicBool::new(false)).unwrap()
    }

    fn seen(fs: &FakeFs) -> String {
        String::from_utf8(fs.lock().unwrap().insert("/.seen".into(), Some(vec![])).flatten().unwrap()).unwrap()
    }

    #[test]
    fn a_file_goes_past_this_computer() {
        let big: Vec<u8> = (0..300_000u32).map(|n| (n % 251) as u8).collect();
        let (one, a) = fake_server(&[("/big.bin", &big)]);
        let (two, b) = fake_server(&[("/in/x", b"")]);
        let go = AtomicBool::new(false);
        for pack in [false, true] {
            let mut x = open(one, Conf { pack: (pack, false), ..Default::default() });
            let mut y = open(two, Conf::default());
            direct(&mut x, &mut y, ("/big.bin", "/in/big.bin"), &go).unwrap();
            assert_eq!(b.lock().unwrap().remove("/in/big.bin"), Some(Some(big.clone())));
            assert!(seen(&a).contains("PASV\n") && seen(&b).contains("PORT 127,0,0,1,"));
            // both are good for more
            assert_eq!((x.size("/big.bin").unwrap(), y.list("/in").unwrap().len()), (300_000, 1));
        }
        // the target takes no address of others: then it is the one that waits
        b.lock().unwrap().insert("/.noport".into(), None);
        let (mut x, mut y) = (open(one, Conf::default()), open(two, Conf::default()));
        direct(&mut x, &mut y, ("/big.bin", "/in/big.bin"), &go).unwrap();
        assert!(seen(&a).contains("PORT 127,0,0,1,") && seen(&b).contains("PASV\nSTOR"));
        // neither does: nothing has happened, and both go on
        a.lock().unwrap().insert("/.noport".into(), None);
        b.lock().unwrap().remove("/in/big.bin");
        assert!(direct(&mut x, &mut y, ("/big.bin", "/in/big.bin"), &go).is_err());
        assert!(!b.lock().unwrap().contains_key("/in/big.bin") && x.pwd().is_ok() && y.pwd().is_ok());
        // text would have to be changed on the way
        let mut x = open(one, Conf { mode: 2, ..Default::default() });
        assert!(direct(&mut x, &mut y, ("/big.bin", "/in/big.bin"), &go).is_err());
    }

    #[test]
    fn a_file_the_target_refuses_and_a_stop_leave_nobody_waiting() {
        let (one, _a) = fake_server(&[("/a.bin", b"abc")]);
        let (two, _b) = fake_server(&[("/in/x", b"")]);
        let (mut x, mut y) = (open(one, Conf::default()), open(two, Conf::default()));
        let t = Instant::now();
        let e = direct(&mut x, &mut y, ("/a.bin", "/no/a.bin"), &AtomicBool::new(false)).unwrap_err();
        assert!(e.to_string().starts_with("550") && t.elapsed() < Duration::from_secs(5), "{e}");
        assert!(direct(&mut x, &mut y, ("/a.bin", "/in/a.bin"), &AtomicBool::new(true)).is_err());
        assert!(x.pwd().is_err() && y.pwd().is_err(), "after a stop only new connections are used");
    }
}
