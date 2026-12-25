//! Played through without a window: folders on the network that answer at once and take their time to list
//! (see `fsops::slow_dir`). They list when the test lets them, however busy the computer is.
use super::e2e::*;
use super::*;
use egui::Role;

fn rig(name: &str) -> Rig {
    let files = ["netz-0/a.txt", "netz-0/b.txt", "c/"];
    let mut r = Rig::plain(name, &files.map(|f| (f, "")));
    r.app.x.watch_off = true;
    r
}

/// Frames until `ok`.
fn until(r: &mut Rig, ok: impl Fn(&Rig) -> bool) {
    let start = Instant::now();
    while !ok(r) {
        assert!(start.elapsed() < Duration::from_secs(20), "{:?} {:?}", r.dir(0), r.names(0));
        std::thread::sleep(Duration::from_millis(5));
        r.run(vec![], NONE);
    }
}

/// As long as this is kept the folder does not list. A step that waited for the list would find it only then.
struct Shut(PathBuf);

impl Shut {
    fn new(dir: &Path) -> Shut {
        let file = dir.with_extension("zu");
        std::fs::write(&file, "").unwrap();
        Shut(file)
    }
}

impl Drop for Shut {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// The list may come, and nobody waits for it any more: long enough for it to come in.
fn later(r: &mut Rig, shut: Shut) {
    drop(shut);
    std::thread::sleep(Duration::from_millis(200));
    r.settle();
}

#[test]
fn a_folder_that_lists_at_once_opens_in_the_same_step() {
    let mut r = rig("net-quick");
    // on a busy computer even this can take longer than the window waits
    let opened = (0..20).any(|_| {
        r.wait();
        r.go(0, "");
        let past = r.app.panels[0].hist_pos;
        r.app.goto(0, r.p("netz-0"), None, Some("b.txt"));
        if r.app.busy.is_some() {
            return false;
        }
        assert_eq!((r.dir(0), r.names(0), r.cur(0)), (r.p("netz-0"), vec!["..", "a.txt", "b.txt"], "b.txt"));
        assert_eq!(r.app.panels[0].hist_pos, past + 1);
        true
    });
    assert!(opened);
    // a new file shows with the same step too
    std::fs::write(r.p("netz-0/c.txt"), "").unwrap();
    let shown = (0..20).any(|_| {
        until(&mut r, |r| !r.app.x.watch.reads(0));
        r.app.reread(0, false);
        !r.app.x.watch.reads(0)
    });
    assert!(shown && r.names(0) == ["..", "a.txt", "b.txt", "c.txt"] && r.cur(0) == "b.txt");
}

#[test]
fn a_folder_that_takes_long_opens_without_holding_up_the_window() {
    let mut r = rig("net-open");
    let past = r.app.panels[0].hist_pos;
    let far = r.p("netz-0");
    let shut = Shut::new(&far);
    r.app.goto(0, far.clone(), None, Some("b.txt"));
    assert!(r.app.busy.is_some() && r.dir(0) == r.base);
    drop(shut);
    r.wait();
    assert_eq!((r.dir(0), r.names(0), r.cur(0)), (far.clone(), vec!["..", "a.txt", "b.txt"], "b.txt"));
    assert!(r.app.panels[0].hist_pos == past + 1 && r.calm());

    // what goes on after the folder is open does so later too
    r.go(0, "");
    let shut = Shut::new(&far);
    r.app.open_place(0, &far.join("b*").display().to_string());
    assert!(r.app.busy.is_some());
    drop(shut);
    let Ok(Out::Then(opened)) = r.app.busy.take().unwrap().rx.recv() else { panic!("{:?}", r.info()) };
    // the pattern has the folder read once more, and nobody waits for that either
    let shut = Shut::new(&far);
    opened(&mut r.app);
    assert!(r.app.x.watch.reads(0) && r.dir(0) == far);
    drop(shut);
    until(&mut r, |r| r.names(0) == ["..", "b.txt"]);
    r.app.panels[0].x.filter.clear();
    r.go(0, "");
    let shut = Shut::new(&far);
    r.app.feed(0, vec![far.join("a.txt"), far.join("b.txt")]);
    assert!(r.app.busy.is_some());
    drop(shut);
    r.wait();
    assert_eq!((r.app.panels[0].branch, r.names(0)), (true, vec!["..", "a.txt", "b.txt"]));
}

/// Given up, a folder does not come up after all; one that cannot be read says so, and the side stays where it was.
#[test]
fn given_up_or_gone_the_side_stays_where_it_is() {
    let mut r = rig("net-stop");
    let shut = Shut::new(&r.p("netz-0"));
    r.app.goto(0, r.p("netz-0"), None, None);
    r.run(vec![], NONE);
    r.click(Role::Button, "Abbrechen", 0);
    until(&mut r, |r| r.app.busy.is_none());
    r.go(0, "c");
    later(&mut r, shut);
    assert_eq!((r.dir(0), r.names(0)), (r.p("c"), vec![".."]));

    // a step back that is given up leaves the history where it was
    let last = r.app.panels[0].hist.len() - 1;
    r.app.panels[0].hist.insert(last, r.p("netz-0"));
    (r.app.panels[0].hist_pos, r.app.active) = (last + 1, 0);
    let shut = Shut::new(&r.p("netz-0"));
    r.key(Key::ArrowLeft, ALT);
    assert!(r.app.busy.is_some());
    r.click(Role::Button, "Abbrechen", 0);
    until(&mut r, |r| r.app.busy.is_none());
    drop(shut);
    r.go(0, "");
    let ends = [r.p("netz-0"), r.p("c"), r.base.clone()];
    assert!(r.app.panels[0].hist.ends_with(&ends), "{:?}", r.app.panels[0].hist);
    // one that is not given up goes there, and forward again
    for (key, to) in [(Key::ArrowLeft, 1), (Key::ArrowLeft, 0), (Key::ArrowRight, 1)] {
        r.key(key, ALT);
        r.wait();
        assert!(r.dir(0) == ends[to] && r.app.panels[0].hist.ends_with(&ends));
    }

    // gone from the start: one that goes away meanwhile may have been listed just before
    let shut = Shut::new(&r.p("netz-1"));
    r.app.goto(0, r.p("netz-1"), None, None);
    assert!(r.app.busy.is_some());
    drop(shut);
    r.wait();
    assert!(r.info().1.contains("netz-1"), "{:?}", r.info());
    r.said();
    assert_eq!((r.dir(0), r.names(0)), (r.p("c"), vec![".."]));
}

/// Read again, a side keeps its rows, marks and cursor until the new list is there. A list that is older than what the
/// side shows by then is thrown away.
#[test]
fn read_again_the_rows_stay_until_the_new_ones_are_there() {
    let mut r = rig("net-again");
    let far = r.p("netz-0");
    r.app.goto(0, far.clone(), None, Some("b.txt"));
    r.wait();
    r.app.panels[0].entries.iter_mut().find(|e| e.name == "a.txt").unwrap().selected = true;
    std::fs::write(far.join("0.txt"), "").unwrap();
    let shut = Shut::new(&far);
    r.app.reread(0, false);
    assert_eq!(r.names(0), ["..", "a.txt", "b.txt"]);
    drop(shut);
    until(&mut r, |r| r.names(0).len() == 4);
    assert_eq!((r.names(0), r.marked(0), r.cur(0)), (vec!["..", "0.txt", "a.txt", "b.txt"], vec!["a.txt"], "b.txt"));

    // the person goes on meanwhile
    let shut = Shut::new(&far);
    r.app.reread(0, false);
    assert!(r.app.x.watch.reads(0));
    r.go(0, "c");
    later(&mut r, shut);
    assert_eq!((r.dir(0), r.names(0)), (r.p("c"), vec![".."]));

    // deleted, and read at once: the list from before that does not bring the file back
    r.app.goto(0, far.clone(), None, None);
    r.wait();
    let shut = Shut::new(&far);
    r.app.reread(0, false);
    std::fs::remove_file(far.join("0.txt")).unwrap();
    drop(shut);
    r.app.reload();
    assert!(r.names(0) == ["..", "a.txt", "b.txt"] && !r.app.x.watch.reads(0));

    // the folder goes away: the side goes up, as ever
    let shut = Shut::new(&far);
    r.app.reread(0, false);
    std::fs::remove_dir_all(&far).unwrap();
    drop(shut);
    until(&mut r, |r| r.dir(0) == r.base);
}

/// A file from the future, as a server with a fast clock makes them, does not have the folder read again and again.
#[test]
fn a_slow_folder_is_read_once_for_each_change() {
    let mut r = Rig::plain("net-clock", &[("netz-300/a.txt", "")]);
    r.set("refresh.refresh_beim_erzeugen", "1");
    r.set("refresh.auch_bei_aenderungen", "1");
    let far = r.p("netz-300");
    let ahead = std::fs::File::options().write(true).open(far.join("a.txt")).unwrap();
    ahead.set_modified(std::time::SystemTime::now() + Duration::from_secs(3600)).unwrap();
    r.app.goto(0, far.clone(), None, None);
    r.wait();
    let mut times = std::collections::HashSet::new();
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(3) {
        std::thread::sleep(Duration::from_millis(5));
        r.run(vec![], NONE);
        times.insert(r.app.panels[0].x.read_at);
    }
    assert!(times.len() <= 2, "read {} times", times.len());
    std::fs::write(far.join("b.txt"), "").unwrap();
    until(&mut r, |r| r.names(0) == ["..", "a.txt", "b.txt"]);
}

#[test]
fn tabs_with_a_slow_folder_come_to_the_front_at_once() {
    let mut r = rig("net-tabs");
    let far = r.p("netz-0");
    // the share has answered already: only the list is waited for
    r.app.goto(0, far.clone(), None, None);
    r.wait();
    r.go(0, "");
    let tab = r.app.tab_for(0, far.clone());
    let shut = Shut::new(&far);
    r.app.tab_add(0, tab, true);
    r.run(vec![], NONE);
    assert!(r.names(0).is_empty() && r.labels(Role::Label).iter().any(|l| l.contains("wird gelesen")));
    drop(shut);
    until(&mut r, |r| r.names(0) == ["..", "a.txt", "b.txt"]);
    r.app.tab_switch(0, 0);
    std::fs::remove_file(far.join("a.txt")).unwrap();
    let shut = Shut::new(&far);
    r.app.tab_switch(0, 1);
    // what it showed before may be long out of date
    assert_eq!((r.dir(0), r.names(0)), (far, vec![]));
    drop(shut);
    until(&mut r, |r| r.names(0) == ["..", "b.txt"]);
}

/// Every row shown is a file of the folder shown, whatever way a side came there.
fn rows_belong_here(r: &Rig) {
    for i in 0..2 {
        for n in r.names(i).iter().filter(|n| **n != ".." && !n.ends_with(".zu")) {
            assert!(r.dir(i).join(n).exists(), "{n} is not in {}", r.dir(i).display());
        }
    }
}

/// `same.txt` lies in every folder, and each has one file more that tells it from the others. The share has answered
/// already, and a second tab, locked on the slow folder, stands in the folder `at`.
fn twins(name: &str, at: &str) -> Rig {
    let dirs = ["", "c/", "netz-0/", "netz-0/sub/", "netz-1/"];
    let files = dirs.map(|d| [format!("{d}same.txt"), format!("{d}only in {}.txt", d.replace('/', " "))]).concat();
    let mut r = Rig::plain(name, &files.iter().map(|f| (f.as_str(), "")).collect::<Vec<_>>());
    r.app.x.watch_off = true;
    r.app.goto(0, r.p("netz-0"), None, None);
    r.wait();
    r.go(0, "");
    let tab = r.app.tab_for(0, r.p(at));
    r.app.tab_add(0, tab, true);
    until(&mut r, |r| r.names(0).len() > 1);
    (r.app.panels[0].x.lock, r.app.panels[0].x.base) = (2, r.p("netz-0"));
    r.app.tab_switch(0, 0);
    r.settle();
    r
}

#[test]
fn a_locked_tab_that_goes_back_to_its_slow_folder_deletes_nothing_there() {
    let mut r = twins("net-locked", "netz-0/sub");
    let shut = Shut::new(&r.p("netz-0"));
    r.app.tab_switch(0, 1);
    assert!(r.app.x.watch.reads(0));
    assert_eq!((r.dir(0), r.names(0)), (r.p("netz-0"), vec![]));
    r.app.active = 0;
    r.key(Key::Delete, SHIFT);
    r.key(Key::Enter, NONE);
    drop(shut);
    until(&mut r, |r| !r.app.x.watch.reads(0));
    r.wait();
    assert!(r.has("netz-0/same.txt") && r.has("netz-0/sub/same.txt"));
    assert_eq!(r.names(0), ["..", "sub", "only in netz-0 .txt", "same.txt"]);
}

/// The folder of a side is gone, and the one above it takes long.
#[test]
fn up_from_a_folder_that_is_gone_the_rows_do_not_come_along() {
    for tab in [true, false] {
        let mut r = twins(&format!("net-up-{tab}"), "c");
        r.go(0, "netz-0/sub");
        r.on("same.txt");
        if tab {
            r.app.tab_switch(0, 1);
            r.settle();
        }
        std::fs::remove_dir_all(r.p("netz-0/sub")).unwrap();
        let shut = Shut::new(&r.p("netz-0"));
        if tab {
            r.app.tab_switch(0, 0);
        } else {
            r.app.reload_keep();
        }
        assert!(r.app.x.watch.reads(0));
        assert_eq!((r.dir(0), r.names(0)), (r.p("netz-0"), vec![]));
        drop(shut);
        until(&mut r, |r| !r.app.x.watch.reads(0));
        assert_eq!((r.names(0), r.cur(0)), (vec!["..", "only in netz-0 .txt", "same.txt"], "same.txt"));
    }
}

/// All ways a side changes its folder, one after the other: with the lists still to come, and before the last one is in.
#[test]
fn no_way_leaves_rows_of_another_folder() {
    type Way = fn(&mut Rig);
    // the name, whether the lists come later on this way, and what is done
    let ways: [(&str, bool, Way); 16] = [
        ("tab", true, |r| r.app.step_tab(0, 1)),
        ("goto", true, |r| r.app.goto(0, r.p("c"), None, None)),
        ("swap", true, |r| r.app.todo.push(Cmd::Swap)),
        ("swap back", true, |r| r.app.todo.push(Cmd::Swap)),
        ("other tab", true, |r| r.app.step_tab(0, 1)),
        ("history", true, |r| r.app.go_spot(0, &r.p("netz-0/sub"))),
        ("up", true, |r| r.app.parent()),
        ("branch", false, |r| r.app.toggle_branch(0)),
        ("away from the branch", true, |r| r.app.step_tab(0, 1)),
        ("tab with a branch", false, |r| r.app.step_tab(0, 1)),
        ("branch off", false, |r| r.app.toggle_branch(0)),
        ("hidden", true, |r| {
            r.app.hidden = !r.app.hidden;
            r.app.reload_keep();
        }),
        ("tree", false, |r| r.app.toggle_tree(0)),
        ("tree off", false, |r| r.app.toggle_tree(0)),
        ("feed", true, |r| r.app.feed(1, vec![r.p("netz-0/same.txt"), r.p("netz-0/sub/same.txt")])),
        ("forgotten", true, |r| r.app.panels[0].dir = r.p("c")),
    ];
    let mut r = twins("net-ways", "netz-1");
    for wait in [false, true] {
        for (name, later, way) in &ways {
            println!("{name}, wait: {wait}");
            r.app.active = 0;
            let shut = later.then(|| [Shut::new(&r.p("netz-0")), Shut::new(&r.p("netz-1"))]);
            let start = Instant::now();
            way(&mut r);
            for _ in 0..3 {
                r.run(vec![], NONE);
                rows_belong_here(&r);
            }
            assert!(start.elapsed() < Duration::from_secs(15), "the window waited for the list");
            drop(shut);
            if wait || r.app.busy.is_some() {
                until(&mut r, |r| r.app.busy.is_none() && [0, 1].iter().all(|i| !r.app.x.watch.reads(*i)));
                rows_belong_here(&r);
            }
        }
        r.app.reload();
    }
}

/// The window comes back while the folder is slow: rows, marks and a new name being typed stay until the new ones are in.
#[test]
fn back_in_the_window_the_rows_stay_until_the_new_ones_are_there() {
    let mut r = rig("net-front");
    r.app.goto(0, r.p("netz-0"), None, Some("b.txt"));
    r.wait();
    r.app.active = 0;
    r.app.panels[0].entries.iter_mut().for_each(|e| e.selected = e.name != "..");
    r.app.rename_one(&["b.txt".to_string()]);
    std::fs::remove_file(r.p("netz-0/a.txt")).unwrap();
    let shut = Shut::new(&r.p("netz-0"));
    let ctx = r.ctx.clone();
    r.app.watch_frame(&ctx, false);
    r.app.watch_frame(&ctx, true);
    assert!(r.app.x.watch.reads(0) && r.app.rename.is_some());
    assert_eq!((r.names(0), r.marked(0)), (vec!["..", "a.txt", "b.txt"], vec!["a.txt", "b.txt"]));
    drop(shut);
    until(&mut r, |r| r.names(0) == ["..", "b.txt"]);
    assert_eq!((r.marked(0), r.cur(0), r.app.rename.is_some()), (vec!["b.txt"], "b.txt", true));
}

/// The click that brings the window back is for the row it hits, however slow the folder is.
#[test]
fn the_click_back_into_the_window_hits_its_row() {
    use egui::PointerButton::{Primary, Secondary};
    // whether the right button marks, the button, how often, and what the cursor is on then, is marked, and in front
    let clicks = [
        ("0", Primary, 1, "c.txt", vec![], false),
        ("0", Primary, 2, "..", vec![], false),
        ("0", Secondary, 1, "c.txt", vec!["c.txt"], false),
        ("1", Primary, 1, "c.txt", vec![], false),
        ("1", Primary, 2, "..", vec![], false),
        ("1", Secondary, 1, "c.txt", vec![], true),
    ];
    for (n, (rmb, button, times, cur, marked, menu)) in clicks.into_iter().enumerate() {
        let mut r = Rig::plain(&format!("net-click{n}"), &["a.txt", "c.txt", "sub/x.txt"].map(|f| (f, "")));
        std::fs::create_dir_all(r.p("netz-0/sub")).unwrap();
        ["a.txt", "c.txt"].iter().for_each(|f| std::fs::write(r.p("netz-0").join(f), "").unwrap());
        r.set("operation.markieren_mit_der", rmb);
        r.app.goto(0, r.p("netz-0"), None, Some("a.txt"));
        r.wait();
        let at = r.row(if times == 2 { "sub" } else { "c.txt" }, 0);
        let shut = Shut::new(&r.p("netz-0"));
        r.run(vec![egui::Event::PointerMoved(at)], NONE);
        let ctx = r.ctx.clone();
        r.app.watch_frame(&ctx, false);
        for pressed in [true, false].repeat(times) {
            // as the system tells it: the window is in front, and the button is down
            r.run(vec![egui::Event::PointerButton { pos: at, button, pressed, modifiers: NONE }], NONE);
            assert!(r.app.x.watch.reads(0) || times == 2, "{n}");
        }
        r.run(vec![], NONE);
        let to = if times == 2 { "netz-0/sub" } else { "netz-0" };
        assert_eq!((r.dir(0), r.cur(0), r.marked(0)), (r.p(to), cur, marked.clone()), "{n}");
        drop(shut);
        until(&mut r, |r| !r.app.x.watch.reads(0));
        assert_eq!((r.dir(0), r.cur(0), r.marked(0)), (r.p(to), cur, marked), "{n}");
        assert_eq!(!matches!(r.app.dlg, Dlg::None), menu, "{n}");
    }
}

/// The file whose new name is being typed goes away: the name does not go to its neighbour, whoever reads the side again.
#[test]
fn a_new_name_is_for_the_file_it_was_typed_for() {
    type Again = fn(&mut App);
    let ways: [Again; 3] = [|app| app.reload_keep(), |app| app.reload(), |app| app.reread(0, true)];
    for (n, again) in ways.into_iter().enumerate() {
        let mut r = rig(&format!("net-rename{n}"));
        r.go(0, "netz-0");
        r.wait();
        r.app.active = 0;
        r.on("a.txt");
        r.app.rename_one(&["a.txt".to_string()]);
        r.run(vec![], NONE);
        std::fs::write(r.p("netz-0/0.txt"), "").unwrap();
        again(&mut r.app);
        until(&mut r, |r| r.names(0).len() == 4);
        assert!(r.app.rename.is_some() && r.cur(0) == "a.txt", "{n}");
        std::fs::remove_file(r.p("netz-0/a.txt")).unwrap();
        again(&mut r.app);
        until(&mut r, |r| r.names(0).len() == 3);
        assert!(r.app.rename.is_none(), "{n}");
        r.key(Key::Enter, NONE);
        assert_eq!(r.names(0), ["..", "0.txt", "b.txt"], "{n}");
    }
}

/// Commands in a row wait for the list of a slow folder. When it cannot be read, or the person goes elsewhere, they end:
/// they were not meant for what is shown then.
#[test]
fn commands_in_a_row_wait_for_the_list() {
    for way in 0..4 {
        let mut r = twins(&format!("net-chain{way}"), "netz-0/sub");
        let shut = Shut::new(&r.p("netz-0"));
        r.app.active = 0;
        r.app.command("cm_SwitchToNextTab,cm_SelectAll");
        for _ in 0..10 {
            r.run(vec![], NONE);
        }
        assert!(r.app.x.watch.reads(0) && r.app.x.chain.len() == 1, "{way}");
        match way {
            1 => std::fs::remove_dir_all(r.p("netz-0")).unwrap(),
            2 => r.go(0, "c"),
            3 => r.key(Key::Tab, NONE),
            _ => {}
        }
        // the person went elsewhere: they end although the list never came
        let shut = (way > 1).then_some(shut);
        until(&mut r, |r| r.app.x.chain.is_empty());
        r.settle();
        assert_eq!((r.app.active, r.marked(0).contains(&"same.txt")), (usize::from(way == 3), way == 0), "{way}");
        assert!(r.marked(1).is_empty(), "{way}");
        drop(shut);
    }
}

/// The folder goes away while a new name is being typed: the file of the same name in the one above keeps its name.
#[test]
fn a_new_name_does_not_go_up_with_the_side() {
    for up in ["c", "netz-0"] {
        let mut r = Rig::plain(&format!("net-rename-{up}"), &["same.txt", "sub/same.txt"].map(|f| (f, "")));
        for f in ["same.txt", "sub/same.txt"] {
            std::fs::create_dir_all(r.p(&format!("{up}/sub"))).unwrap();
            std::fs::write(r.p(&format!("{up}/{f}")), "").unwrap();
        }
        r.app.x.watch_off = true;
        r.go(0, &format!("{up}/sub"));
        r.app.active = 0;
        r.on("same.txt");
        r.app.rename_one(&["same.txt".to_string()]);
        std::fs::remove_dir_all(r.p(&format!("{up}/sub"))).unwrap();
        r.app.reload_keep();
        until(&mut r, |r| r.names(0) == ["..", "same.txt"]);
        assert_eq!((r.dir(0), r.cur(0), r.app.rename.is_none()), (r.p(up), "same.txt", true));
    }
}

/// Another folder does not open while the list of a slow one is on its way: that list still comes.
#[test]
fn a_folder_that_does_not_open_leaves_the_list_on_its_way() {
    let mut r = twins("net-fail", "netz-0/sub");
    let shut = Shut::new(&r.p("netz-0"));
    r.app.tab_switch(0, 1);
    assert!(r.app.x.watch.reads(0));
    r.app.goto(0, r.p("same.txt"), None, None);
    r.said();
    assert!(r.app.x.watch.reads(0) && r.names(0).is_empty());
    drop(shut);
    until(&mut r, |r| !r.names(0).is_empty());
    assert_eq!((r.dir(0), r.names(0)), (r.p("netz-0"), vec!["..", "sub", "only in netz-0 .txt", "same.txt"]));
}

/// The marks of a big branch view on this computer are there again after a look at another tab.
#[test]
fn the_marks_of_a_big_branch_view_stay_in_its_tab() {
    let files: Vec<String> = (0..70).map(|n| format!("c/u{n:02}/{n:02}.txt")).collect();
    let mut r = Rig::plain("net-branch", &files.iter().map(|f| (f.as_str(), "")).collect::<Vec<_>>());
    r.app.x.watch_off = true;
    r.go(0, "c");
    r.app.toggle_branch(0);
    r.wait();
    let p = &mut r.app.panels[0];
    p.entries.iter_mut().filter(|e| e.name != "..").for_each(|e| e.selected = true);
    let tab = r.app.tab_for(0, r.p(""));
    r.app.tab_add(0, tab, true);
    r.app.tab_switch(0, 0);
    r.wait();
    assert_eq!((r.names(0).len(), r.marked(0).len()), (71, 70));
}

/// While the rows are still to come there is no menu: it would be that of the whole folder.
#[test]
fn no_menu_for_a_folder_whose_rows_are_still_to_come() {
    let mut r = twins("net-menu", "netz-0/sub");
    r.app.active = 0;
    let shut = Shut::new(&r.p("netz-0"));
    r.app.tab_switch(0, 1);
    r.key(Key::F10, SHIFT);
    assert!(r.app.x.watch.reads(0) && r.calm());
    drop(shut);
    until(&mut r, |r| !r.app.x.watch.reads(0));
    r.key(Key::F10, SHIFT);
    assert!(!r.calm());
}

/// Work behind the panels ends: the marks stay. The folder is gone by then: its marks do not go to the one above.
#[test]
fn marks_do_not_go_up_with_the_side() {
    for sub in ["netz-0/sub", "c/sub"] {
        let mut r = twins(&format!("net-marks-{}", &sub[..1]), "c");
        std::fs::create_dir_all(r.p(sub)).unwrap();
        std::fs::write(r.p(sub).join("same.txt"), "").unwrap();
        r.go(0, sub);
        r.app.panels[0].entries.iter_mut().filter(|e| e.name == "same.txt").for_each(|e| e.selected = true);
        r.app.reload_keep();
        assert_eq!(r.marked(0), ["same.txt"]);
        std::fs::remove_dir_all(r.p(sub)).unwrap();
        r.app.reload_keep();
        until(&mut r, |r| r.names(0).contains(&"same.txt"));
        assert_eq!((Some(r.dir(0).as_path()), r.marked(0)), (r.p(sub).parent(), vec![""; 0]), "{sub}");
    }
}
