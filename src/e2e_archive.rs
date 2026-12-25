//! Working inside archives, played through without a window.
use super::*;
use crate::e2e::*;
use egui::{Event, Role};

/// A rig with archives made from its files: the name of each, and what goes in.
fn rig(name: &str, files: &[(&str, &str)], arcs: &[(&str, &[&str])]) -> Rig {
    let mut r = Rig::plain(name, files);
    let tmp = r.p("tmp");
    std::fs::create_dir_all(&tmp).unwrap();
    r.set("zip.verzeichnis_fuer_temporaere", "1");
    r.set("zip.temp", &tmp.display().to_string());
    r.set("kopieren.f8_entf_loescht", "0");
    for (arc, srcs) in arcs {
        let srcs: Vec<PathBuf> = srcs.iter().map(|s| r.p(s)).collect();
        let add = pack::items(&srcs, true, true, false, false).unwrap();
        let c = arcedit::Change { add, ..Default::default() };
        let (conf, to) = (r.app.pack_conf(), r.p(arc));
        let kind = conf.kind(arc).unwrap();
        let (how, stop, note) = (Default::default(), Default::default(), Default::default());
        arcedit::change((&to, kind), &conf, &c, &how, &stop, &note).unwrap();
    }
    r.app.reload();
    r.settle();
    r
}

/// Shows the archive `arc` of the base folder in the panel `i`.
fn enter(r: &mut Rig, i: usize, arc: &str) {
    side(r, i);
    r.go(i, "");
    r.on(arc);
    r.key(Key::Enter, NONE);
    r.wait();
    assert!(r.app.panels[i].zip.is_some(), "{arc}");
}

fn side(r: &mut Rig, i: usize) {
    if r.app.active != i {
        r.key(Key::Tab, NONE);
    }
}

/// The text of a file of the archive the active panel shows.
fn peek(r: &Rig, name: &str) -> String {
    let (arc, pre) = r.app.panels[r.app.active].zip.clone().unwrap();
    let b = fsops::read_head(&arc, Some(&format!("{pre}{name}")), 1000).unwrap();
    String::from_utf8(b).unwrap()
}

/// Presses the button of the window in front, which is the lowest with these words.
fn push(r: &mut Rig, label: &str) {
    let b = *r.all(Role::Button, label).last().unwrap_or_else(|| panic!("no button {label:?}"));
    r.act(b.0, egui::accesskit::Action::Click, None);
}

/// Frames until a question is in front.
fn asked(r: &mut Rig) -> String {
    for _ in 0..400 {
        if let Dlg::Confirm { text, .. } = &r.app.dlg {
            return text.clone();
        }
        std::thread::sleep(Duration::from_millis(5));
        r.run(vec![], NONE);
    }
    panic!("nothing was asked");
}

