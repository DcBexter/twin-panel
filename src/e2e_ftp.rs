//! Servers played through the whole program: questions about existing files, two servers at once, moving on a
//! server, links, certificates, downloads by address. Every server is one of the tests' own on 127.0.0.1.
use super::e2e::{Rig, ALT, CTRL, NONE};
use super::*;
use egui::Role;
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;

fn cmd(r: &mut Rig, line: &str) {
    r.app.command(line);
    r.settle();
}

/// Connects the active panel over the quick connection.
fn connect(r: &mut Rig, port: u16) {
    r.app.set.set("ftp.neu_in", "0");
    r.key(Key::N, CTRL);
    r.fill(0, &format!("ftp://127.0.0.1:{port}"));
    r.click(Role::Button, "OK", 0);
    r.wait();
    assert!(r.calm());
}

fn enter(r: &mut Rig, name: &str) {
    r.on(name);
    r.key(Key::Enter, NONE);
    r.wait();
}

fn copy(r: &mut Rig) {
    r.key(Key::F5, NONE);
    r.key(Key::Enter, NONE);
}

fn on_server(fs: &ftp::FakeFs, path: &str) -> Option<String> {
    fs.lock().unwrap().get(path)?.as_ref().map(|b| String::from_utf8_lossy(b).to_string())
}

/// 12 January 2020, 10:00 UTC: the time of all files of the fake server.
const THEN: i64 = 1_578_823_200;

fn time(r: &Rig, rel: &str) -> i64 {
    ftpcopy::unix(std::fs::metadata(r.p(rel)).unwrap().modified())
}

#[test]
fn ftp_asks_about_files_that_exist_and_keeps_times() {
    let long: String = (0..9000).map(|n| char::from(b'a' + (n % 23) as u8)).collect();
    let (port, fs) = ftp::fake_server(&[
        ("/pub/a.txt", b"new a"),
        ("/pub/b.txt", b"new b"),
        ("/pub/long.bin", long.as_bytes()),
        ("/pub/sub/c.txt", b"new c"),
    ]);
    let mut r = Rig::plain("ftpask", &[("here/a.txt", "old a"), ("here/b.txt", "old b")]);
    r.go(1, "here");
    connect(&mut r, port);
    enter(&mut r, "pub");

    // files here are newer than those of 2020: they stay, new ones come with the server's time
    r.mark(&["a.txt", "b.txt", "sub"]);
    copy(&mut r);
    r.asked();
    r.click(Role::Button, "Nur neuere", 0);
    r.wait();
    assert!(r.calm());
    assert_eq!((r.read("here/a.txt"), r.read("here/sub/c.txt")), ("old a".into(), "new c".into()));
    assert_eq!(time(&r, "here/sub/c.txt"), THEN);

    // another name; one that is taken is asked for again
    r.mark(&["a.txt"]);
    copy(&mut r);
    r.asked();
    let name = |r: &mut Rig, n: &str| {
        r.fill(0, n);
        r.click(Role::Button, "Umbenennen", 0);
    };
    name(&mut r, "b.txt");
    r.asked();
    assert!(r.sees(Role::Label, "Name existiert bereits"));
    name(&mut r, "a2.txt");
    r.wait();
    assert!(r.calm());
    assert_eq!((r.read("here/a.txt"), r.read("here/a2.txt")), ("old a".into(), "new a".into()));

    // a piece of something else does not go on; the right one does
    std::fs::write(r.p("here/long.bin"), "x".repeat(5000)).unwrap();
    r.mark(&["long.bin"]);
    copy(&mut r);
    r.asked();
    r.click(Role::Button, "Fortsetzen", 0);
    r.asked();
    assert!(r.greyed("Fortsetzen"));
    r.click(Role::Button, "Abbrechen", 0);
    r.wait();
    assert_eq!(r.read("here/long.bin"), "x".repeat(5000));
    std::fs::write(r.p("here/long.bin"), &long[..5000]).unwrap();
    r.mark(&["long.bin"]);
    copy(&mut r);
    r.asked();
    r.click(Role::Button, "Fortsetzen", 0);
    r.wait();
    assert_eq!(r.read("here/long.bin"), long);
    assert!(on_server(&fs, "/.seen").unwrap().contains("REST 5000"));

    // the same the other way: an upload goes on, a file up there is only replaced when that was said
    fs.lock().unwrap().insert("/pub/long.bin".into(), Some(long.as_bytes()[..6000].to_vec()));
    r.key(Key::Tab, NONE);
    r.mark(&["a.txt", "long.bin"]);
    copy(&mut r);
    r.asked();
    r.click(Role::Button, "Überspringen", 0);
    r.asked();
    r.click(Role::Button, "Fortsetzen", 0);
    r.wait();
    assert!(r.calm());
    assert_eq!(on_server(&fs, "/pub/a.txt").unwrap(), "new a");
    assert_eq!(on_server(&fs, "/pub/long.bin").unwrap(), long);
    assert!(on_server(&fs, "/.seen").unwrap().contains("APPE /pub/long.bin"));
    assert!(on_server(&fs, "/.time/pub/long.bin").is_some());
}

