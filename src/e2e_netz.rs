//! Played through without a window: folders on the network that answer at once and take their time to list
//! (see `fsops::slow_dir`).
use super::e2e::*;
use super::*;
use egui::Role;

const SLOW: &str = "netz-900";

fn rig(name: &str) -> Rig {
    let files = ["netz-0/a.txt", "netz-0/b.txt", "netz-900/a.txt", "netz-900/b.txt", "c/"];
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

/// Runs a step that must give the window back before the list can be there.
fn free<T>(step: impl FnOnce() -> T) -> T {
    let start = Instant::now();
    let done = step();
    assert!(start.elapsed() < Duration::from_millis(850), "{:?}", start.elapsed());
    done
}

/// Long enough for a list that nobody waits for any more to come in.
fn later(r: &mut Rig) {
    std::thread::sleep(Duration::from_millis(1000));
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
    let far = r.p(SLOW);
    free(|| r.app.goto(0, far.clone(), None, Some("b.txt")));
    assert!(r.app.busy.is_some() && r.dir(0) == r.base);
    r.wait();
    assert_eq!((r.dir(0), r.names(0), r.cur(0)), (far.clone(), vec!["..", "a.txt", "b.txt"], "b.txt"));
    assert!(r.app.panels[0].hist_pos == past + 1 && r.calm());

    // what goes on after the folder is open does so later too
    r.go(0, "");
    free(|| r.app.open_place(0, &far.join("b*").display().to_string()));
    r.wait();
    assert_eq!((r.dir(0), r.names(0)), (far.clone(), vec!["..", "b.txt"]));
    r.app.panels[0].x.filter.clear();
    r.go(0, "");
    free(|| r.app.feed(0, vec![far.join("a.txt"), far.join("b.txt")]));
    r.wait();
    assert_eq!((r.app.panels[0].branch, r.names(0)), (true, vec!["..", "a.txt", "b.txt"]));
}

/// Given up, a folder does not come up after all; one that cannot be read says so, and the side stays where it was.
#[test]
fn given_up_or_gone_the_side_stays_where_it_is() {
    let mut r = rig("net-stop");
    r.app.goto(0, r.p(SLOW), None, None);
    r.run(vec![], NONE);
    r.click(Role::Button, "Abbrechen", 0);
    until(&mut r, |r| r.app.busy.is_none());
    r.go(0, "c");
    later(&mut r);
    assert_eq!((r.dir(0), r.names(0)), (r.p("c"), vec![".."]));

    // gone from the start: one that goes away meanwhile may have been listed just before
    r.app.goto(0, r.p("netz-901"), None, None);
    assert!(r.app.busy.is_some());
    r.wait();
    assert!(r.info().1.contains("netz-901"), "{:?}", r.info());
    r.said();
    assert_eq!((r.dir(0), r.names(0)), (r.p("c"), vec![".."]));
}

/// Read again, a side keeps its rows, marks and cursor until the new list is there. A list that is older than what the
/// side shows by then is thrown away.
#[test]
fn read_again_the_rows_stay_until_the_new_ones_are_there() {
    let mut r = rig("net-again");
    let far = r.p(SLOW);
    r.app.goto(0, far.clone(), None, Some("b.txt"));
    r.wait();
    r.app.panels[0].entries.iter_mut().find(|e| e.name == "a.txt").unwrap().selected = true;
    std::fs::write(far.join("0.txt"), "").unwrap();
    free(|| r.app.reread(0, false));
    assert_eq!(r.names(0), ["..", "a.txt", "b.txt"]);
    until(&mut r, |r| r.names(0).len() == 4);
    assert_eq!((r.names(0), r.marked(0), r.cur(0)), (vec!["..", "0.txt", "a.txt", "b.txt"], vec!["a.txt"], "b.txt"));

    // the person goes on meanwhile
    r.app.reread(0, false);
    assert!(r.app.x.watch.reads(0));
    r.go(0, "c");
    later(&mut r);
    assert_eq!((r.dir(0), r.names(0)), (r.p("c"), vec![".."]));

    // deleted, and read at once: the list from before that does not bring the file back
    r.app.goto(0, far.clone(), None, None);
    r.wait();
    r.app.reread(0, false);
    std::thread::sleep(Duration::from_millis(100));
    std::fs::remove_file(far.join("0.txt")).unwrap();
    r.app.reload();
    assert!(r.names(0) == ["..", "a.txt", "b.txt"] && !r.app.x.watch.reads(0));

    // the folder goes away: the side goes up, as ever
    r.app.reread(0, false);
    std::fs::remove_dir_all(&far).unwrap();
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
    let far = r.p(SLOW);
    let tab = r.app.tab_for(0, far.clone());
    free(|| r.app.tab_add(0, tab, true));
    r.run(vec![], NONE);
    assert!(r.names(0).is_empty() && r.labels(Role::Label).iter().any(|l| l.contains("wird gelesen")));
    until(&mut r, |r| r.names(0) == ["..", "a.txt", "b.txt"]);
    r.app.tab_switch(0, 0);
    std::fs::remove_file(far.join("a.txt")).unwrap();
    free(|| r.app.tab_switch(0, 1));
    assert_eq!((r.dir(0), r.names(0)), (far, vec!["..", "a.txt", "b.txt"]));
    until(&mut r, |r| r.names(0) == ["..", "b.txt"]);
}