#[test]
fn archives_are_changed_like_folders() {
    let files = [("a.txt", "alpha"), ("b.txt", "beta"), ("d/in.txt", "inner"), ("out/", ""), ("new.txt", "new")];
    let all: &[&str] = &["a.txt", "b.txt", "d"];
    let mut r = rig("arcwork", &files, &[("x.zip", all), ("x.tar.zst", all), ("x.7z", all)]);
    for arc in ["x.zip", "x.tar.zst", "x.7z"] {
        enter(&mut r, 0, arc);
        assert_eq!(r.names(0), ["..", "d", "a.txt", "b.txt"], "{arc}");

        // F7, Shift+F6 and F8
        r.key(Key::F7, NONE);
        r.fill(0, "neu/tief");
        r.key(Key::Enter, NONE);
        r.wait();
        assert_eq!((r.cur(0), r.names(0).len()), ("neu", 5), "{arc}");
        r.on("a.txt");
        r.key(Key::F6, SHIFT);
        r.fill(0, "z.txt");
        r.key(Key::Enter, NONE);
        r.wait();
        assert_eq!((r.cur(0), peek(&r, "z.txt")), ("z.txt", "alpha".into()), "{arc}");
        // a name that is taken stays what it is
        r.key(Key::F6, SHIFT);
        r.fill(0, "b.txt");
        r.key(Key::Enter, NONE);
        r.wait();
        assert!(r.said().1.contains("gibt es schon"));
        assert_eq!((peek(&r, "z.txt"), peek(&r, "b.txt")), ("alpha".into(), "beta".into()), "{arc}");
        r.on("neu");
        r.key(Key::F8, NONE);
        r.click(Role::Button, "Ja", 0);
        r.wait();
        assert_eq!(r.names(0), ["..", "d", "b.txt", "z.txt"], "{arc}");

        // F4: a change in the editor goes back once that is confirmed
        r.on("z.txt");
        let before = arcwin::edited().len();
        r.key(Key::F4, NONE);
        r.wait();
        let local = arcwin::edited().last().unwrap().clone();
        assert!(arcwin::edited().len() > before && std::fs::read(&local).unwrap() == b"alpha");
        std::fs::write(&local, "edited outside").unwrap();
        assert!(asked(&mut r).contains("z.txt"));
        r.click(Role::Button, "Ja", 0);
        r.wait();
        assert_eq!(peek(&r, "z.txt"), "edited outside", "{arc}");
        // Shift+F4: a new file, which opens at once
        r.key(Key::F4, SHIFT);
        r.fill(0, "leer.txt");
        r.key(Key::Enter, NONE);
        r.wait();
        assert!(peek(&r, "leer.txt").is_empty() && arcwin::edited().last().unwrap().ends_with("leer.txt"));

        // F6 out of the archive: the file is on the disk, and in the archive no more
        r.go(1, "out");
        r.mark(&["z.txt", "d"]);
        r.key(Key::F6, NONE);
        r.key(Key::Enter, NONE);
        r.wait();
        assert_eq!((r.read("out/z.txt"), r.read("out/d/in.txt")), ("edited outside".into(), "inner".into()), "{arc}");
        assert_eq!(r.names(0), ["..", "b.txt", "leer.txt"], "{arc}");

        // back in again, with the question about what is there
        std::fs::write(r.p("out/b.txt"), "other").unwrap();
        r.app.reload();
        side(&mut r, 1);
        r.mark(&["z.txt", "b.txt"]);
        r.key(Key::F5, NONE);
        r.key(Key::Enter, NONE);
        r.wait();
        assert!(matches!(&r.app.dlg, Dlg::Choice { title, .. } if title.contains("b.txt")), "{arc}");
        r.click(Role::Button, "Die vorhandenen behalten, den Rest packen", 0);
        r.wait();
        side(&mut r, 0);
        assert_eq!((r.names(0).len(), peek(&r, "b.txt")), (4, "beta".into()), "{arc}");

        // cut and paste into it
        std::fs::write(r.p("new.txt"), "new").unwrap();
        r.app.clip = Some((vec![r.p("new.txt")], true));
        let text = r.p("new.txt").display().to_string();
        r.run(vec![Event::Paste(text)], NONE);
        r.wait();
        assert!(peek(&r, "new.txt") == "new" && !r.has("new.txt"), "{arc}");
        std::fs::remove_dir_all(r.p("out")).unwrap();
        std::fs::create_dir(r.p("out")).unwrap();
        r.app.reload();
        assert!(r.calm());
    }
}

#[test]
fn what_stays_behind_is_not_removed_from_the_archive() {
    let files = [("a.txt", "alpha"), ("b.txt", "beta"), ("out/a.txt", "mine")];
    let mut r = rig("arckeep", &files, &[("x.zip", &["a.txt", "b.txt"])]);
    enter(&mut r, 0, "x.zip");
    r.go(1, "out");
    r.key(Key::A, CTRL);
    r.key(Key::F6, NONE);
    r.key(Key::Enter, NONE);
    for _ in 0..100 {
        r.run(vec![], NONE);
    }
    r.click(Role::Button, "Überspringen", 0);
    r.wait();
    assert!(r.said().1.contains("Nicht alles"));
    assert_eq!((r.names(0).len(), r.read("out/a.txt"), r.read("out/b.txt")), (3, "mine".into(), "beta".into()));
}