#[test]
fn two_servers_at_once_copy_move_and_links() {
    let (one, a) = ftp::fake_server(&[("/pub/x.txt", b"from one"), ("/pub/deep/y.txt", b"y")]);
    let (two, b) = ftp::fake_server(&[("/in/x.txt", b"on two"), ("/keep/z.txt", b"z")]);
    let mut r = Rig::plain("ftptwo", &[]);
    connect(&mut r, one);
    enter(&mut r, "pub");
    r.key(Key::Tab, NONE);
    connect(&mut r, two);
    enter(&mut r, "in");
    assert_eq!(r.app.links().len(), 2);

    // from one server to the other, with the question
    r.key(Key::Tab, NONE);
    r.mark(&["x.txt", "deep"]);
    copy(&mut r);
    r.asked();
    r.click(Role::Button, "Überschreiben", 0);
    r.wait();
    assert!(r.calm());
    assert_eq!(on_server(&b, "/in/x.txt").unwrap(), "from one");
    assert_eq!(on_server(&b, "/in/deep/y.txt").unwrap(), "y");
    assert!(r.names(1).contains(&"deep"));

    // F6 on one server: to another name, never onto something that is there
    r.key(Key::Tab, NONE);
    r.mark(&["x.txt"]);
    let move_to = |r: &mut Rig, to: &str| {
        r.key(Key::F6, NONE);
        r.fill(0, to);
        r.key(Key::Enter, NONE);
        r.wait();
    };
    move_to(&mut r, "/keep/z.txt");
    assert!(r.said().1.contains("Name existiert bereits"));
    assert_eq!(on_server(&b, "/keep/z.txt").unwrap(), "z");
    r.mark(&["x.txt"]);
    move_to(&mut r, "/keep/");
    assert!(r.calm());
    assert_eq!(on_server(&b, "/keep/x.txt").unwrap(), "from one");
    assert!(on_server(&b, "/in/x.txt").is_none());

    // a link goes, what it leads to stays
    b.lock().unwrap().insert("/in/deep/link".into(), Some(b"->/keep".to_vec()));
    r.mark(&["deep"]);
    r.key(Key::F8, NONE);
    r.click(Role::Button, "Ja", 0);
    r.wait();
    assert!(r.calm());
    assert!(!b.lock().unwrap().keys().any(|k| k.starts_with("/in/")));
    assert_eq!(on_server(&b, "/keep/z.txt").unwrap(), "z");

    // hanging up on one leaves the other alone
    r.key(Key::F, CTRL | e2e::SHIFT);
    assert!(r.app.panels[1].remote.is_none() && r.app.panels[0].remote.is_some());
    assert_eq!(on_server(&a, "/pub/x.txt").unwrap(), "from one");
}

/// F6 with the window as it comes up, or to `target`.
fn move_to(r: &mut Rig, target: &str) {
    r.key(Key::F6, NONE);
    if !target.is_empty() {
        r.fill(0, target);
    }
    r.key(Key::Enter, NONE);
}

fn mark_on(fs: &ftp::FakeFs, name: &str) {
    fs.lock().unwrap().insert(name.into(), Some(vec![]));
}

