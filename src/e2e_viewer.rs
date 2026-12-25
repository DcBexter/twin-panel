//! Plays the viewer through as `e2e.rs` does the panels: long files, the quick view, windows of its own.
use super::e2e::*;
use super::*;
use egui::{Event, Role, ViewportId};
use std::cell::RefCell;
use std::rc::Rc;

fn shown(r: &Rig) -> &viewer::Viewer {
    match &r.app.dlg {
        Dlg::View(v) => v,
        _ => panic!("the viewer is not open"),
    }
}

/// Lets frames go by until `want` holds.
fn until(r: &mut Rig, want: impl Fn(&Rig) -> bool) {
    let t = Instant::now();
    while !want(r) {
        assert!(t.elapsed() < Duration::from_secs(30), "it never came: {:?}", r.labels(Role::Label));
        std::thread::sleep(Duration::from_millis(5));
        r.run(vec![], NONE);
    }
}

fn wheel(r: &mut Rig, at: Pos2, rows: f32) {
    r.run(vec![Event::PointerMoved(at)], NONE);
    let ev = Event::MouseWheel {
        unit: egui::MouseWheelUnit::Line,
        delta: vec2(0.0, rows),
        modifiers: NONE,
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Wheel,
    };
    r.run(vec![ev], NONE);
    for _ in 0..30 {
        r.run(vec![], NONE);
    }
}

/// The text of the row at the top of the view.
fn top(r: &Rig) -> String {
    r.labels(Role::Label).into_iter().find(|l| l.starts_with("line ")).unwrap_or_default().to_string()
}

/// A file of some megabytes: the wheel, the keys, a jump, a search to its end, and one that finds nothing.
#[test]
fn a_long_file_in_the_viewer() {
    let text: String = (1..=300_000).map(|n| format!("line {n:07} of the long file\n")).collect();
    let mut r = Rig::plain("view-long", &[("long.txt", &text)]);
    r.on("long.txt");
    r.key(Key::F3, NONE);
    r.settle();
    assert_eq!(top(&r), "line 0000001 of the long file");
    wheel(&mut r, pos2(500.0, 400.0), -1.0);
    assert!(top(&r).as_str() > "line 0000002" && top(&r).as_str() < "line 0000009", "{}", top(&r));
    r.key(Key::End, NONE);
    assert!(r.sees(Role::Label, "line 0300000 of the long file"));
    r.key(Key::PageUp, NONE);
    assert!(!r.sees(Role::Label, "line 0300000 of the long file"));

    // a line can be jumped to once all are counted
    until(&mut r, |r| shown(r).status(true).contains("/ 300000"));
    r.key(Key::G, CTRL);
    r.fill(0, ":200000");
    r.click(Role::Button, "OK", 0);
    assert!(r.sees(Role::Label, "line 0200000 of the long file"), "{}", shown(&r).note);

    r.key(Key::F7, NONE);
    r.fill(0, "0299999");
    r.click(Role::Button, "OK", 0);
    until(&mut r, |r| shown(r).sel.0 != shown(r).sel.1);
    r.settle();
    assert!(r.sees(Role::Label, "line 0299999 of the long file"));

    r.key(Key::Home, NONE);
    r.key(Key::F7, NONE);
    r.fill(0, "not in there");
    let (ok, _) = r.find(Role::Button, "OK", 0).unwrap();
    let req = egui::accesskit::ActionRequest {
        action: egui::accesskit::Action::Click,
        target_tree: egui::accesskit::TreeId::ROOT,
        target_node: ok,
        data: None,
    };
    r.run(vec![Event::AccessKitActionRequest(req)], NONE);
    until(&mut r, |r| shown(r).note.starts_with("Nicht gefunden"));
    r.key(Key::Escape, NONE);
    assert!(r.calm());
}