#[test]
fn archives_in_archives_and_from_one_to_another() {
    let files = [("a.txt", "alpha"), ("b.txt", "beta"), ("deep/c.txt", "gamma")];
    let mut r = rig("arcnest", &files, &[("deep/in.7z", &["a.txt", "b.txt"])]);
    let c =
        arcedit::Change { add: pack::items(&[r.p("deep")], true, true, false, false).unwrap(), ..Default::default() };
    let conf = r.app.pack_conf();
    let none = (Default::default(), Default::default(), Default::default());
    arcedit::change((&r.p("outer.tgz"), pack::Kind::Tgz), &conf, &c, &none.0, &none.1, &none.2).unwrap();
    r.app.reload();

    // into the inner archive, a change there, and out again: the outer one has it
    enter(&mut r, 0, "outer.tgz");
    r.on("deep");
    r.key(Key::Enter, NONE);
    r.on("in.7z");
    r.key(Key::Enter, NONE);
    r.wait();
    assert_eq!(r.names(0), ["..", "a.txt", "b.txt"]);
    let shown = r.app.panels[0].shown().replace('\\', "/");
    assert!(shown.contains("outer.tgz/deep/in.7z"), "{shown}");
    r.on("a.txt");
    r.key(Key::F8, NONE);
    r.click(Role::Button, "Ja", 0);
    r.wait();
    assert_eq!(r.names(0), ["..", "b.txt"]);
    r.key(Key::Backspace, NONE);
    r.wait();
    assert_eq!((r.names(0), r.cur(0)), (vec!["..", "c.txt", "in.7z"], "in.7z"));
    r.key(Key::Enter, NONE);
    r.wait();
    assert_eq!(r.names(0), ["..", "b.txt"]);

    // the outer one was changed another way: nothing is written over
    let c = arcedit::Change {
        add: vec![(r.p("deep/in.7z"), "deep/in.7z".into(), false)],
        clash: arcedit::Clash::Replace,
        ..Default::default()
    };
    arcedit::change((&r.p("outer.tgz"), pack::Kind::Tgz), &conf, &c, &none.0, &none.1, &none.2).unwrap();
    r.on("b.txt");
    r.key(Key::F8, NONE);
    r.click(Role::Button, "Ja", 0);
    r.wait();
    assert!(r.said().1.contains("in.7z"));
    r.key(Key::Backspace, NONE);
    r.wait();
    r.on("in.7z");
    r.key(Key::Enter, NONE);
    r.wait();
    assert_eq!(r.names(0), ["..", "a.txt", "b.txt"]);

    // from one archive into another: F5 copies, F6 also takes it out of the first
    let c = arcedit::Change { add: vec![(r.p("deep/c.txt"), "c.txt".into(), false)], ..Default::default() };
    arcedit::change((&r.p("to.zip"), pack::Kind::Zip), &conf, &c, &none.0, &none.1, &none.2).unwrap();
    enter(&mut r, 1, "to.zip");
    side(&mut r, 0);
    r.on("a.txt");
    r.key(Key::F5, NONE);
    r.wait();
    assert!(matches!(&r.app.dlg, Dlg::Pack(d) if d.target.contains("to.zip") && !d.mv));
    r.key(Key::Enter, NONE);
    r.wait();
    assert_eq!((r.names(0).len(), r.names(1)), (3, vec!["..", "a.txt", "c.txt"]));
    r.on("b.txt");
    r.key(Key::F6, NONE);
    r.wait();
    r.key(Key::Enter, NONE);
    r.wait();
    assert_eq!((r.names(0), r.names(1)), (vec!["..", "a.txt"], vec!["..", "a.txt", "b.txt", "c.txt"]));

    // Shift+F7: a folder in the archive on the other side
    r.on("a.txt");
    r.key(Key::F7, SHIFT);
    r.fill(0, "dort");
    r.key(Key::Enter, NONE);
    r.wait();
    assert_eq!(r.names(1)[1], "dort");
    side(&mut r, 1);
    r.on("dort");
    r.key(Key::F8, NONE);
    r.click(Role::Button, "Ja", 0);
    r.wait();

    // both panels in the same archive: moving is renaming, and a folder does not go into itself
    side(&mut r, 1);
    r.key(Key::F7, NONE);
    r.fill(0, "sub");
    r.key(Key::Enter, NONE);
    r.wait();
    enter(&mut r, 0, "to.zip");
    r.on("sub");
    r.key(Key::Enter, NONE);
    side(&mut r, 1);
    r.on("sub");
    r.key(Key::F6, NONE);
    assert!(r.said().1.contains("in sich selbst"));
    r.on("c.txt");
    r.key(Key::F6, NONE);
    r.wait();
    assert_eq!((r.names(0), r.names(1)), (vec!["..", "c.txt"], vec!["..", "sub", "a.txt", "b.txt"]));
}