#[test]
fn moving_to_a_server_deletes_only_what_arrived_whole() {
    let (port, fs) = ftp::fake_server(&[("/in/b.txt", b"theirs")]);
    let files =
        [("up/a.txt", "a"), ("up/b.txt", "mine"), ("up/d/e/c.txt", "c"), ("up/d/skip.txt", "s"), ("up/n.txt", "n")];
    let mut r = Rig::plain("ftpmvup", &files);
    connect(&mut r, port);
    enter(&mut r, "in");
    r.key(Key::Tab, NONE);
    r.go(1, "up");

    // the server lost a byte on the way: that is told, and the source stays
    mark_on(&fs, "/.lose");
    r.mark(&["n.txt"]);
    move_to(&mut r, "");
    r.wait();
    assert!(r.said().1.contains("!="));
    assert_eq!(r.read("up/n.txt"), "n");
    // nobody can say how much arrived
    fs.lock().unwrap().remove("/in/n.txt");
    mark_on(&fs, "/.nosize");
    r.app.ftp_reread();
    r.wait();
    r.mark(&["n.txt"]);
    move_to(&mut r, "");
    r.wait();
    assert!(r.said().1.contains("Die Quelle bleibt"));
    assert_eq!((r.read("up/n.txt"), on_server(&fs, "/in/n.txt").unwrap()), ("n".into(), "n".into()));
    fs.lock().unwrap().remove("/.nosize");

    // files and folders go once they are there; what is left out stays, and its folder with it
    fs.lock().unwrap().insert("/in/d".into(), None);
    fs.lock().unwrap().insert("/in/d/skip.txt".into(), Some(b"old".to_vec()));
    r.app.ftp_reread();
    r.wait();
    r.mark(&["a.txt", "b.txt", "d"]);
    move_to(&mut r, "");
    r.asked();
    assert!(r.greyed("Fortsetzen"));
    r.click(Role::Button, "Alle überspringen", 0);
    r.wait();
    assert!(r.calm());
    assert_eq!(
        (on_server(&fs, "/in/a.txt").unwrap(), on_server(&fs, "/in/d/e/c.txt").unwrap()),
        ("a".into(), "c".into())
    );
    assert_eq!((r.has("up/a.txt"), r.has("up/d/e"), r.has("up/d/skip.txt")), (false, false, true));
    assert_eq!((r.read("up/b.txt"), on_server(&fs, "/in/b.txt").unwrap()), ("mine".into(), "theirs".into()));

    // with a yes the file there is replaced, then the source goes
    r.mark(&["b.txt"]);
    move_to(&mut r, "");
    r.asked();
    r.click(Role::Button, "Überschreiben", 0);
    r.wait();
    assert!(r.calm());
    assert_eq!((r.has("up/b.txt"), on_server(&fs, "/in/b.txt").unwrap()), (false, "mine".into()));
}

#[test]
fn moving_from_a_server_deletes_there_what_arrived_whole() {
    let (port, fs) = ftp::fake_server(&[
        ("/pub/a.txt", b"a"),
        ("/pub/d/e/c.txt", b"c"),
        ("/pub/d/skip.txt", b"s"),
        ("/pub/one.txt", b"1"),
        ("/far/x.txt", b"x"),
    ]);
    fs.lock().unwrap().insert("/pub/link".into(), Some(b"->/far".to_vec()));
    let mut r = Rig::plain("ftpmvdown", &[("here/d/skip.txt", "old")]);
    r.go(1, "here");
    connect(&mut r, port);
    enter(&mut r, "pub");

    r.mark(&["a.txt", "d", "link"]);
    move_to(&mut r, "");
    r.asked();
    r.click(Role::Button, "Überspringen", 0);
    r.wait();
    let said = r.said().1;
    assert!(said.contains("Verweis auf einen Ordner ausgelassen") && said.lines().count() == 1, "{said}");
    assert_eq!(
        (r.read("here/a.txt"), r.read("here/d/e/c.txt"), r.read("here/d/skip.txt")),
        ("a".into(), "c".into(), "old".into())
    );
    let there = |p: &str| fs.lock().unwrap().contains_key(p);
    assert!(
        !there("/pub/a.txt")
            && !there("/pub/d/e")
            && there("/pub/d/skip.txt")
            && there("/far/x.txt")
            && there("/pub/link")
    );

    // a name alone is a new name on the server, not a file somewhere here
    r.mark(&["one.txt"]);
    move_to(&mut r, "two.txt");
    r.wait();
    assert!(r.calm());
    assert!(there("/pub/two.txt") && !there("/pub/one.txt") && !r.has("two.txt"));
}