/// The quick view has the abilities of the viewer: keys, wheel, views, search; the panel gets the keys back.
#[test]
fn the_quick_view_is_a_viewer() {
    let long: String = (1..=500).map(|n| format!("line {n:03}\n")).collect();
    let mut r = Rig::plain("view-quick", &[("a.txt", &long), ("b.txt", "beta"), ("c/x.txt", "")]);
    r.on("a.txt");
    r.key(Key::Q, CTRL);
    let q = |r: &Rig| r.app.qcache.as_ref().map(|q| (q.title.clone(), q.v.mode)).unwrap();
    assert_eq!((q(&r), top(&r)), (("a.txt".into(), 1), "line 001".into()));

    // the wheel turns it without a click; the panel keeps the keys
    let mid = r.app.x.rects[1].unwrap().center();
    wheel(&mut r, mid, -2.0);
    assert!(top(&r).as_str() > "line 003", "{}", top(&r));
    assert!(!r.app.quick_active());

    // Tab gives it the keys, and takes them back
    r.key(Key::Tab, NONE);
    assert!(r.app.quick_active() && r.app.active == 0);
    r.key(Key::End, NONE);
    assert!(r.sees(Role::Label, "line 500") && r.cur(0) == "a.txt");
    r.key(Key::Num3, NONE);
    assert_eq!(q(&r).1, 3);
    // the menus are behind the button of the quick view and behind the right mouse button
    r.click(Role::Button, "Ansicht", 0);
    r.click(Role::MenuItem, "Optionen", 0);
    r.click(Role::Button, "1 nur Text 1", 0);
    assert_eq!(q(&r).1, 1);
    r.mouse(mid, egui::PointerButton::Secondary, 1);
    r.click(Role::MenuItem, "Bearbeiten", 0);
    r.click(Role::Button, "Suchen... F7", 0);
    r.text("LINE 25");
    r.key(Key::Enter, NONE);
    assert_eq!(r.app.qcache.as_ref().unwrap().v.sel, (249 * 9, 249 * 9 + 7));
    assert!(r.sees(Role::Label, "line 250") && r.app.quick_active());
    r.key(Key::F7, NONE);
    r.key(Key::Escape, NONE); // the line first
    assert!(r.app.quick_active() && !r.app.qcache.as_ref().unwrap().v.typing());
    r.key(Key::Tab, NONE);
    assert!(!r.app.quick_active());

    // what changes on the disk shows by itself, and the place stays
    std::fs::write(r.p("a.txt"), long.clone() + "line new\n").unwrap();
    until(&mut r, |r| r.app.qcache.as_ref().is_some_and(|q| q.v.lines().len() == 501));
    assert!(r.sees(Role::Label, "line 250"));

    // the cursor goes on to another file; a click gives the keys as well, Ctrl+Q ends it from there
    r.on("b.txt");
    r.settle();
    assert_eq!(q(&r).0, "b.txt");
    r.mouse(mid, egui::PointerButton::Primary, 1);
    assert!(r.app.quick_active() && r.app.active == 0 && r.app.quick == Some(1));
    r.key(Key::Q, CTRL);
    assert!(r.app.quick.is_none() && !r.app.quick_active());
    r.key(Key::ArrowUp, NONE);
    assert_eq!(r.cur(0), "a.txt");
}

/// A file on a server shows in the quick view once it has come; only its beginning is fetched.
#[test]
fn the_quick_view_of_a_server() {
    let big = "0123456789abcde\n".repeat(200_000);
    let (port, _fs) = ftp::fake_server(&[("/small.txt", "from the server".as_bytes()), ("/big.txt", big.as_bytes())]);
    let mut r = Rig::plain("view-ftp", &[("a.txt", "")]);
    r.key(Key::N, CTRL);
    r.fill(0, &format!("127.0.0.1:{port}"));
    r.key(Key::Enter, NONE);
    r.wait();
    until(&mut r, |r| r.app.panels[0].remote.is_some());
    r.on("small.txt");
    r.key(Key::Q, CTRL);
    let lines = |r: &Rig| r.app.qcache.as_ref().map(|q| q.v.lines()).unwrap_or_default();
    until(&mut r, |r| lines(r) == ["from the server"]);
    r.on("big.txt");
    until(&mut r, |r| lines(r).len() > 1000);
    assert!(lines(&r).len() < 100_000 && lines(&r).last().unwrap() == "[...]");
    r.key(Key::Q, CTRL);
    r.menu("Netz", "FTP Verbindung trennen");
}

/// The windows the system would show, as the tests see them: what goes in, and what came out last.
#[derive(Default)]
struct Screen {
    events: Vec<(usize, Event)>,
    open: Vec<(ViewportId, String)>,
    closes: Option<ViewportId>,
}

