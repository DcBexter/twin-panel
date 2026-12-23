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