#[test]
fn uploads_under_another_name_replace_the_old_file_only_when_whole() {
    let (port, fs) = ftp::fake_server(&[("/in/a.txt", b"old")]);
    let mut r = Rig::plain("ftpstage", &[("up/a.txt", "new"), ("up/b.txt", "b")]);
    r.app.set.set("ftp.zwischenname", "1");
    connect(&mut r, port);
    enter(&mut r, "in");
    r.key(Key::Tab, NONE);
    r.go(1, "up");
    let send = |r: &mut Rig, name: &str| {
        r.mark(&[name]);
        copy(r);
        if name == "a.txt" {
            r.asked();
            r.click(Role::Button, "Überschreiben", 0);
        }
        r.wait();
    };
    let names = || fs.lock().unwrap().keys().filter(|k| k.starts_with("/in/")).cloned().collect::<Vec<_>>();
    let sent = || on_server(&fs, "/.seen").unwrap();

    // it breaks on the way: the old file is as it was, and nothing else is left
    mark_on(&fs, "/.lose");
    send(&mut r, "a.txt");
    assert!(r.said().1.contains("!="));
    assert_eq!((on_server(&fs, "/in/a.txt").unwrap(), names()), ("old".into(), vec!["/in/a.txt".to_string()]));

    // the new name cannot be given: the old file comes back
    fs.lock().unwrap().insert("/.norename".into(), Some(b"/in/b.txt".to_vec()));
    send(&mut r, "b.txt");
    assert!(r.said().1.contains("cannot rename"));
    assert_eq!(names(), ["/in/a.txt"]);

    // a server whose RNTO does not replace, then one whose RNTO does
    send(&mut r, "a.txt");
    assert!(r.calm());
    assert_eq!((on_server(&fs, "/in/a.txt").unwrap(), names()), ("new".into(), vec!["/in/a.txt".to_string()]));
    assert!(!sent().contains("STOR /in/a.txt") && sent().contains("SITE CHMOD 755 /in/twin-"));
    mark_on(&fs, "/.replace");
    std::fs::write(r.p("up/a.txt"), "newer").unwrap();
    let before = sent().matches("RNTO").count();
    send(&mut r, "a.txt");
    assert!(r.calm());
    assert_eq!((on_server(&fs, "/in/a.txt").unwrap(), names()), ("newer".into(), vec!["/in/a.txt".to_string()]));
    assert_eq!(sent().matches("RNTO").count(), before + 1);

    // not even the way back works: the old file is still there, and it is told where
    fs.lock().unwrap().remove("/.replace");
    fs.lock().unwrap().insert("/.norename".into(), Some(b"/in/a.txt".to_vec()));
    send(&mut r, "a.txt");
    let said = r.said().1;
    let aside = said.split("heißt jetzt ").nth(1).unwrap().trim().to_string();
    assert_eq!((names(), on_server(&fs, &aside).unwrap()), (vec![aside.clone()], "newer".into()));
    fs.lock().unwrap().remove(&aside);
    fs.lock().unwrap().insert("/in/a.txt".into(), Some(b"back".to_vec()));
    r.app.ftp_reread();
    r.wait();

    // rights the server will not set would be lost: the file is written in its place
    mark_on(&fs, "/.nochmod");
    send(&mut r, "a.txt");
    assert!(r.calm() && sent().contains("STOR /in/a.txt"));
}

#[test]
fn server_folders_stay_in_the_history_and_in_tabs_without_passwords() {
    let (port, fs) = ftp::fake_server(&[("/pub/50%25/a.txt", b"a"), ("/pub/b.txt", b"b")]);
    let mut r = Rig::plain("ftphist", &[("here/x.txt", "x")]);
    r.go(1, "here");
    // where new connections go does not matter for a step back
    r.app.ftps = vec![ftpdlg::Entry {
        name: "s".into(),
        host: "127.0.0.1".into(),
        port,
        user: "me@home".into(),
        pass: "secret".into(),
        passive: true,
        ..Default::default()
    }];
    r.app.open_place(0, &format!("ftp://me%40home:secret@127.0.0.1:{port}/pub"));
    r.wait();
    assert!(r.calm());
    enter(&mut r, "50%25");
    let at = |r: &Rig| r.app.panels[0].remote.clone().map(|x| x.1);
    assert_eq!(at(&r).as_deref(), Some("/pub/50%25"));
    r.go(0, "here");
    r.app.set.set("ftp.neu_in", "2");
    let back = |r: &mut Rig| {
        r.app.history_step(0, true);
        r.wait();
        assert!(r.calm());
    };
    back(&mut r);
    assert_eq!(at(&r).as_deref(), Some("/pub/50%25"));
    back(&mut r);
    assert_eq!(at(&r).as_deref(), Some("/pub"));
    // the connection is gone: the login of the saved server makes a new one
    let l = r.app.link().unwrap();
    r.app.ftp_close(&l);
    back(&mut r);
    assert!(r.app.panels[1].remote.is_none());
    assert_eq!(at(&r).as_deref(), Some("/pub/50%25"));
    assert!(r.names(0).contains(&"a.txt"));

    // two tabs, the server's behind: after a restart it is there, connected only when it comes to the front
    r.app.set.set("verlauf.verlauf_beim_beenden", "1");
    r.app.run(Cmd::NewTab, &egui::Context::default());
    r.go(0, "here");
    let text = r.app.conf_extra() + &r.app.tabs_text(0, true);
    let want = format!("ftp://me%40home@127.0.0.1:{port}/pub/50%2525");
    assert!(text.contains(&format!("tabr0={want}\n")) && text.contains(&format!("0_path={want}\r\n")), "{text}");
    assert!(!text.replace("ftp=s", "").lines().any(|l| l.contains("secret") && !l.contains("\t")), "{text}");
    let mut again = Rig::plain("ftphist2", &[]);
    let logins = || on_server(&fs, "/.seen").unwrap().matches("USER me@home").count();
    let n = logins();
    for (k, v) in text.lines().filter_map(|l| l.split_once('=')) {
        again.app.conf_line(k, v);
    }
    again.app.conf_done();
    again.wait();
    assert_eq!((again.app.tab_name(0, 0), logins()), (want, n));
    assert!(again.app.panels[0].hist.iter().any(|h| places::is_address(&h.display().to_string())));
    again.app.tab_switch(0, 0);
    again.wait();
    assert!(again.calm());
    assert_eq!((at(&again).as_deref(), logins()), (Some("/pub/50%25"), n + 1));

    // a password typed into the command line does not stay in its history
    r.app.cmdline = format!("cd ftp://me:secret@127.0.0.1:{port}/pub");
    r.app.exec();
    r.wait();
    assert_eq!(r.app.cmd_hist[0], format!("cd ftp://me@127.0.0.1:{port}/pub"));
}