#[test]
fn several_archives_are_unpacked_and_tested() {
    let files = [("a.txt", "alpha"), ("b.txt", "beta"), ("out/", ""), ("bad.zip", "no archive at all")];
    let arcs: &[(&str, &[&str])] = &[("x.zip", &["a.txt"]), ("y.tar.xz", &["a.txt", "b.txt"])];
    let mut r = rig("arcmany", &files, arcs);
    r.go(1, "out");
    // each into a folder of its own, as several archives would mix their files
    r.mark(&["x.zip", "y.tar.xz"]);
    r.key(Key::F9, ALT);
    r.key(Key::Enter, NONE);
    r.wait();
    assert_eq!((r.read("out/x/a.txt"), r.read("out/y/b.txt")), ("alpha".into(), "beta".into()));

    // what is there is asked about
    std::fs::write(r.p("out/a.txt"), "mine").unwrap();
    r.mark(&["x.zip"]);
    r.key(Key::F9, ALT);
    r.key(Key::Enter, NONE);
    for _ in 0..100 {
        r.run(vec![], NONE);
    }
    assert_eq!(r.read("out/a.txt"), "mine");
    r.click(Role::Button, "Überschreiben", 0);
    r.wait();
    assert_eq!(r.read("out/a.txt"), "alpha");

    // a damaged one does not end the test of the others
    r.mark(&["bad.zip", "x.zip", "y.tar.xz"]);
    r.key(Key::F9, ALT | SHIFT);
    r.wait();
    let text = r.said().1;
    assert!(text.contains("bad.zip: ") && text.matches("Dateien in Ordnung").count() == 2, "{text}");

    // Ctrl+PageDown goes by the content, whatever the name
    std::fs::copy(r.p("x.zip"), r.p("book.odd")).unwrap();
    r.app.reload();
    r.settle();
    r.mark(&[]);
    r.on("a.txt");
    r.key(Key::PageDown, CTRL);
    assert!(r.said().1.contains("kein Archiv"));
    r.on("book.odd");
    r.key(Key::PageDown, CTRL);
    r.wait();
    assert_eq!(r.names(0), ["..", "a.txt"]);

    // Enter on a file: unpack all of it, and open the file there
    r.on("a.txt");
    r.key(Key::Enter, NONE);
    r.click(Role::Button, "Ganzes Archiv entpacken und öffnen", 0);
    r.wait();
    assert!(r.calm() && arcwin::edited().last().unwrap().ends_with("a.txt"));

    // an archive that can only be read says so
    std::fs::write(r.p("p.exe"), [&b"MZ"[..], &[1; 600], &std::fs::read(r.p("x.zip")).unwrap()].concat()).unwrap();
    r.go(0, "");
    r.on("p.exe");
    r.key(Key::PageDown, CTRL);
    r.wait();
    assert_eq!(r.names(0), ["..", "a.txt"]);
    for (key, m) in [(Key::F7, NONE), (Key::F8, NONE), (Key::F6, NONE), (Key::F4, SHIFT)] {
        r.on("a.txt");
        r.key(key, m);
        assert!(r.said().1.contains("nur gelesen"), "{key:?}");
    }
}

#[test]
fn locked_archives_and_new_formats_in_the_pack_window() {
    let mut r = rig("arclock", &[("a.txt", "alpha"), ("b.txt", "beta"), ("out/", "")], &[]);
    r.go(1, "out");
    for (label, box_label, name) in [
        ("7-ZIP", "Auch die Namen verschlüsseln", "a.7z"),
        ("ZIP", "Alte Verschlüsselung (schwach, für alte Programme)", "a.zip"),
    ] {
        side(&mut r, 0);
        r.on("a.txt");
        r.key(Key::F5, ALT);
        r.click(Role::RadioButton, label, 0);
        r.click(Role::CheckBox, "Verschlüsseln", 0);
        r.click(Role::CheckBox, box_label, 0);
        // a program that would show the password to others is named before it runs
        let told = |r: &Rig| r.labels(Role::Label).iter().any(|l| l.contains("Befehlszeile"));
        r.click(Role::RadioButton, "RAR*", 0);
        assert!(told(&r));
        r.click(Role::RadioButton, label, 0);
        assert!(!told(&r));
        r.fill(1, "geheim");
        r.fill(2, "geheim");
        push(&mut r, "OK");
        r.wait();
        assert!(r.calm() && r.has(&format!("out/{name}")), "{name}");
        side(&mut r, 1);
        r.on(name);
        r.key(Key::Enter, NONE);
        r.wait();
        r.fill(0, "falsch");
        r.key(Key::Enter, NONE);
        r.wait();
        assert!(matches!(&r.app.dlg, Dlg::Pass { bad, .. } if bad == "Das Passwort stimmt nicht."), "{name}");
        r.fill(0, "geheim");
        r.key(Key::Enter, NONE);
        r.wait();
        assert_eq!((r.names(1), peek(&r, "a.txt")), (vec!["..", "a.txt"], "alpha".into()));
        r.key(Key::Backspace, NONE);
    }
    side(&mut r, 0);
    for (label, name) in [("TAR.XZ", "a.tar.xz"), ("TAR.BZ2", "a.tar.bz2"), ("TAR.ZST", "a.tar.zst"), ("ZST", "a.zst")]
    {
        r.on("a.txt");
        r.key(Key::F5, ALT);
        r.click(Role::RadioButton, label, 0);
        push(&mut r, "OK");
        r.wait();
        assert!(r.calm() && r.has(&format!("out/{name}")), "{name}");
    }
    // one file only
    r.mark(&["a.txt", "b.txt"]);
    r.key(Key::F5, ALT);
    r.click(Role::RadioButton, "XZ", 0);
    push(&mut r, "OK");
    assert!(matches!(&r.app.dlg, Dlg::Pack(d) if d.note.contains("genau eine Datei")));
}

