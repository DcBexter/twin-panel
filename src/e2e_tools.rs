//! Plays the tool windows through: multi-rename, synchronise, compare by content and find.
use super::*;
use crate::e2e::*;
use egui::accesskit::{Action, ActionData};
use egui::Role;

#[test]
fn renames_go_into_subfolders_and_come_back_later() {
    let mut r = Rig::plain("tools-ren", &[("a.txt", "1"), ("b.txt", "2"), ("c.txt", "3")]);
    let open = |r: &mut Rig| {
        let all: Vec<String> = r.names(0).iter().filter(|n| n.ends_with(".txt")).map(|n| n.to_string()).collect();
        r.mark(&all.iter().map(String::as_str).collect::<Vec<_>>());
        r.key(Key::M, CTRL);
    };
    open(&mut r);
    r.fill(0, "neu/[N][C:0]");
    // Del takes a file out of the list
    r.click(Role::ListBoxOption, "c.txt -> neu/c3.txt", 0);
    r.key(Key::Delete, NONE);
    assert!(!r.sees(Role::ListBoxOption, "c.txt -> neu/c3.txt"));
    r.click(Role::Button, "Start!", 0);
    r.wait();
    assert!(r.has("neu/a1.txt") && r.has("neu/b2.txt") && r.has("c.txt") && !r.has("a.txt"));
    // the list follows the files: the next run starts from where they are now
    r.fill(0, "x[N]");
    r.click(Role::Button, "Start!", 0);
    r.wait();
    assert!(r.has("neu/xa1.txt"));
    r.click(Role::Button, "Schließen", 0);
    // a new window takes back both runs, one after the other
    open(&mut r);
    r.click(Role::Button, "Rückgängig", 0);
    r.wait();
    assert!(r.has("neu/a1.txt"));
    r.click(Role::Button, "Rückgängig", 0);
    r.wait();
    assert!(r.has("a.txt") && r.has("b.txt"));
    assert!(r.greyed("Rückgängig"));
}

#[test]
fn a_list_of_names_replaces_the_masks() {
    let mut r =
        Rig::plain("tools-names", &[("a.txt", "1"), ("b.txt", "2"), ("n/list.lst", "eins.txt\r\nzwei.txt\r\n")]);
    r.mark(&["a.txt", "b.txt"]);
    r.key(Key::M, CTRL);
    r.click(Role::Button, "Namenliste", 0);
    let path = r.p("n/list.lst").display().to_string();
    let field = r.all(Role::TextInput, "").into_iter().find(|(id, _)| {
        r.nodes.iter().any(|(i, n)| i == id && n.placeholder().is_some_and(|p| p.contains("Textdatei")))
    });
    let (id, _) = field.expect("the field for the file");
    r.act(id, Action::SetValue, Some(ActionData::Value(path.into())));
    r.click(Role::Button, "Laden", 0);
    r.click(Role::Button, "OK", 0);
    r.click(Role::Button, "Start!", 0);
    r.wait();
    assert_eq!((r.read("eins.txt"), r.read("zwei.txt")), ("1".into(), "2".into()));
}

/// The list of the sync window without the equal rows.
fn todo(r: &mut Rig) -> Vec<(String, u8)> {
    syncdlg::list_of(&mut r.app.dlg).expect("the list is there").into_iter().filter(|x| x.1 != 0).collect()
}

fn waits(r: &mut Rig) {
    // the run, then the comparison after it
    for _ in 0..3 {
        r.wait();
        r.settle();
    }
}