#[test]
fn files_go_from_server_to_server_when_that_is_wanted() {
    let (one, a) = ftp::fake_server(&[
        ("/pub/x.bin", b"from one"),
        ("/pub/y.bin", b"y"),
        ("/pub/z.bin", b"z"),
        ("/pub/a.txt", b"a"),
    ]);
    let (two, b) = ftp::fake_server(&[("/in/keep", b"k")]);
    let mut r = Rig::plain("ftpfxp", &[]);
    r.app.set.set("ftp.modus", "0");
    r.app.set.set("ftp.standardmaessig_den_passivmo", "1");
    connect(&mut r, one);
    enter(&mut r, "pub");
    r.key(Key::Tab, NONE);
    connect(&mut r, two);
    enter(&mut r, "in");
    r.key(Key::Tab, NONE);
    let send = |r: &mut Rig, names: &[&str]| {
        for fs in [&a, &b] {
            fs.lock().unwrap().insert("/.seen".into(), Some(vec![]));
        }
        r.mark(names);
        copy(r);
        r.wait();
        assert!(r.calm());
        [&a, &b].map(|fs| on_server(fs, "/.seen").unwrap())
    };
    // the ports the servers were told to come to: without the setting only ones of this program
    let direct = |s: &[String; 2]| s[0].contains("PASV") && s[1].contains("PORT") && s[1].contains("SIZE /in/");
    r.app.set.set("ftp.direkt", "0");
    assert!(!send(&mut r, &["x.bin"])[1].contains("PORT"));
    r.app.set.set("ftp.direkt", "1");
    // a text comes through here; what follows it goes straight again
    let said = send(&mut r, &["a.txt", "y.bin"]);
    assert!(direct(&said), "{said:?}");
    assert_eq!(said[1].matches("PORT").count(), 1);
    assert_eq!(
        (on_server(&b, "/in/x.bin").unwrap(), on_server(&b, "/in/y.bin").unwrap()),
        ("from one".into(), "y".into())
    );
    assert!(on_server(&b, "/.time/in/y.bin").is_some());

    // a byte is lost between the servers, and neither notices: it goes once more, through here
    mark_on(&b, "/.lose");
    let said = send(&mut r, &["z.bin"]);
    assert_eq!(said[1].matches("STOR /in/z.bin").count(), 2);
    assert_eq!(on_server(&b, "/in/z.bin").unwrap(), "z");
}

/// The search window with its search run to the end: what it lists.
fn found(r: &mut Rig) -> Vec<String> {
    let t = Instant::now();
    while !r.app.window::<find::Find>().expect("the search window").complete {
        assert!(t.elapsed() < Duration::from_secs(20), "the search did not finish");
        std::thread::sleep(Duration::from_millis(2));
        r.settle();
    }
    r.settle();
    r.app.window::<find::Find>().unwrap().list.iter().map(|h| h.path.display().to_string()).collect()
}

