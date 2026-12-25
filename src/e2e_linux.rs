//! What only Linux has, played through the window: the programs of a made-up desktop open files. Nothing is started,
//! the calls are recorded.
use crate::e2e::*;
use crate::*;
use egui::Role;

/// A test world with the programs and lists of a desktop in it.
fn desk(name: &str, files: &[(&str, &str)]) -> Rig {
    let mut r = Rig::new(name, files);
    let entry = |id: &str, text: &str| {
        write(
            &r,
            &format!("xdg/sys/applications/{id}.desktop"),
            &format!("[Desktop Entry]\nType=Application\n{text}\n"),
        );
    };
    entry("view", "Name=Viewer\nName[de]=Betrachter\nExec=view %U\nMimeType=image/png;image/jpeg;");
    entry("paint", "Name=Paint\nExec=paint %f\nMimeType=image/png;");
    entry("gone", "Name=Gone\nExec=gone %f\nTryExec=/no/such/program\nMimeType=image/png;");
    entry("nano", "Name=Nano\nExec=nano %F\nTerminal=true\nMimeType=text/plain;");
    entry("bus", "Name=Bus\nDBusActivatable=true\nMimeType=audio/x-test;");
    write(
        &r,
        "xdg/sys/mime/globs2",
        "50:image/png:*.png\n50:text/plain:*.txt\n50:video/x-test:*.vid\n50:text/html:*.html\n50:audio/x-test:*.aud\n",
    );
    write(&r, "xdg/sys/mime/subclasses", "text/html text/plain\n");
    write(&r, "xdg/sys/mime/magic", "MIME-Magic\0\n[50:image/png]\n>0=\0\x04PNG!\n");
    write(&r, "xdg/term/xterm", "");
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(r.p("xdg/term/xterm"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let term = r.p("xdg/term/xterm").display().to_string();
    r.set("viewer.terminal", &term);
    apps::FAKE.with(|f| *f.borrow_mut() = Some(apps::Env::below(&r.p("xdg"))));
    apps::DESKTOP.with(|d| d.borrow_mut().clear());
    started();
    r
}

fn write(r: &Rig, rel: &str, text: &str) {
    std::fs::create_dir_all(r.p(rel).parent().unwrap()).unwrap();
    std::fs::write(r.p(rel), text).unwrap();
}

/// Whether a text stands somewhere in the window.
fn shows(r: &Rig, text: &str) -> bool {
    r.nodes.iter().any(|(_, n)| [n.label(), n.value()].into_iter().flatten().any(|s| s.contains(text)))
}

/// What was started since the last look.
fn started() -> Vec<Vec<String>> {
    lnx::STARTED.with(|s| std::mem::take(&mut *s.borrow_mut()))
}

#[test]
fn enter_opens_the_default_program_of_the_type() {
    let mut r = desk("xdg-open", &[("a b.png", "x"), ("c.png", "x"), ("noending", "PNG! and more"), ("t.txt", "x")]);
    let uri = |r: &Rig, n: &str| clip::uri(&r.p(n));
    // no list names one: the first program made for the type that is really there
    r.on("c.png");
    r.key(Key::Enter, NONE);
    assert_eq!(started(), [["view".to_string(), uri(&r, "c.png")]]);
    // the list of the system, that of the person, and that of the person for this desktop, each stronger
    write(&r, "xdg/etc/mimeapps.list", "[Default Applications]\nimage/png=gone.desktop;paint.desktop;\n");
    r.key(Key::Enter, NONE);
    assert_eq!(started(), [["paint".to_string(), r.p("c.png").display().to_string()]]);
    write(&r, "xdg/config/mimeapps.list", "[Default Applications]\nimage/png=view.desktop\n");
    r.key(Key::Enter, NONE);
    assert_eq!(started()[0][0], "view");
    write(&r, "xdg/config/kde-mimeapps.list", "[Default Applications]\nimage/png=paint.desktop\n");
    apps::DESKTOP.with(|d| *d.borrow_mut() = "KDE".into());
    // a file without an ending is known by its content
    r.on("noending");
    r.key(Key::Enter, NONE);
    assert_eq!(started(), [["paint".to_string(), r.p("noending").display().to_string()]]);
    apps::DESKTOP.with(|d| d.borrow_mut().clear());
    // marked files of one type go to one start; the text among them does not
    r.on("a b.png");
    r.key(Key::Insert, NONE);
    r.on("t.txt");
    r.key(Key::Insert, NONE);
    r.on("c.png");
    r.key(Key::Insert, NONE);
    r.on("c.png");
    r.key(Key::Enter, NONE);
    assert_eq!(started(), [["view".to_string(), uri(&r, "c.png"), uri(&r, "a b.png")]]);
}

#[test]
fn a_type_without_a_program_asks_for_one() {
    let mut r = desk("xdg-none", &[("film.vid", "x"), ("s.aud", "x"), ("p.png", "x")]);
    r.on("film.vid");
    r.key(Key::Enter, NONE);
    assert!(started().is_empty());
    assert!(shows(&r, "Für diesen Dateityp ist kein Programm eingerichtet"));
    // it is chosen for ever
    r.click(Role::Button, "Betrachter", 0);
    r.click(Role::CheckBox, "Diesen Dateityp immer damit öffnen", 0);
    r.click(Role::Button, "OK", 0);
    assert!(matches!(r.app.dlg, Dlg::None));
    assert_eq!(started(), [["view".to_string(), clip::uri(&r.p("film.vid"))]]);
    assert!(r.read("xdg/config/mimeapps.list").contains("video/x-test=view.desktop;"));
    r.key(Key::Enter, NONE);
    assert_eq!(started()[0][0], "view");
    // "Open with" has the default first and marked, then the others of the type
    r.on("p.png");
    r.app.todo.push(Cmd::OpenWith);
    r.settle();
    assert!(shows(&r, "Betrachter  (Standard)") && !shows(&r, "Gone"));
    r.key(Key::Escape, NONE);
    // a program that is only started over the bus
    r.on("s.aud");
    r.key(Key::Enter, NONE);
    assert_eq!(started()[0][..3], ["gapplication", "launch", "bus"]);
}

#[test]
fn viewer_and_editor_come_from_the_desktop() {
    let mut r = desk("xdg-f4", &[("p.png", "x"), ("w.html", "x"), ("run.sh", "#!/bin/sh\n")]);
    r.on("p.png");
    r.app.todo.push(Cmd::ViewExt);
    r.settle();
    assert_eq!(started()[0][0], "view");
    // F4 takes the program for plain text, here one for the terminal
    r.on("w.html");
    r.key(Key::F4, NONE);
    let s = started();
    assert!(s[0][0].ends_with("/xterm"));
    assert_eq!(s[0][1..], ["-e".to_string(), "nano".into(), r.p("w.html").display().to_string()]);
    // the person's own list for a type goes before the desktop's
    r.app.set.set_recs("assoc", &[["*.png", "open", "open", "mine \"%1\""].map(String::from).to_vec()]);
    r.on("p.png");
    r.key(Key::Enter, NONE);
    assert!(started().is_empty() && matches!(r.app.dlg, Dlg::None));
    // a script runs in the terminal once it may run; before that it is a text
    r.on("run.sh");
    r.key(Key::Enter, NONE);
    assert_eq!(started()[0][2], "nano");
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(r.p("run.sh"), std::fs::Permissions::from_mode(0o755)).unwrap();
    r.key(Key::Enter, NONE);
    assert_eq!(started()[0].last(), Some(&r.p("run.sh").display().to_string()));
}

#[test]
fn rights_show_in_the_list_and_change_below_folders() {
    use std::os::unix::fs::{symlink, PermissionsExt};
    let mut r = Rig::new("rights", &[("d/sub/a.txt", "x"), ("d/b.txt", "x"), ("away.txt", "x")]);
    let mode = |r: &Rig, n: &str| std::fs::metadata(r.p(n)).unwrap().permissions().mode() & 0o7777;
    for (n, m) in [("d/sub", 0o755), ("d/sub/a.txt", 0o644), ("d/b.txt", 0o600), ("away.txt", 0o600), ("d", 0o755)] {
        std::fs::set_permissions(r.p(n), std::fs::Permissions::from_mode(m)).unwrap();
    }
    // a link below the folder leads out of it
    symlink(r.p("away.txt"), r.p("d/link")).unwrap();
    r.app.reload();
    let attr = |r: &Rig, n: &str| r.app.panels[0].entries.iter().find(|e| e.name == n).unwrap().attr.clone();
    assert_eq!((attr(&r, "d").as_str(), attr(&r, "away.txt").as_str()), ("rwxr-xr-x", "rw-------"));
    r.on("d");
    r.menu("Dateien", "Dateiattribute ändern...");
    r.click(Role::CheckBox, "Unterordner einschließen", 0);
    // the group may write and run: two clicks on grey boxes; "run" is for folders only
    r.click(Role::CheckBox, "schreiben", 1);
    r.click(Role::CheckBox, "ausführen", 1);
    r.click(Role::CheckBox, "„ausführen“ nur bei Ordnern setzen", 0);
    r.click(Role::Button, "OK", 0);
    r.wait();
    assert!(r.calm());
    assert_eq!([mode(&r, "d"), mode(&r, "d/sub")], [0o775, 0o775]);
    assert_eq!([mode(&r, "d/sub/a.txt"), mode(&r, "d/b.txt"), mode(&r, "away.txt")], [0o664, 0o620, 0o600]);
    // the list says so, and where a link leads
    r.go(0, "d");
    assert_eq!(attr(&r, "b.txt"), "rw--w----");
    // taking everything away works from the inside out
    r.go(0, "");
    r.on("d");
    r.menu("Dateien", "Dateiattribute ändern...");
    r.click(Role::CheckBox, "Unterordner einschließen", 0);
    for _ in 0..2 {
        r.click(Role::CheckBox, "lesen", 0);
        r.click(Role::CheckBox, "ausführen", 0);
    }
    r.click(Role::Button, "OK", 0);
    r.wait();
    // a closed folder is opened again to look into it
    for (n, m) in [("d", 0o275), ("d/sub", 0o275), ("d/sub/a.txt", 0o264)] {
        assert_eq!(mode(&r, n), m);
        std::fs::set_permissions(r.p(n), std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

#[test]
fn saved_server_password_lies_in_the_keyring() {
    let mut r = Rig::plain("ring", &[]);
    keyring::fake(&r.p("ring"));
    let window = ftpdlg::Details::new(&r.app, None, String::new());
    r.app.tool(window);
    r.settle();
    // title, server, user, password
    for (i, t) in ["mine", "127.0.0.1:1", "eva", "ge heim"].into_iter().enumerate() {
        if i == 3 {
            r.click(Role::CheckBox, "Bei jeder Verbindung fragen", 0);
        }
        r.fill(i, t);
    }
    assert!(r.sees(Role::Label, "Liegt im Schlüsselbund deines Kontos."));
    r.click(Role::Button, "OK", 0);
    r.wait();
    let e = r.app.ftps[0].clone();
    assert!(e.pass.starts_with(keyring::PREFIX) && !r.app.conf_extra().contains("ge heim"));
    let kept = |to: &str| keyring::slot(&e.pass, to).unwrap().load();
    assert_eq!(kept("ftp://eva@127.0.0.1:1").as_deref(), Some("ge heim"));
    // the kept password connects without a question (nothing listens there: an error, no password window)
    r.app.ftp_with_pass(e.clone());
    r.wait();
    r.wait();
    assert!(!r.said().1.is_empty());
    // another server does not get it
    let mut other = e.clone();
    other.host = "localhost".into();
    r.app.ftp_with_pass(other);
    r.wait();
    assert!(r.sees(Role::Label, "Serverpasswort für eva@localhost:1"));
    keyring::FAKE.with(|f| *f.borrow_mut() = None);
}

#[test]
fn small_pictures_and_fast_lists_come_from_the_desktop() {
    use std::os::unix::fs::PermissionsExt;
    let mut r = desk("makers", &[("a.vid", "x"), ("sub/b.txt", "x")]);
    let script = |r: &Rig, rel: &str, text: &str| {
        write(r, rel, text);
        std::fs::set_permissions(r.p(rel), std::fs::Permissions::from_mode(0o755)).unwrap();
        r.p(rel).display().to_string()
    };
    image::RgbImage::new(8, 4).save(r.p("made.png")).unwrap();
    let made = r.p("made.png").display().to_string();
    let maker =
        script(&r, "xdg/bin/maker", &format!("#!/bin/sh\n[ \"$1\" = 64 ] && [ -f \"$2\" ] && cp '{made}' \"$3\"\n"));
    let entry = format!("[Thumbnailer Entry]\nTryExec={maker}\nExec={maker} %s %i %o\nMimeType=video/x-test;\n");
    write(&r, "xdg/sys/thumbnailers/t.thumbnailer", &entry);
    let pic = thumbs::system(&r.p("a.vid"), 64).unwrap();
    assert_eq!((pic.width(), pic.height()), (8, 4));
    assert!(thumbs::system(&r.p("sub/b.txt"), 64).is_none());
    // the list of plocate: what lies below the folder; a name that would be a pattern goes the usual way
    let list = script(&r, "xdg/bin/plocate", "#!/bin/sh\n[ \"$1\" = -- ] && echo \"${2}b.txt\"\n");
    let found = fastsearch::located(Path::new(&list), &r.p("sub")).unwrap();
    assert_eq!(String::from_utf8(found).unwrap().trim(), r.p("sub/b.txt").display().to_string());
    assert!(fastsearch::located(Path::new(&list), Path::new("/a[b]")).is_err());
    r.settle();
}

#[test]
fn a_locked_folder_offers_the_administrator() {
    use std::os::unix::fs::PermissionsExt;
    let mut r = Rig::plain("locked", &[("d/a.txt", "x"), ("d/b.txt", "x"), ("new.txt", "y")]);
    let lock = |r: &Rig, m| std::fs::set_permissions(r.p("d"), std::fs::Permissions::from_mode(m)).unwrap();
    lock(&r, 0o500);
    if std::fs::write(r.p("d/probe"), "").is_ok() {
        // the administrator is never refused anything (the build containers run as one)
        return lock(&r, 0o700);
    }
    let asks = |r: &Rig| matches!(&r.app.dlg, Dlg::Confirm { title, .. } if title == "Fehlende Rechte");
    // copying into it, deleting in it, renaming and a new folder: each is offered again, and then done
    r.go(1, "d");
    r.on("new.txt");
    r.key(Key::F5, NONE);
    r.key(Key::Enter, NONE);
    r.wait();
    assert!(asks(&r) && !r.has("d/new.txt"));
    lock(&r, 0o700);
    r.key(Key::Enter, NONE);
    r.wait();
    assert!(r.calm() && r.has("d/new.txt"));
    lock(&r, 0o500);
    r.key(Key::Tab, NONE);
    r.on("a.txt");
    r.key(Key::Delete, SHIFT);
    r.key(Key::Enter, NONE);
    r.wait();
    assert!(asks(&r) && r.has("d/a.txt"));
    lock(&r, 0o700);
    r.key(Key::Enter, NONE);
    r.wait();
    assert!(r.calm() && !r.has("d/a.txt"));
    lock(&r, 0o500);
    r.on("b.txt");
    r.app.do_rename("c.txt");
    assert!(asks(&r));
    lock(&r, 0o700);
    r.settle();
    r.key(Key::Enter, NONE);
    r.wait();
    assert!(r.calm() && r.has("d/c.txt") && !r.has("d/b.txt"));
}

#[test]
fn programs_start_as_the_administrator_and_as_another_user() {
    use std::os::unix::fs::PermissionsExt;
    let mut r = desk("other-rights", &[("t.txt", "x"), ("a=b/tool", "\x7fELF")]);
    for (name, text) in [("tool", "\x7fELF..libc.so.6"), ("window", "\x7fELF..libgtk-3.so.0"), ("a=b/tool", "\x7fELF")]
    {
        write(&r, name, text);
        std::fs::set_permissions(r.p(name), std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    r.app.reload();
    r.settle();
    let to = format!("--chdir={}", r.base.display());
    let path = |r: &Rig, n: &str| r.p(n).display().to_string();
    // a tool runs in a terminal, and each word stays a word of its own
    r.app.run_line("*./tool \"a b;$(x)\" -y");
    let s = started().remove(0);
    let from = s.iter().position(|w| w == "pkexec").unwrap();
    assert_eq!(s[0], path(&r, "xdg/term/xterm"));
    assert!(!s[from - 2].contains("tool"));
    assert_eq!(
        s[from..],
        ["pkexec", "/usr/bin/env", &to, &r.base.join("./tool").display().to_string(), "a b;$(x)", "-y"]
    );
    // `env` would run the word behind such a path
    r.app.run_line("*./a=b/tool rm");
    assert!(started().is_empty() && r.said().1.contains("\"=\""));
    r.app.run_line("*./gone");
    assert!(started().is_empty() && r.said().1.contains("./gone"));
    // another user: only one that exists; the program of the type opens a text
    r.on("t.txt");
    r.app.command("cm_OpenAsUser");
    r.settle();
    assert_eq!(r.input(), "root");
    r.fill(0, "--no such user");
    r.key(Key::Enter, NONE);
    assert!(started().is_empty() && r.said().1.contains("--no such user"));
    r.on("tool");
    r.app.command("cm_OpenAsUser");
    r.settle();
    r.fill(0, "daemon");
    r.key(Key::Enter, NONE);
    let s = started().remove(0);
    let from = s.iter().position(|w| w == "pkexec").unwrap();
    assert_eq!(s[from..], ["pkexec", "--user", "daemon", "/usr/bin/env", &to, &path(&r, "tool")]);
    // the name is offered the next time
    r.app.command("cm_OpenAsUser");
    r.settle();
    assert_eq!(r.input(), "daemon");
    r.key(Key::Escape, NONE);
    assert!(r.calm());
}

/// A name of bytes that are no UTF-8 is shown, and copying, renaming, moving, packing and deleting mean that file and
/// not the one whose name looks alike.
#[test]
fn names_that_are_no_text_mean_their_own_file() {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
    let mut r = Rig::new("raw-names", &[("caf\u{fffd}.txt", "the other one"), ("d/x", "")]);
    let odd = |dir: PathBuf, n: &[u8]| dir.join(OsStr::from_bytes(n));
    let read = |p: PathBuf| std::fs::read_to_string(p).unwrap_or_default();
    let (one, two) = (odd(r.base.clone(), b"caf\xe9.txt"), odd(r.base.clone(), b"caf\xe8.txt"));
    std::fs::write(&one, "one").unwrap();
    std::fs::write(&two, "two").unwrap();
    std::fs::create_dir(odd(r.base.clone(), b"dir\xff")).unwrap();
    r.go(1, "d");
    r.go(0, "");
    let name = |p: &PathBuf| raw::Raw::text(p.file_name().unwrap());
    assert!(r.names(0).iter().filter(|n| n.starts_with("caf")).count() == 3 && name(&one) != name(&two));
    // F5: both arrive under their real names, the third stays behind
    r.mark(&[&name(&one), &name(&two)]);
    r.key(Key::F5, NONE);
    r.key(Key::Enter, NONE);
    r.wait();
    assert!(r.calm(), "{:?}", r.labels(Role::Label));
    let to = |n: &[u8]| odd(r.base.join("d"), n);
    assert_eq!((read(to(b"caf\xe9.txt")), read(to(b"caf\xe8.txt"))), ("one".into(), "two".into()));
    assert_eq!(std::fs::read_dir(r.p("d")).unwrap().count(), 3);
    // Shift+F6: another name with the same byte in it, then one of plain text
    r.app.reload();
    r.on(&name(&one));
    let kept = name(&one).replace("caf", "tee");
    r.app.do_rename(&kept);
    assert_eq!(read(odd(r.base.clone(), b"tee\xe9.txt")), "one");
    r.settle();
    r.app.do_rename("tee.txt");
    r.settle();
    assert_eq!((r.read("tee.txt"), read(two.clone())), ("one".into(), "two".into()));
    // the folder: in, up again, and the path line as text leads there
    let dir = odd(r.base.clone(), b"dir\xff");
    r.on(&name(&dir));
    r.key(Key::Enter, NONE);
    assert_eq!(r.dir(0), dir);
    let line = r.app.panels[0].shown();
    r.key(Key::Backspace, NONE);
    r.settle();
    assert_eq!((r.dir(0), r.cur(0)), (r.base.clone(), name(&dir).as_str()));
    r.app.open_place(0, &line);
    assert_eq!(r.dir(0), dir);
    r.go(0, "");
    // packed with "move" and unpacked again: nothing is lost, and the names are the same again
    std::fs::write(&one, "one").unwrap();
    r.app.reload();
    r.mark(&[&name(&one), &name(&two)]);
    r.key(Key::F5, ALT);
    let zip = r.p("p.zip");
    let Dlg::Pack(d) = &mut r.app.dlg else { panic!("no window") };
    (d.target, d.mv) = (format!("zip:{}", zip.display()), true);
    r.key(Key::Enter, NONE);
    // the names are none that every packer reads
    r.click(Role::Button, "Als UTF-8 speichern", 0);
    r.wait();
    assert!(zip.is_file() && !one.exists() && !two.exists(), "{:?}", r.labels(Role::Label));
    r.app.start(Job::unpack("u", &zip, "", None, &r.base).unwrap());
    r.wait();
    assert_eq!((read(one.clone()), read(two.clone())), ("one".into(), "two".into()));
    r.app.reload();
    // F8: only the one under the cursor
    r.on(&name(&two));
    r.key(Key::F8, SHIFT);
    r.key(Key::Enter, NONE);
    r.wait();
    assert!(!two.exists() && r.read("caf\u{fffd}.txt") == "the other one");
}