#[test]
fn sync_with_an_archive() {
    let mut r = Rig::plain(
        "tools-synczip",
        &[
            ("src/both.txt", "old"),
            ("src/sub/deep.txt", "deep"),
            ("src/gone.txt", "gone"),
            ("dir/new.txt", "new"),
            ("dir/both.txt", "newer"),
        ],
    );
    fsops::zip_up(&["both.txt", "sub", "gone.txt"].map(|n| r.p("src").join(n)), &r.p("a.zip"), 6);
    // the file in the folder is newer than the one in the archive
    let later = std::time::SystemTime::now() + Duration::from_secs(100);
    fsops::set_mtime(&r.p("dir/both.txt"), later).unwrap();
    r.go(0, "dir");
    r.on("both.txt");
    r.key(Key::Tab, NONE);
    r.key(Key::F2, NONE);
    r.on("a.zip");
    r.key(Key::Enter, NONE);
    r.wait();
    r.key(Key::Tab, NONE);
    r.menu("Befehle", "Ordner abgleichen...");
    r.click(Role::CheckBox, "Unterverzeichnisse", 0);
    r.click(Role::Button, "Vergleichen", 0);
    r.wait();
    let row = |n: &str, act: u8| (n.to_string(), act);
    assert_eq!(todo(&mut r), [row("both.txt", 1), row("gone.txt", 2), row("new.txt", 1), row("sub/deep.txt", 2)]);
    r.click(Role::Button, "Synchronisieren...", 0);
    r.click(Role::Button, "OK", 0);
    // one question names the file that is replaced in the archive
    assert!(matches!(&r.app.dlg, Dlg::Confirm { text, .. } if text.contains("both.txt") && !text.contains("new.txt")));
    r.key(Key::Enter, NONE);
    waits(&mut r);
    assert_eq!((r.read("dir/gone.txt"), r.read("dir/sub/deep.txt")), ("gone".into(), "deep".into()));
    assert_eq!(todo(&mut r), [], "both sides are equal now");
    let mut zip = zip::ZipArchive::new(std::fs::File::open(r.p("a.zip")).unwrap()).unwrap();
    let mut text = |n: &str| std::io::read_to_string(zip.by_name(n).unwrap()).unwrap();
    assert_eq!((text("both.txt"), text("new.txt")), ("newer".into(), "new".into()));
    drop(zip);
    // the same behind the panels: only the question comes first
    std::fs::write(r.p("dir/both.txt"), "third").unwrap();
    fsops::set_mtime(&r.p("dir/both.txt"), later + Duration::from_secs(100)).unwrap();
    r.click(Role::Button, "Vergleichen", 0);
    r.wait();
    assert_eq!(todo(&mut r), [row("both.txt", 1)]);
    r.click(Role::Button, "Synchronisieren...", 0);
    r.click(Role::Button, "Hintergrund", 0);
    // the list of the folder tells when the archive is replaced; an archive that is open could not be
    let stamp = |r: &Rig| {
        let mut list = std::fs::read_dir(&r.base).unwrap().flatten();
        list.find(|e| e.file_name() == "a.zip").and_then(|e| e.metadata().ok()?.modified().ok())
    };
    let before = stamp(&r);
    r.key(Key::Enter, NONE);
    assert!(r.app.busy.is_none() && r.app.x.checks_bg.len() == 1 && r.app.bg_open);
    let t = Instant::now();
    while stamp(&r).is_none_or(|now| Some(now) == before) {
        assert!(t.elapsed() < Duration::from_secs(20), "the run behind never came");
        std::thread::sleep(Duration::from_millis(10));
        r.run(vec![], NONE);
    }
    let mut zip = zip::ZipArchive::new(std::fs::File::open(r.p("a.zip")).unwrap()).unwrap();
    assert_eq!(std::io::read_to_string(zip.by_name("both.txt").unwrap()).unwrap(), "third");
    drop(zip);
    r.click(Role::Button, "Vergleichen", 0);
    r.wait();
    assert_eq!(todo(&mut r), []);
    // F6 gives a file another name in the folder and in the archive
    let first = syncdlg::list_of(&mut r.app.dlg).expect("the list is there")[0].0.clone();
    r.key(Key::ArrowDown, NONE);
    r.key(Key::F6, NONE);
    let old = r.nodes.iter().find(|(_, n)| n.value() == Some(&first) && n.role() == Role::TextInput);
    let id = old.expect("the field with the old name").0;
    r.act(id, Action::SetValue, Some(ActionData::Value("other.txt".into())));
    r.key(Key::Enter, NONE);
    r.wait();
    assert!(r.has("dir/other.txt") && !r.has(&format!("dir/{first}")));
    let names = fsops::zip_names(&r.p("a.zip")).unwrap();
    assert!(names.iter().any(|n| n.0 == "other.txt") && !names.iter().any(|n| n.0 == first), "{names:?}");
}