/// F5 from an archive to a server: unpacked into the temp folder first, then sent.
#[test]
fn from_an_archive_to_a_server() {
    let (port, fs) = ftp::fake_server(&[("/pub/old.txt", b"old")]);
    let mut r = rig("arcftp", &[("a.txt", "AAA"), ("d/b.txt", "BBB")], &[("x.zip", &["a.txt", "d"])]);
    r.app.set.set("ftp.neu_in", "0");
    r.key(Key::N, CTRL);
    r.fill(0, &format!("ftp://127.0.0.1:{port}"));
    r.click(Role::Button, "OK", 0);
    r.wait();
    r.on("pub");
    r.key(Key::Enter, NONE);
    r.wait();
    assert!(r.app.panels[0].remote.is_some());
    enter(&mut r, 1, "x.zip");
    r.mark(&["a.txt", "d"]);
    r.key(Key::F5, NONE);
    r.key(Key::Enter, NONE);
    r.wait();
    assert!(r.calm());
    let up = |p: &str| fs.lock().unwrap().get(p).cloned().flatten();
    assert_eq!((up("/pub/a.txt"), up("/pub/d/b.txt")), (Some(b"AAA".to_vec()), Some(b"BBB".to_vec())));
}

/// Ctrl+B in an archive: all its files in one list, to look at, take out, rename and delete.
#[test]
fn a_branch_view_in_an_archive() {
    let files = [("top.txt", "top"), ("d/a.txt", "one"), ("d/deep/a.txt", "two"), ("d/deep/b.txt", "b"), ("out/", "")];
    let all: &[&str] = &["top.txt", "d"];
    let mut r = rig("arcbranch", &files, &[("x.zip", all), ("x.7z", all)]);
    for arc in ["x.zip", "x.7z"] {
        r.go(1, "out");
        enter(&mut r, 0, arc);
        let names = |r: &Rig, n: usize| {
            let mut v: Vec<String> = r.names(n).iter().map(|s| s.to_string()).collect();
            v.sort();
            v
        };
        r.key(Key::B, CTRL);
        assert!(r.app.panels[0].branch && r.calm(), "{arc}");
        assert_eq!(names(&r, 0), ["..", "d/a.txt", "d/deep/a.txt", "d/deep/b.txt", "top.txt"]);
        r.on("d/deep/a.txt");
        r.key(Key::F3, NONE);
        r.wait();
        assert!(matches!(&r.app.dlg, Dlg::View(v) if v.lines() == ["two"]), "{arc}");
        r.key(Key::Escape, NONE);
        // side by side, or with their folders
        r.mark(&["d/deep/b.txt", "top.txt"]);
        r.key(Key::F5, NONE);
        r.key(Key::Enter, NONE);
        r.wait();
        assert_eq!((r.read("out/b.txt"), r.read("out/top.txt")), ("b".into(), "top".into()));
        r.mark(&["d/deep/a.txt"]);
        r.key(Key::F5, NONE);
        r.click(Role::CheckBox, "Ordner ab dem aktuellen Ordner am Ziel anlegen", 0);
        r.key(Key::Enter, NONE);
        r.wait();
        assert_eq!(r.read("out/d/deep/a.txt"), "two");
        assert!(!r.has("out/a.txt"));
        // two files with one name moved out side by side: one is left out, so both stay in the archive
        r.mark(&["d/a.txt", "d/deep/a.txt"]);
        r.key(Key::F6, NONE);
        r.key(Key::Enter, NONE);
        r.asks();
        r.click(Role::Button, "Überspringen", 0);
        r.wait();
        assert!(r.said().1.contains("Im Archiv bleibt alles"), "{arc}");
        // the one that comes first in the archive, and that is as the file system listed them
        assert!(["one", "two"].contains(&r.read("out/a.txt").as_str()), "{arc}");
        assert_eq!(names(&r, 0).len(), 5);
        // within the archive they cannot become one either
        enter(&mut r, 1, arc);
        side(&mut r, 0);
        r.mark(&["d/a.txt", "d/deep/a.txt"]);
        r.key(Key::F6, NONE);
        r.wait();
        assert!(r.said().1.contains("zwei Dateien hätten diesen Namen"), "{arc}");
        r.mark(&[]);
        // a new name stays in the folder
        r.on("d/deep/b.txt");
        r.key(Key::F6, SHIFT);
        assert_eq!(r.app.rename.take().unwrap().0, "b.txt");
        r.app.do_rename("c.txt");
        r.wait();
        assert_eq!(r.app.panels[0].cur().unwrap().name, "d/deep/c.txt", "{arc}");
        r.mark(&["d/a.txt", "d/deep/c.txt"]);
        r.key(Key::F8, NONE);
        asked(&mut r);
        push(&mut r, "Ja");
        r.wait();
        assert!(r.app.panels[0].branch, "the view stays");
        assert_eq!(names(&r, 0), ["..", "d/deep/a.txt", "top.txt"], "{arc}");
        assert_eq!(peek(&r, "d/deep/a.txt"), "two");
        r.key(Key::B, CTRL);
        assert_eq!(names(&r, 0), ["..", "d", "top.txt"]);
        for f in ["a.txt", "b.txt", "top.txt", "d/deep/a.txt"] {
            std::fs::remove_file(r.p("out").join(f)).unwrap();
        }
    }
}