#[test]
fn searching_goes_on_a_server_too() {
    let (port, fs) = ftp::fake_server(&[
        ("/pub/a.txt", b"one needle"),
        ("/pub/b.txt", b"two"),
        ("/pub/s/c.txt", b"a needle again"),
        ("/pub/s/d.doc", b"needle"),
        ("/else/e.txt", b"needle"),
    ]);
    let mut r = Rig::plain("ftpfind", &[("here/x", "")]);
    r.go(1, "here");
    connect(&mut r, port);
    enter(&mut r, "pub");
    let at = |p: &str| format!("ftp://127.0.0.1:{port}/pub/{p}");
    let find = |r: &mut Rig| r.app.window::<find::Find>().unwrap().q.clone();
    let retr = |fs: &ftp::FakeFs| on_server(fs, "/.seen").unwrap().matches("RETR").count();

    // only below what is marked
    r.mark(&["s"]);
    r.key(Key::F7, ALT);
    r.click(Role::CheckBox, "Nur im Markierten", 0);
    r.click(Role::Button, "Suche starten", 0);
    assert_eq!(found(&mut r), [at("s/c.txt"), at("s/d.doc")]);
    r.key(Key::Escape, NONE);
    assert!(r.calm());
    r.mark(&[]);

    r.key(Key::F7, ALT);
    assert_eq!(find(&mut r).dirs, at("").trim_end_matches('/'));
    r.text("*.txt");
    r.key(Key::Enter, NONE);
    assert_eq!(found(&mut r), [at("a.txt"), at("b.txt"), at("s/c.txt")]);
    assert_eq!(retr(&fs), 0, "a search by name fetches nothing");

    // for a text the files that fit are fetched, and only those
    r.click(Role::CheckBox, "Text suchen:", 0);
    r.fill(2, "needle");
    r.click(Role::Button, "Suche starten", 0);
    assert_eq!(found(&mut r), [at("a.txt"), at("s/c.txt")]);
    assert_eq!(retr(&fs), 3);
    // once more within the finds
    r.key(Key::F2, NONE);
    r.fill(2, "again");
    r.click(Role::Button, "Suche starten", 0);
    assert_eq!(found(&mut r), [at("s/c.txt")]);
    assert_eq!(retr(&fs), 5);
    r.key(Key::F2, NONE);

    // what no server tells is said before the search
    r.app.window::<find::Find>().unwrap().q.attr_on = true;
    r.click(Role::Button, "Suche starten", 0);
    assert!(r.info().1.starts_with("Auf einem Server geht die Suche nach"));
    r.key(Key::Enter, NONE);
    r.app.window::<find::Find>().unwrap().q.attr_on = false;

    // the viewer comes in front of the window
    r.key(Key::End, NONE);
    r.key(Key::F3, NONE);
    r.wait();
    assert!(matches!(r.app.dlg, Dlg::View(_)));
    r.key(Key::Escape, NONE);
    r.settle();
    assert!(r.app.window::<find::Find>().is_some());
    // nothing of this computer is deleted for a find up there
    r.key(Key::Delete, NONE);
    assert!(r.info().1.contains("im Dateifenster löschen"));
    r.key(Key::Enter, NONE);
    r.key(Key::Enter, NONE);
    r.wait();
    assert!(r.calm());
    assert_eq!((r.app.panels[0].remote.clone().unwrap().1.as_str(), r.cur(0)), ("/pub/s", "c.txt"));

    // another folder by its address; copies of the finds in the panel, after a question
    r.key(Key::F7, ALT);
    r.fill(1, &format!("ftp://127.0.0.1:{port}/else;ftp://127.0.0.1:{port}/none"));
    r.click(Role::Button, "Suche starten", 0);
    assert_eq!(found(&mut r), [format!("ftp://127.0.0.1:{port}/else/e.txt")]);
    assert!(r.sees(Role::Button, "[1 Dateien und 0 Verzeichnisse gefunden, 1 nicht lesbar]"));
    r.click(Role::Button, "anwenden", 0);
    assert!(matches!(&r.app.dlg, Dlg::Confirm { text, .. } if text.contains("bleibt auf dem Server")));
    r.key(Key::Enter, NONE);
    r.wait();
    assert!(r.calm() && r.app.panels[0].remote.is_none());
    let copy = r.app.panels[0].dir.join(r.names(0)[1]);
    assert_eq!(std::fs::read(copy).unwrap(), b"needle");

    // a server nobody is connected to
    r.key(Key::F7, ALT);
    r.fill(1, "ftp://nowhere.example/x");
    r.click(Role::Button, "Suche starten", 0);
    assert!(r.info().1.ends_with("Mit diesem Server besteht keine Verbindung."));
    r.key(Key::Enter, NONE);
    r.key(Key::Escape, NONE);
    assert!(r.calm());
}