#[test]
fn sync_with_a_server() {
    let (port, fs) = ftp::fake_server(&[("/pub/here.txt", b"from the server"), ("/pub/old/x.txt", b"x")]);
    let on_server = |path: &str| fs.lock().unwrap().get(path).cloned().flatten();
    let mut r = Rig::plain("tools-syncftp", &[("dir/up.txt", "up"), ("dir/n/deep.txt", "deep")]);
    r.go(1, "dir");
    r.key(Key::N, CTRL);
    r.fill(0, &format!("ftp://127.0.0.1:{port}"));
    r.click(Role::Button, "OK", 0);
    r.wait();
    r.on("pub");
    r.key(Key::Enter, NONE);
    r.wait();
    r.menu("Befehle", "Ordner abgleichen...");
    r.click(Role::CheckBox, "Unterverzeichnisse", 0);
    r.click(Role::Button, "Vergleichen", 0);
    r.wait();
    let row = |n: &str, act: u8| (n.to_string(), act);
    assert_eq!(todo(&mut r), [row("here.txt", 1), row("up.txt", 2), row("n/deep.txt", 2), row("old/x.txt", 1)]);
    r.click(Role::Button, "Synchronisieren...", 0);
    r.click(Role::Button, "OK", 0);
    waits(&mut r);
    assert_eq!((r.read("dir/here.txt"), r.read("dir/old/x.txt")), ("from the server".into(), "x".into()));
    assert_eq!((on_server("/pub/up.txt"), on_server("/pub/n/deep.txt")), (Some(b"up".into()), Some(b"deep".into())));
    assert!(r.app.link().is_some(), "the connection is still there");
    assert!(r.names(0).contains(&"up.txt"), "the panel shows what came");
    // this server keeps no times: by content both sides are equal
    r.click(Role::CheckBox, "nach Inhalt", 0);
    r.click(Role::Button, "Vergleichen", 0);
    r.wait();
    assert_eq!(todo(&mut r), []);

    // in the background over a connection of its own; what is replaced is asked about first
    std::fs::write(r.p("dir/up.txt"), "up again").unwrap();
    std::fs::write(r.p("dir/late.txt"), "late").unwrap();
    r.click(Role::Button, "Vergleichen", 0);
    r.wait();
    assert_eq!(todo(&mut r), [row("late.txt", 2), row("up.txt", 2)]);
    let logins = || String::from_utf8(on_server("/.seen").unwrap()).unwrap().matches("PASS").count();
    let before = logins();
    r.click(Role::Button, "Synchronisieren...", 0);
    r.click(Role::Button, "Hintergrund", 0);
    assert!(matches!(&r.app.dlg, Dlg::Confirm { text, .. } if text.contains("up.txt") && !text.contains("late.txt")));
    assert_eq!(on_server("/pub/late.txt"), None);
    r.key(Key::Enter, NONE);
    assert!(r.sees(Role::Label, "Der Abgleich läuft im Hintergrund.") && r.app.busy.is_none());
    r.key(Key::Escape, NONE);
    let t = Instant::now();
    while !r.app.x.ftp_bg.is_empty() {
        assert!(t.elapsed() < Duration::from_secs(20), "the work behind never ended");
        std::thread::sleep(Duration::from_millis(10));
        r.run(vec![], NONE);
    }
    r.wait();
    assert!(r.calm());
    assert_eq!(
        (on_server("/pub/up.txt"), on_server("/pub/late.txt")),
        (Some(b"up again".into()), Some(b"late".into()))
    );
    assert_eq!(logins(), before + 1);
    assert!(r.names(0).contains(&"late.txt") && r.app.link().is_some_and(|l| !l.is_closed()));
}

#[test]
fn sync_rows_by_key_and_in_the_background() {
    let mut r = Rig::plain("tools-synckeys", &[("l/a.txt", "left"), ("r/a.txt", "right"), ("l/b.txt", "b")]);
    r.app.opts.trash = false;
    r.go(0, "l");
    r.go(1, "r");
    r.menu("Befehle", "Ordner abgleichen...");
    r.click(Role::Button, "Vergleichen", 0);
    r.wait();
    let acts = |r: &mut Rig| syncdlg::list_of(&mut r.app.dlg).expect("the list is there");
    let name = |r: &mut Rig, s: &str| {
        let old = r.nodes.iter().find(|(_, n)| n.value() == Some("a.txt") && n.role() == Role::TextInput);
        let id = old.expect("the field with the old name").0;
        r.act(id, Action::SetValue, Some(ActionData::Value(s.into())));
    };
    // F6 gives both files of the row another name; a taken one is refused
    r.key(Key::ArrowDown, NONE);
    r.key(Key::F6, NONE);
    name(&mut r, "b.txt");
    r.key(Key::Enter, NONE);
    r.wait();
    assert!(r.has("l/a.txt") && r.has("r/a.txt") && r.read("l/b.txt") == "b");
    r.click(Role::Button, "Vergleichen", 0);
    r.wait();
    r.key(Key::ArrowDown, NONE);
    r.key(Key::F6, NONE);
    name(&mut r, "c.txt");
    r.key(Key::Enter, NONE);
    r.wait();
    assert!(r.has("l/c.txt") && r.has("r/c.txt") && !r.has("l/a.txt"));
    assert_eq!(acts(&mut r)[0].0, "c.txt");
    // both files of the row in the viewer, then in the comparison; the window waits behind
    r.key(Key::F3, SHIFT);
    assert!(matches!(r.app.dlg, Dlg::View(_)));
    r.key(Key::Escape, NONE);
    r.key(Key::F4, NONE);
    cmpdlg::settle(&mut r);
    assert_eq!(form::state::<cmpdlg::Cmp>(&mut r.app.dlg).map(|c| c.status.clone()), Some("1 Abweichung(en)".into()));
    r.key(Key::Escape, NONE);
    // the arrows with Ctrl give the direction, Space leaves a row out, Del deletes
    r.key(Key::ArrowLeft, CTRL);
    assert_eq!(acts(&mut r)[0].1, 2);
    r.key(Key::Space, NONE);
    assert_eq!(acts(&mut r)[0].1, 3);
    r.key(Key::Delete, NONE);
    r.click(Role::Button, "Synchronisieren...", 0);
    r.click(Role::Button, "Hintergrund", 0);
    let t = Instant::now();
    while r.has("r/c.txt") || !r.has("r/b.txt") {
        assert!(t.elapsed() < Duration::from_secs(20), "the job behind never came");
        std::thread::sleep(Duration::from_millis(10));
        r.run(vec![], NONE);
    }
    assert!(r.has("l/c.txt"));
}

