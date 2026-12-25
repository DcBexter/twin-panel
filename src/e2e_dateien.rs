//! Plays copying, moving, deleting and new folders through: the questions of a job, its window, masks.
use super::*;
use crate::e2e::*;
use egui::Role;

impl Rig {
    /// Works until the job in front asks something; the number of the question.
    pub fn asks(&mut self) -> u8 {
        let t = Instant::now();
        while t.elapsed() < Duration::from_secs(20) {
            if let Some(j) = self.app.job.as_ref().filter(|j| j.ask.is_some()) {
                let why = j.why;
                self.settle();
                return why;
            }
            std::thread::sleep(Duration::from_millis(5));
            self.run(vec![], NONE);
        }
        panic!("the job did not ask");
    }
}

/// Two panels: "l" on the left with the cursor's work, "r" on the right. Names without a folder lie on the left.
fn two(name: &str, files: &[(&str, &str)]) -> Rig {
    let mut r = Rig::plain(name, files);
    r.app.opts.trash = false;
    r.go(0, "l");
    r.go(1, "r");
    r
}

/// F5 or F6 with `to` in the target field (empty = as offered), and OK.
fn send(r: &mut Rig, key: Key, to: &str) {
    r.key(key, NONE);
    if !to.is_empty() {
        r.text(to);
    }
    r.key(Key::Enter, NONE);
}

#[test]
fn overwrite_window_answers() {
    let files = [("l/a.txt", "new text"), ("l/b.txt", "b"), ("r/a.txt", "old"), ("r/b.txt", "old b")];
    let mut r = two("over", &files);
    // both files are shown, and compared on request
    r.mark(&["a.txt", "b.txt"]);
    send(&mut r, Key::F5, "");
    assert_eq!(r.asks(), 0);
    assert!(r.sees(Role::Label, "Vorhanden:") && r.sees(Role::Label, "Neu:"));
    r.click(Role::Button, "Inhalt vergleichen", 0);
    for _ in 0..200 {
        std::thread::sleep(Duration::from_millis(5));
        r.settle();
        if r.sees(Role::Label, "Der Inhalt ist verschieden.") {
            break;
        }
    }
    assert!(r.sees(Role::Label, "Der Inhalt ist verschieden."), "{:?}", r.labels(Role::Label));
    // "smaller ones" holds for the second file as well: that one is bigger and stays
    r.click(Role::Button, "Kleinere ersetzen", 0);
    r.wait();
    assert_eq!((r.read("r/a.txt"), r.read("r/b.txt")), ("new text".into(), "old b".into()));
    // the rule is gone with the job; now the new file gets another name
    r.on("b.txt");
    send(&mut r, Key::F6, "");
    assert_eq!(r.asks(), 0);
    r.click(Role::Button, "Umbenennen", 0);
    r.wait();
    assert_eq!((r.read("r/b.txt"), r.read("r/b (2).txt")), ("old b".into(), "b".into()));
    assert!(!r.has("l/b.txt"));
}

#[test]
fn a_failure_waits_for_an_answer() {
    let mut r = two("fail", &[("l/d/x.txt", "x"), ("l/e.txt", "e"), ("r/d", "a file")]);
    r.mark(&["d", "e.txt"]);
    send(&mut r, Key::F5, "");
    assert_eq!(r.asks(), 7);
    // the hindrance goes, and the same step works
    std::fs::remove_file(r.p("r/d")).unwrap();
    r.click(Role::Button, "Wiederholen", 0);
    r.wait();
    assert_eq!((r.read("r/d/x.txt"), r.read("r/e.txt")), ("x".into(), "e".into()));
    assert!(r.calm(), "nothing is left to report");
}

#[test]
fn masks_and_new_folders_for_copies() {
    let mut r = two("mask", &[("l/a.txt", "a"), ("l/b.doc", "b"), ("r/", "")]);
    r.mark(&["a.txt", "b.doc"]);
    let to = r.p("r/new/deep").join("x_**.bak").display().to_string();
    send(&mut r, Key::F5, &to);
    r.wait();
    assert_eq!((r.read("r/new/deep/x_a.bak"), r.read("r/new/deep/x_b.bak")), ("a".into(), "b".into()));
    // only the case changes
    r.mark(&[]);
    r.on("a.txt");
    send(&mut r, Key::F6, "A.txt");
    r.wait();
    let names: Vec<_> = std::fs::read_dir(r.p("l")).unwrap().map(|e| e.unwrap().file_name()).collect();
    assert!(names.iter().any(|n| n == "A.txt") && names.len() == 2, "{names:?}");
}