/// Frames until the work behind the panels is done, or has something to say.
fn behind(r: &mut Rig) {
    let t = Instant::now();
    while matches!(r.app.dlg, Dlg::None) && !(r.app.bg.is_empty() && r.app.x.checks_bg.is_empty() && r.calm()) {
        assert!(t.elapsed() < Duration::from_secs(20), "the work behind did not finish");
        std::thread::sleep(Duration::from_millis(5));
        r.run(vec![], NONE);
    }
    r.settle();
}

/// The pack window for the marked names: into the folder `to`, one archive for each; then `button`.
fn pack_each(r: &mut Rig, key: egui::Modifiers, button: &str) {
    r.key(Key::F5, key);
    r.click(Role::CheckBox, "Für jede markierte Datei ein eigenes Archiv", 0);
    push(r, button);
}

#[test]
fn packing_in_several_runs_behind_the_panels() {
    let mut r = rig("arcbehind", &[("a.txt", "alpha"), ("b.txt", "beta"), ("c.txt", "c"), ("out/", "")], &[]);
    r.app.opts.trash = false;
    r.go(1, "out");
    side(&mut r, 0);
    // moved into archives of their own: they wait in the queue, and the panels are free meanwhile
    r.app.bg_pause = true;
    r.mark(&["a.txt", "b.txt"]);
    pack_each(&mut r, ALT | SHIFT, "F2 Einreihen");
    assert!(r.calm() && r.app.bg.len() == 1 && r.app.bg_open);
    r.run(vec![], NONE);
    assert!(r.app.bg.len() == 1 && !r.has("out/a.zip"));
    r.mark(&["c.txt"]);
    r.app.bg_pause = false;
    behind(&mut r);
    let left = ["a.txt", "b.txt", "out/a.zip", "out/b.zip"].map(|n| r.has(n));
    assert_eq!(left, [false, false, true, true]);
    assert_eq!(r.app.panels[0].targets(), ["c.txt"], "the marks stay");
    assert!(r.app.x.behind.is_none() && !r.app.x.free);

    // a run that waits for its archive goes behind with the button, and is cancelled there: nothing is lost
    std::fs::write(r.p("a.txt"), "alpha").unwrap();
    r.app.reload();
    let stop = Default::default();
    let busy = arcedit::hold(&r.p("out/a.zip"), &stop).unwrap();
    std::fs::remove_file(r.p("out/a.zip")).unwrap();
    std::fs::remove_file(r.p("out/b.zip")).unwrap();
    r.mark(&["a.txt", "c.txt"]);
    pack_each(&mut r, ALT | SHIFT, "OK");
    r.click(Role::Button, "Hintergrund", 0);
    assert!(r.calm() && r.app.x.checks_bg.len() == 1 && overask::working(&r.app));
    r.click(Role::Button, "Abbrechen", 0);
    behind(&mut r);
    drop(busy);
    assert!(r.has("a.txt") && r.has("c.txt") && !r.has("out/a.zip") && !r.has("out/c.zip"));

    // a file that changes while it is packed is not deleted, and the runs after it do not begin
    let busy = arcedit::hold(&r.p("out/a.zip"), &stop).unwrap();
    pack_each(&mut r, ALT | SHIFT, "OK");
    r.click(Role::Button, "Hintergrund", 0);
    // it says the name of the archive once it has looked at the files
    let t = Instant::now();
    while r.app.x.checks_bg[0].note.lock().unwrap().is_empty() {
        assert!(t.elapsed() < Duration::from_secs(20), "the run does not begin");
        std::thread::sleep(Duration::from_millis(5));
    }
    std::fs::write(r.p("a.txt"), "newer text").unwrap();
    drop(busy);
    behind(&mut r);
    assert!(r.said().1.contains("nicht gelöscht"));
    assert!(r.read("a.txt") == "newer text" && r.has("c.txt") && !r.has("out/c.zip"));
    assert!(r.app.x.packq.is_empty());

    // paused in the queue, the run that has begun ends, and the next one waits
    std::fs::remove_file(r.p("out/a.zip")).unwrap();
    let busy = arcedit::hold(&r.p("out/a.zip"), &stop).unwrap();
    pack_each(&mut r, ALT, "F2 Einreihen");
    while r.app.x.checks_bg.is_empty() {
        r.run(vec![], NONE);
    }
    r.settle();
    r.click(Role::Button, "Pause", 0);
    drop(busy);
    let t = Instant::now();
    while !r.has("out/a.zip") || t.elapsed() < Duration::from_millis(300) {
        assert!(t.elapsed() < Duration::from_secs(20));
        r.run(vec![], NONE);
    }
    assert!(r.app.x.checks_bg.len() == 1 && !r.has("out/c.zip"));
    r.click(Role::Button, "Fortsetzen", 0);
    behind(&mut r);
    assert!(r.calm() && r.has("out/c.zip"));

    // a question of the work behind comes to the front, and its answer sends it back
    std::fs::remove_file(r.p("out/c.zip")).unwrap();
    pack_each(&mut r, ALT, "F2 Einreihen");
    behind(&mut r);
    assert!(matches!(&r.app.dlg, Dlg::Choice { title, .. } if title.contains("a.txt")));
    assert_eq!(r.app.x.behind, Some(false));
    r.click(Role::Button, "Ersetzen", 0);
    behind(&mut r);
    assert!(r.calm() && r.has("out/c.zip") && r.has("a.txt"));
    side(&mut r, 1);
    r.on("a.zip");
    r.key(Key::Enter, NONE);
    r.wait();
    assert_eq!(peek(&r, "a.txt"), "newer text");
}