fn cmp(r: &mut Rig) -> &mut cmpdlg::Cmp {
    form::state(&mut r.app.dlg).expect("the comparison window is open")
}

#[test]
fn compare_with_a_file_in_an_archive_and_save() {
    let mut r =
        Rig::plain("tools-cmpzip", &[("src/in/a.txt", "one\r\n2\r\nthree\r\n"), ("dir/a.txt", "one\ntwo\nthree\n")]);
    fsops::zip_up(&[r.p("src/in")], &r.p("z.zip"), 6);
    // the left panel stands in the archive, the right one in the folder
    r.key(Key::F2, NONE);
    for name in ["z.zip", "in"] {
        r.on(name);
        r.key(Key::Enter, NONE);
        r.wait();
    }
    r.on("a.txt");
    r.go(1, "dir");
    r.menu("Dateien", "Vergleich nach Inhalt...");
    cmpdlg::settle(&mut r);
    // the line ends differ too, but do not count
    assert_eq!(cmp(&mut r).status, "1 Abweichung(en)");
    r.click(Role::Button, "Editiermodus", 0);
    // nothing goes into the archive; the other way the line gets the line end of its new file
    r.click(Role::Button, "Block nach links", 0);
    assert_eq!(cmp(&mut r).status, "Diese Datei kann hier nicht geändert werden.");
    r.click(Role::Button, "Block nach rechts", 0);
    r.click(Role::Button, "💾", 0);
    assert_eq!(r.read("dir/a.txt"), "one\n2\nthree\n");
    assert_eq!(cmp(&mut r).status, "Gespeichert.");
    // a file that somebody else has changed since is not replaced without a question
    r.click(Role::Button, "Rückgängig", 0);
    std::fs::write(r.p("dir/a.txt"), "other\n").unwrap();
    r.click(Role::Button, "💾", 0);
    assert_eq!(r.read("dir/a.txt"), "other\n");
    r.click(Role::Button, "Ersetzen", 0);
    assert_eq!(r.read("dir/a.txt"), "one\ntwo\nthree\n");
    r.click(Role::Button, "Schließen", 0);
    assert!(r.calm());
}

#[test]
fn compare_files_too_large_for_the_text_view() {
    use std::io::{Seek, SeekFrom, Write};
    let mut r = Rig::plain("tools-cmpbig", &[("a.bin", ""), ("b.bin", "")]);
    let len = 3u64 << 20;
    for (name, word) in [("a.bin", "same"), ("b.bin", "Late")] {
        let mut f = std::fs::File::create(r.p(name)).unwrap();
        f.set_len(len).unwrap();
        f.seek(SeekFrom::Start(len - 20)).unwrap();
        f.write_all(word.as_bytes()).unwrap();
    }
    r.mark(&["a.bin", "b.bin"]);
    r.menu("Dateien", "Vergleich nach Inhalt...");
    cmpdlg::settle(&mut r);
    // the whole files are compared, and the window stands at the end of them, where they differ
    assert_eq!(cmp(&mut r).status, "1 Abweichung(en)");
    let row = (len / 16) as usize - 2;
    assert_eq!(cmp(&mut r).place(), row);
    // the text goes as far as it is read
    r.click(Role::CheckBox, "Binär", 0);
    cmpdlg::settle(&mut r);
    assert!(cmp(&mut r).status.contains("in den ersten 1 MB"), "{}", cmp(&mut r).status);
    r.click(Role::CheckBox, "Binär", 0);
    cmpdlg::settle(&mut r);
    // the search runs over the file, not over what is shown
    r.key(Key::Home, NONE);
    assert_eq!(cmp(&mut r).place(), 0);
    r.click(Role::Button, "🔎", 0);
    r.fill(2, "late");
    r.click(Role::Button, "Weitersuchen", 0);
    cmpdlg::settle(&mut r);
    assert_eq!(cmp(&mut r).place(), row);
}