#[test]
fn a_job_pauses_goes_to_the_background_and_holds_up_the_end() {
    let big = "x".repeat(200 << 10);
    let mut r = two("bg", &[("l/big.bin", &big), ("l/small.txt", "s"), ("r/", "")]);
    r.app.set.set_free("transfer.limit", "1");
    r.app.set.set_free("transfer.kbs", "4");
    r.on("big.bin");
    send(&mut r, Key::F5, "");
    r.click(Role::Button, "Pause", 0);
    assert!(r.app.job.as_ref().unwrap().paused);
    // a line that comes above the buttons leaves them their ids, or a click under way would be lost
    let id = |r: &Rig| r.find(Role::Button, "Abbrechen", 0).unwrap().0;
    let before = id(&r);
    let job = r.app.job.as_mut().unwrap();
    job.size = if job.size.is_some() { None } else { Some((1, 2)) };
    r.run(vec![], NONE);
    assert_eq!(id(&r), before);
    r.click(Role::Button, "Fortsetzen", 0);
    r.click(Role::Button, "Im Hintergrund", 0);
    assert!(r.app.job.is_none() && r.app.bg.len() == 1 && r.app.bg[0].beside);
    // another one goes on meanwhile
    r.on("small.txt");
    send(&mut r, Key::F5, "");
    let t = Instant::now();
    while r.app.job.is_some() {
        assert!(t.elapsed() < Duration::from_secs(10));
        r.run(vec![], NONE);
    }
    assert!(r.has("r/small.txt") && !r.has("r/big.bin") && r.app.bg.len() == 1);
    // the program asks before it ends with work left
    let ctx = r.ctx.clone();
    r.app.run(Cmd::Exit, &ctx);
    r.settle();
    assert!(!r.closed);
    r.click(Role::Button, "Weiterarbeiten", 0);
    assert!(!r.closed && r.app.bg.len() == 1);
    r.app.run(Cmd::Exit, &ctx);
    r.settle();
    r.click(Role::Button, "Beenden", 0);
    assert!(r.closed && r.app.bg.is_empty());
    // the window waits for the thread, but not for ever: a disk under load may take longer to remove the file
    let left = |r: &Rig| -> Vec<_> { std::fs::read_dir(r.p("r")).unwrap().map(|e| e.unwrap().file_name()).collect() };
    let t = Instant::now();
    while left(&r) != ["small.txt"] {
        assert!(t.elapsed() < Duration::from_secs(20), "no half file stays: {:?}", left(&r));
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn folders_and_space_with_placeholders() {
    let mut r = two("f7", &[("l/", ""), ("r/", "")]);
    r.key(Key::F7, NONE);
    r.text("<8-10>test[C]");
    r.settle();
    assert!(r.sees(Role::Label, "test08  …  test10"), "{:?}", r.labels(Role::Label));
    r.key(Key::Enter, NONE);
    assert!(r.calm());
    assert!(r.p("l/test08").is_dir() && r.p("l/test09").is_dir() && r.p("l/test10").is_dir());
    assert_eq!(r.app.panels[0].cur().unwrap().name, "test10");
    // the space of a marked folder
    std::fs::write(r.p("l/test08/a"), "12345").unwrap();
    r.on("test08");
    r.text(" ");
    r.wait();
    let e = r.app.panels[0].entries.iter().find(|e| e.name == "test08").unwrap();
    assert!(e.sized && e.size == 5 && e.selected);
}

#[cfg(not(windows))]
#[test]
fn a_bar_in_a_folder_name_on_linux() {
    let mut r = two("f7bar", &[("l/a|b/", ""), ("r/", "")]);
    // the name under the cursor is offered as one name, and the window says how it is written
    r.on("a|b");
    r.key(Key::F7, NONE);
    assert!(r.labels(Role::Label).iter().any(|l| l.contains("\\|")), "{:?}", r.labels(Role::Label));
    r.key(Key::Enter, NONE);
    assert!(r.calm() && !r.has("l/a") && !r.has("l/b"));
    r.key(Key::F7, NONE);
    r.text("c\\|d|e\\\\|f");
    r.key(Key::Enter, NONE);
    assert!(r.calm() && r.p("l/c|d").is_dir() && r.p("l/e\\").is_dir() && r.p("l/f").is_dir());
    // a placeholder brings the name under the cursor as one, too
    r.on("a|b");
    r.key(Key::F7, NONE);
    r.text("<1-2>[N]_[C]");
    r.key(Key::Enter, NONE);
    assert!(r.calm() && r.p("l/a|b_1").is_dir() && r.p("l/a|b_2").is_dir() && !r.has("l/a"));
}