#[test]
fn several_archives_unpacked_and_tested_behind_the_panels() {
    let files = [("a.txt", "alpha"), ("b.txt", "beta"), ("out/a.txt", "old"), ("in/", "")];
    let mut r = rig("arcqueue", &files, &[("in/1.7z", &["a.txt"]), ("in/2.7z", &["b.txt"]), ("in/3.zip", &["b.txt"])]);
    r.go(1, "out");
    side(&mut r, 0);
    r.go(0, "in");
    r.mark(&["1.7z", "2.7z", "3.zip"]);
    let open = |r: &mut Rig| {
        r.menu("Dateien", "Entpacken...");
        r.click(Role::CheckBox, "Je Archiv einen Ordner mit dessen Namen anlegen", 0);
    };
    r.app.bg_pause = true;
    open(&mut r);
    r.key(Key::F2, NONE);
    assert!(r.calm() && r.app.bg.len() == 1);
    r.app.bg_pause = false;
    // the file that is there is asked about in the window of the transfers; its answer lets the others follow
    r.queue_asks();
    r.click(Role::Button, "Überspringen", 0);
    r.queue_asks();
    assert_eq!((r.read("out/a.txt"), r.read("out/b.txt")), ("old".into(), "beta".into()));
    // given up here: what waits behind it goes as well
    r.click(Role::Button, "Abbrechen", 0);
    assert!(r.app.bg.is_empty() && r.app.x.checks_bg.is_empty() && r.calm());

    // all of them tested
    r.app.test_arcs(["3.zip", "2.7z", "1.7z"].map(|n| r.p("in").join(n)).to_vec(), String::new());
    r.app.go_behind(true, 0);
    behind(&mut r);
    let (title, text) = r.said();
    assert_eq!((title.as_str(), text.lines().count()), ("Archiv testen", 3), "{text}");
    assert!(r.app.x.behind.is_none());
}