/// Runs the search of the open window for `pat`; what it finds, relative to the test folder.
fn finds(r: &mut Rig, pat: &str) -> Vec<String> {
    r.fill(0, pat);
    r.click(Role::Button, "Suche starten", 0);
    found(r)
}

fn found(r: &mut Rig) -> Vec<String> {
    let t = Instant::now();
    loop {
        r.settle();
        let base = r.base.clone();
        let f = form::state::<find::Find>(&mut r.app.dlg).expect("the search window is open");
        if f.complete {
            let rel = |h: &find::Hit| h.path.strip_prefix(&base).unwrap().display().to_string().replace('\\', "/");
            let mut v: Vec<String> = f.list.iter().map(rel).collect();
            v.sort();
            return v;
        }
        assert!(t.elapsed() < Duration::from_secs(20), "the search did not finish");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn finds_in_an_archive_are_fed_and_copied() {
    let files = [("src/in/n.txt", "needle"), ("src/in/deep/n.txt", "other"), ("src/top.txt", "top"), ("to/", "")];
    let mut r = Rig::plain("tools-findzip", &files);
    fsops::zip_up(&[r.p("src/in"), r.p("src/top.txt")], &r.p("z.zip"), 6);
    r.go(1, "to");
    r.key(Key::F2, NONE);
    for name in ["z.zip", "in"] {
        r.on(name);
        r.key(Key::Enter, NONE);
        r.wait();
    }
    // from inside an archive the search goes over the folder shown there
    r.key(Key::F7, ALT);
    assert_eq!(finds(&mut r, "*.txt"), ["z.zip/in/deep/n.txt", "z.zip/in/n.txt"]);
    // all of them are copied: two of the same name get along
    r.key(Key::A, CTRL);
    r.key(Key::F5, NONE);
    r.key(Key::Enter, NONE);
    waits(&mut r);
    let mut texts = [r.read("to/n.txt"), r.read("to/n (2).txt")];
    texts.sort();
    assert_eq!(texts, ["needle", "other"]);
    // and fed to the panel as files of their own
    r.click(Role::Button, "anwenden", 0);
    waits(&mut r);
    assert!(r.calm());
    let names: Vec<String> = r.names(0).iter().map(|n| n.replace('\\', "/")).collect();
    assert!(names.contains(&"n.txt".into()) && names.contains(&"deep/n.txt".into()), "{names:?}");
    assert!(r.app.panels[0].zip.is_none());
    // no other start of the program touches the copies, and they go with this one
    let copies = r.app.panels[0].dir.clone();
    assert!(copies.ancestors().any(|d| d.join("state").is_file()), "{copies:?}");
    drop(r);
    assert!(!copies.exists());
}

#[test]
fn deleted_finds_leave_the_list() {
    let mut r = Rig::plain("tools-finddel", &[("a/x1.txt", "1"), ("b/x2.txt", "2"), ("b/x3.txt", "3")]);
    r.app.opts.trash = false;
    r.key(Key::F7, ALT);
    assert_eq!(finds(&mut r, "x?.txt"), ["a/x1.txt", "b/x2.txt", "b/x3.txt"]);
    // the first two lines: the arrow picks one, with Shift the next one too
    let f = form::state::<find::Find>(&mut r.app.dlg).unwrap();
    let paths: Vec<PathBuf> = f.list.iter().map(|h| h.path.clone()).collect();
    r.key(Key::ArrowDown, NONE);
    r.key(Key::ArrowDown, SHIFT);
    r.key(Key::Delete, NONE);
    r.key(Key::Enter, NONE);
    waits(&mut r);
    assert_eq!(found(&mut r).len(), 1);
    assert_eq!(paths.iter().map(|p| p.exists()).collect::<Vec<_>>(), [false, false, true]);
}