/// Every file gets a window of its own; the panels go on working beside them.
#[test]
fn windows_of_the_viewer() {
    let screen = Rc::new(RefCell::new(Screen::default()));
    let s = screen.clone();
    egui::Context::set_immediate_viewport_renderer(move |ctx, mut vp| {
        let id = vp.ids.this;
        let at = {
            let mut s = s.borrow_mut();
            s.open.push((id, vp.builder.title.clone().unwrap_or_default()));
            s.open.len() - 1
        };
        let (mine, closes) = {
            let mut s = s.borrow_mut();
            let (mine, rest) = std::mem::take(&mut s.events).into_iter().partition(|e: &(usize, Event)| e.0 == at);
            s.events = rest;
            (mine, s.closes == Some(id))
        };
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(700.0, 500.0));
        let mut info = egui::ViewportInfo { outer_rect: Some(rect.translate(vec2(40.0, 50.0))), ..Default::default() };
        if closes {
            info.events.push(egui::ViewportEvent::Close);
        }
        let mut input = egui::RawInput {
            viewport_id: id,
            screen_rect: Some(rect),
            events: mine.into_iter().map(|e: (usize, Event)| e.1).collect(),
            focused: true,
            ..Default::default()
        };
        input.viewports.insert(id, info);
        let mut out = ctx.run_ui(input, |ui| (vp.viewport_ui_cb)(ui));
        out.textures_delta.clear();
    });
    let mut r = Rig::plain("view-win", &[("a.txt", "eins zwei"), ("b.txt", "beta"), ("c.txt", "")]);
    r.ctx.set_embed_viewports(false);
    r.settle();
    let frame = |r: &mut Rig, events: Vec<(usize, Event)>| {
        screen.borrow_mut().events = events;
        for _ in 0..3 {
            screen.borrow_mut().open.clear();
            r.run(vec![], NONE);
        }
        screen.borrow().open.iter().map(|o| o.1.clone()).collect::<Vec<_>>()
    };
    let key = |key| Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: NONE };

    r.on("a.txt");
    r.run(vec![key(Key::F3)], NONE);
    assert_eq!(frame(&mut r, vec![]), ["a.txt – Twin Panel"]);
    assert!(r.calm(), "the panels stay free");
    // the keys go on to the panel, and a second file gets a second window
    r.on("b.txt");
    r.run(vec![key(Key::F3)], NONE);
    assert_eq!(frame(&mut r, vec![]), ["a.txt – Twin Panel", "b.txt – Twin Panel"]);
    r.key(Key::ArrowDown, NONE);
    assert_eq!(r.cur(0), "c.txt");
    // each window takes its own keys
    assert_eq!(frame(&mut r, vec![(1, key(Key::N))]), ["a.txt – Twin Panel", "c.txt – Twin Panel"]);
    assert_eq!(frame(&mut r, vec![(1, key(Key::Escape))]), ["a.txt – Twin Panel"]);
    assert_eq!(r.app.set.free("view.pos"), "40,50,700,500");
    // the button of the window closes it too
    let id = screen.borrow().open[0].0;
    screen.borrow_mut().closes = Some(id);
    assert_eq!(frame(&mut r, vec![]), Vec::<String>::new());

    // the settings can keep it inside the main window
    r.app.set.set_free("view.window", "0");
    r.on("a.txt");
    r.key(Key::F3, NONE);
    assert!(matches!(r.app.dlg, Dlg::View(..)));
    r.key(Key::Escape, NONE);
    assert!(r.calm());
}

/// Marked text is offered to the printer, and RTF shows without its control words.
#[test]
fn rtf_and_what_can_be_done_with_marked_text() {
    let mut r = Rig::plain("view-rtf", &[("a.rtf", r"{\rtf1\ansi Eins {\b zwei}\par drei}")]);
    r.on("a.rtf");
    r.key(Key::F3, NONE);
    assert_eq!(shown(&r).lines(), ["Eins zwei", "drei"]);
    assert!(r.sees(Role::Label, "Eins zwei"));
    r.click(Role::MenuItem, "Datei", 0);
    assert!(r.greyed("Markierten Text drucken..."));
    r.key(Key::Escape, NONE);
    r.key(Key::A, CTRL);
    r.click(Role::MenuItem, "Datei", 0);
    assert!(!r.greyed("Markierten Text drucken..."));
}