/// A move out of an archive: it is left alone when it was changed since its files were read.
#[test]
fn an_archive_changed_meanwhile_keeps_what_was_moved_out() {
    let mut r =
        rig("arcleave", &[("a.txt", "alpha"), ("b.txt", "beta"), ("out/", "")], &[("x.zip", &["a.txt", "b.txt"])]);
    r.go(1, "out");
    enter(&mut r, 0, "x.zip");
    let gone = |r: &Rig, was| (r.p("x.zip"), String::new(), vec!["a.txt".to_string()], was);
    let old = watch::stamp(&r.p("b.txt"));
    r.app.arc_leave(gone(&r, old));
    r.settle();
    assert!(r.said().1.contains("inzwischen geändert"));
    assert_eq!(r.names(0), ["..", "a.txt", "b.txt"]);
    // the question of a run was closed: what waited for it does not come up with the next work
    r.app.x.arc_gone = Some(gone(&r, watch::stamp(&r.p("x.zip"))));
    r.run(vec![], NONE);
    assert!(r.app.x.arc_gone.is_none());
    // unchanged, the move goes through in the queue as well
    r.mark(&["a.txt"]);
    r.key(Key::F6, NONE);
    r.key(Key::F2, NONE);
    assert!(r.app.job.is_none() && r.app.bg_open);
    behind(&mut r);
    assert_eq!((r.names(0), r.read("out/a.txt")), (vec!["..", "b.txt"], "alpha".into()));
}

/// The end of the program: a copy that holds the only state of what was changed stays, the others go.
#[test]
fn changes_that_never_got_back_into_an_archive_stay() {
    let files = [("a.txt", "alpha"), ("d/b.txt", "beta"), ("in/c.txt", "gamma")];
    let mut r = rig("arcrescue", &files, &[("in/in.zip", &["a.txt"]), ("x.zip", &["a.txt", "d", "in"])]);
    enter(&mut r, 0, "x.zip");
    let mut whole = |answer: &str| {
        r.on("a.txt");
        r.key(Key::Enter, NONE);
        r.click(Role::Button, "Ganzes Archiv entpacken und öffnen", 0);
        r.wait();
        let local = arcwin::edited().last().unwrap().clone();
        std::fs::write(&local, format!("changed: {answer}")).unwrap();
        asked(&mut r);
        r.click(Role::Button, answer, 0);
        r.wait();
        local
    };
    let (sent, kept) = (whole("Ja"), whole("Nein"));

    // an inner archive that is changed, while the outer one was changed another way
    r.on("in");
    r.key(Key::Enter, NONE);
    r.on("in.zip");
    r.key(Key::Enter, NONE);
    r.wait();
    let inner = r.app.panels[0].zip.clone().unwrap().0;
    let c = arcedit::Change { remove: vec!["in/in.zip".into()], ..Default::default() };
    let none = (Default::default(), Default::default(), Default::default());
    let conf = r.app.pack_conf();
    arcedit::change((&r.p("x.zip"), pack::Kind::Zip), &conf, &c, &none.0, &none.1, &none.2).unwrap();
    r.key(Key::F7, NONE);
    r.fill(0, "neu");
    r.key(Key::Enter, NONE);
    r.wait();
    assert!(r.said().1.contains("in.zip"));

    ftptemp::arc_clear(&r.p("tmp"));
    assert_eq!(std::fs::read_to_string(kept).unwrap(), "changed: Nein");
    assert!(inner.exists() && !sent.exists());
}

/// A folder that nobody can list: what lies in it is not in the archive, so there is none, and nothing is deleted.
#[test]
fn a_folder_that_cannot_be_read_is_not_packed_and_deleted() {
    let mut r = rig("arcclosed", &[("src/a.txt", "alpha"), ("src/closed/b.txt", "beta"), ("out/", "")], &[]);
    r.app.opts.trash = false;
    let closed = r.p("src/closed");
    #[cfg(windows)]
    let shut = {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_FLAG_BACKUP_SEMANTICS opens a folder, and no share mode keeps the others out
        std::fs::File::options().read(true).share_mode(0).custom_flags(0x0200_0000).open(&closed).unwrap()
    };
    #[cfg(unix)]
    let rights = |m| std::fs::set_permissions(&closed, std::os::unix::fs::PermissionsExt::from_mode(m)).unwrap();
    #[cfg(unix)]
    rights(0);
    if std::fs::read_dir(&closed).is_ok() {
        return; // the administrator reads everything
    }
    r.go(1, "out");
    side(&mut r, 0);
    r.on("src");
    r.key(Key::F5, ALT | SHIFT);
    push(&mut r, "OK");
    r.wait();
    #[cfg(windows)]
    drop(shut);
    #[cfg(unix)]
    rights(0o700);
    assert!(r.said().1.contains("closed"));
    assert!(r.has("src/a.txt") && r.has("src/closed/b.txt") && !r.has("out/src.zip"));
}