/// A web server for a few files (path -> content). It knows ranges unless the path has "whole" in it.
/// The second value collects the head of every request.
fn web(files: &[(&str, &str)]) -> (u16, Arc<Mutex<String>>) {
    let files: BTreeMap<String, String> = files.iter().map(|(p, c)| (p.to_string(), c.to_string())).collect();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen = Arc::new(Mutex::new(String::new()));
    let log = seen.clone();
    std::thread::spawn(move || {
        for mut s in listener.incoming().flatten() {
            let head: Vec<String> =
                BufReader::new(&s).lines().map_while(Result::ok).take_while(|l| !l.is_empty()).collect();
            *log.lock().unwrap() += &(head.join("\n") + "\n");
            let path = head.first().and_then(|l| l.split(' ').nth(1)).unwrap_or_default();
            let Some(all) = files.get(path) else {
                let _ = s.write_all(b"HTTP/1.1 404 no\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                continue;
            };
            let range = head.iter().find_map(|l| l.to_lowercase().strip_prefix("range: bytes=").map(String::from));
            let range = range.filter(|_| !path.contains("whole")).and_then(|r| {
                let (a, b) = r.split_once('-')?;
                Some((a.parse::<usize>().ok()?, b.parse().map_or(all.len(), |b: usize| b + 1)))
            });
            let (code, more, body) = match range {
                Some((a, b)) => {
                    ("206 part", format!("Content-Range: bytes {a}-{}/{}\r\n", b - 1, all.len()), &all[a..b])
                }
                None => ("200 ok", String::new(), all.as_str()),
            };
            let _ = s.write_all(
                format!(
                    "HTTP/1.1 {code}\r\nContent-Length: {}\r\n{more}Last-Modified: Sun, 12 Jan 2020 10:00:00 GMT\r\n\
                     Connection: close\r\n\r\n{body}",
                    body.len()
                )
                .as_bytes(),
            );
            let _ = s.shutdown(std::net::Shutdown::Write);
            let _ = s.read(&mut [0; 64]);
        }
    });
    (port, seen)
}

#[test]
fn downloads_by_address_and_from_a_list_file() {
    let long: String = (0..9000).map(|n| char::from(b'a' + (n % 23) as u8)).collect();
    let (port, seen) = web(&[("/f/long.bin", &long), ("/f/whole.bin", &long), ("/f/n%20%C3%BC.txt", "text")]);
    let (ftp_port, _fs) = ftp::fake_server(&[("/pub/docs/a.txt", b"A")]);
    let mut r = Rig::plain("webget", &[("down/", ""), ("lists/", "")]);
    r.go(1, "down");
    let at = format!("http://127.0.0.1:{port}/f");
    let get = |r: &mut Rig, url: &str| {
        r.menu("Netz", "Von Adresse herunterladen...");
        r.fill(0, url);
        r.click(Role::Button, "OK", 0);
        r.settle();
    };

    // the login goes into the request and nowhere else; name and time come from the server
    get(&mut r, &format!("http://me:geheim@127.0.0.1:{port}/f/n ü.txt"));
    r.wait();
    assert!(r.calm());
    assert_eq!((r.read("down/n ü.txt"), time(&r, "down/n ü.txt")), ("text".into(), THEN));
    let login = format!("Basic {}", ftp::base64(b"me:geheim"));
    assert!(seen.lock().unwrap().contains(&login));
    assert!(!r.app.conf_extra().contains("geheim"));
    get(&mut r, "gopher://x/y");
    assert!(matches!(r.app.dlg, Dlg::Tool(_)));
    r.click(Role::Button, "Abbrechen", 0);
    get(&mut r, &format!("{at}/none"));
    r.wait();
    assert!(r.said().1.contains("404"));
    assert!(!r.has("down/none") && !r.has("down/none.part"));

    // a started one goes on where the server can do that, else it starts again only when told to
    std::fs::write(r.p("down/long.bin.part"), &long[..5000]).unwrap();
    get(&mut r, &format!("{at}/long.bin"));
    r.asked();
    r.click(Role::Button, "Fortsetzen", 0);
    r.wait();
    assert!(r.calm() && r.read("down/long.bin") == long && !r.has("down/long.bin.part"));
    assert!(seen.lock().unwrap().to_lowercase().contains("range: bytes=5000-\n"));
    std::fs::write(r.p("down/whole.bin.part"), &long[..5000]).unwrap();
    get(&mut r, &format!("{at}/whole.bin"));
    r.asked();
    r.click(Role::Button, "Fortsetzen", 0);
    r.asked();
    assert!(r.greyed("Fortsetzen") && r.read("down/whole.bin.part") == long[..5000]);
    r.click(Role::Button, "Überschreiben", 0);
    r.wait();
    assert_eq!(r.read("down/whole.bin"), long);

    // a list out of a file: web and FTP lines, notes, a target of its own; what failed is still in the list
    let own = r.p("down/own.txt").display().to_string();
    let list = format!("# mine\n{at}/n%20%C3%BC.txt -> {own}\nftp://127.0.0.1:{ftp_port}/pub/docs/\n{at}/none\n");
    std::fs::write(r.p("lists/in.txt"), list).unwrap();
    let file = r.p("lists/in.txt").display().to_string();
    r.menu("Netz", "Download-Liste...");
    r.fill(1, &file); // the text above is a field of another kind
    r.click(Role::Button, "Laden", 0);
    // saving onto a file that exists is asked first
    r.click(Role::Button, "Speichern", 0);
    assert!(matches!(&r.app.dlg, Dlg::Confirm { title, .. } if title == "Überschreiben"));
    r.click(Role::Button, "Nein", 0);
    r.settle();
    r.click(Role::Button, "Alle herunterladen", 0);
    r.wait();
    assert!(r.said().1.contains("/f/none"));
    assert_eq!((r.read("down/own.txt"), r.read("down/docs/a.txt")), ("text".into(), "A".into()));
    let left: Vec<String> = r.app.set.recs("ftplist").into_iter().flatten().collect();
    assert_eq!(left, ["# mine".to_string(), format!("{at}/none")]);
}

#[test]
fn a_certificate_nobody_knows_is_shown_and_kept_only_when_trusted() {
    use rustls::{pki_types::PrivatePkcs8KeyDer, ServerConfig, ServerConnection, StreamOwned};
    let cert = rcgen::generate_simple_self_signed(vec!["127.0.0.1".into()]).unwrap();
    let key = PrivatePkcs8KeyDer::from(cert.signing_key.serialize_der()).into();
    let config = ServerConfig::builder_with_provider(ftp::crypto())
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![cert.cert.der().clone()], key)
        .unwrap();
    let config = Arc::new(config);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for s in listener.incoming().flatten() {
            let mut io = StreamOwned::new(ServerConnection::new(config.clone()).unwrap(), s);
            // the server is full, but it said so over TLS
            let _ = io.write_all(b"530 full\r\n");
            let _ = io.read(&mut [0; 64]);
        }
    });
    let mut r = Rig::plain("ftpcert", &[]);
    let e = ftpdlg::Entry {
        name: "S".into(),
        host: "127.0.0.1".into(),
        port,
        ssl: true,
        implicit: Some(true),
        ..Default::default()
    };
    r.app.ftp_with_pass(e.clone());
    r.wait();
    assert!(r.sees(Role::Label, "Zertifikat des Servers prüfen"));
    // Enter is no consent
    r.key(Key::Enter, NONE);
    assert!(matches!(r.app.dlg, Dlg::Tool(_)));
    r.click(Role::Button, "Abbrechen", 0);
    assert!(r.calm() && r.app.set.recs("ftp.pins").is_empty());
    r.app.ftp_with_pass(e.clone());
    r.wait();
    r.click(Role::Button, "Vertrauen", 0);
    r.wait();
    assert!(r.said().1.contains("530 full"));
    assert_eq!(r.app.set.recs("ftp.pins")[0][0], format!("127.0.0.1:{port}"));

    // another certificate than the trusted one: a warning, not a quiet change
    r.app.set.set_recs("ftp.pins", &[vec![format!("127.0.0.1:{port}"), "ab".repeat(32)]]);
    r.app.ftp_with_pass(e);
    r.wait();
    assert!(r.sees(Role::Label, "Achtung: Das Zertifikat des Servers ist ein anderes"));
    r.click(Role::Button, "Abbrechen", 0);
    assert_eq!(r.app.set.recs("ftp.pins")[0][1], "ab".repeat(32));
}

#[test]
fn rights_and_space_of_what_is_marked_on_the_server() {
    let (port, fs) = ftp::fake_server(&[("/pub/a.txt", b"12345"), ("/pub/d/b.txt", b"678")]);
    let mut r = Rig::plain("ftprights", &[]);
    cmd(&mut r, "cm_FtpChmod");
    assert_eq!(r.said().0, "FTP");
    connect(&mut r, port);
    enter(&mut r, "pub");
    r.mark(&["a.txt"]);
    r.menu("Netz", "Rechte ändern...");
    assert_eq!(r.input(), "755");
    r.fill(0, "640");
    r.key(Key::Enter, NONE);
    r.wait();
    assert!(r.calm() && on_server(&fs, "/.seen").unwrap().contains("SITE CHMOD 640 /pub/a.txt"));
    r.mark(&["a.txt", "d"]);
    r.app.todo.push(Cmd::CalcSpace);
    r.settle();
    r.wait();
    assert!(r.said().1.starts_with("2 Datei(en), 1 Verzeichnis(se)\n8 Bytes"));
    r.menu("Netz", "Befehl an den Server...");
    r.fill(0, "OPTS X");
    r.key(Key::Enter, NONE);
    r.wait();
    assert_eq!(r.said().1, "200 ok");
}

/// The server tells "A.txt" from "a.txt", the target may not: the second one never takes the place of the first unasked.
#[test]
fn names_that_differ_only_in_case_are_asked_about() {
    let (port, fs) = ftp::fake_server(&[("/pub/A.txt", b"big"), ("/pub/a.txt", b"small"), ("/pub/b.txt", b"b")]);
    let mut r = Rig::plain("ftpcase", &[("here/A.txt", "old"), ("here/a.txt", "old"), ("here/b.txt", "old")]);
    r.go(1, "here");
    connect(&mut r, port);
    enter(&mut r, "pub");
    r.mark(&["A.txt", "a.txt", "b.txt"]);
    move_to(&mut r, "");
    r.asked();
    r.click(Role::Button, "Alle überschreiben", 0);
    r.asked();
    r.click(Role::Button, "Überspringen", 0);
    r.wait();
    assert!(r.calm());
    // the one left out is still on the server, the other two are here
    let left = ["/pub/A.txt", "/pub/a.txt", "/pub/b.txt"].map(|p| on_server(&fs, p));
    assert_eq!(left.iter().flatten().count(), 1, "{left:?}");
    assert_ne!(Some(r.read("here/A.txt")), left[0]);
    assert_eq!(r.read("here/b.txt"), "b");
}
