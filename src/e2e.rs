//! Plays the whole program through without a window: keys, the mouse, clicks on controls and
//! dialogs go in; the panels' state and the files on disk are the proof.
//! Not played: everything that starts another program (editor, opening a file, shell window,
//! command lines other than cd).
use super::*;
use egui::accesskit::{Action, ActionData, ActionRequest, Node, NodeId, TreeId};
use egui::{Event, Modifiers as M, PointerButton, Role};
use std::path::MAIN_SEPARATOR as SEP;

pub const NONE: M = M::NONE;
pub const CTRL: M = M::CTRL;
pub const ALT: M = M::ALT;
pub const SHIFT: M = M::SHIFT;

/// One test at a time on the memory drive: some of them fill it.
#[cfg(target_os = "linux")]
pub static SHM: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub struct Rig {
    pub ctx: egui::Context,
    pub frame: eframe::Frame,
    pub app: App,
    pub base: PathBuf,
    /// of the window
    pub size: egui::Vec2,
    pub nodes: Vec<(NodeId, Node)>,
    /// texts the program put on the clipboard
    pub copied: Vec<String>,
    /// the program asked for its window to close
    pub closed: bool,
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

impl Rig {
    /// A fresh folder below the temp folder holding `files` ("x/" = folder, else the text is
    /// the content); both panels show it.
    pub fn new(name: &str, files: &[(&str, &str)]) -> Rig {
        let base = std::env::temp_dir().join(format!("twin-panel-e2e-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        // picture mode keeps the person's saved settings out; the frame count starts past the picture
        let mut app = App::new(Some(base.join("unused.png")));
        app.frames = 1000;
        let mut r = Rig::with(app, base);
        for (rel, content) in files {
            let p = r.p(rel);
            if rel.ends_with('/') {
                std::fs::create_dir_all(&p).unwrap();
            } else {
                std::fs::create_dir_all(p.parent().unwrap()).unwrap();
                std::fs::write(&p, content).unwrap();
            }
        }
        r.app.reload();
        r.settle();
        r
    }

    pub fn with(mut app: App, base: PathBuf) -> Rig {
        let ctx = egui::Context::default();
        setup(&ctx);
        ctx.enable_accesskit();
        app.goto(0, base.clone(), None, None);
        app.goto(1, base.clone(), None, None);
        app.x.update.begun = true; // no look for updates on the web, its answer would change the settings mid-test
        let mut r = Rig {
            ctx,
            frame: eframe::Frame::_new_kittest(),
            app,
            base,
            size: vec2(1084.0, 761.0),
            nodes: vec![],
            copied: vec![],
            closed: false,
        };
        r.settle();
        r
    }

    pub fn p(&self, rel: &str) -> PathBuf {
        rel.split('/').filter(|c| !c.is_empty()).fold(self.base.clone(), |p, c| p.join(c))
    }

    pub fn run(&mut self, mut events: Vec<Event>, modifiers: M) {
        events.insert(0, Event::ModifiersChanged(modifiers));
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
            events,
            focused: true,
            ..Default::default()
        };
        let (app, frame) = (&mut self.app, &mut self.frame);
        let mut out = self.ctx.run_ui(input, |ui| eframe::App::ui(app, ui, frame));
        out.textures_delta.clear();
        self.closed |=
            out.viewport_output.values().flat_map(|v| &v.commands).any(|c| matches!(c, egui::ViewportCommand::Close));
        let platform = out.platform_output;
        for c in platform.commands {
            if let egui::OutputCommand::CopyText(s) = c {
                self.copied.push(s);
            }
        }
        self.nodes = platform.accesskit_update.unwrap().nodes;
    }

    pub fn settle(&mut self) {
        for _ in 0..6 {
            self.run(vec![], NONE);
        }
        // a job works in a thread: what a click started is done or asks; one with a speed limit is to be seen at work
        let (t, mut worked) = (Instant::now(), false);
        let works = |j: &fsops::Job| j.ask.is_none() && !j.paused && j.conf.rate == 0;
        while self.app.job.as_ref().is_some_and(works) && t.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(1));
            self.run(vec![], NONE);
            worked = true;
        }
        for _ in 0..6 * worked as usize {
            self.run(vec![], NONE);
        }
    }

    pub fn key(&mut self, key: Key, modifiers: M) {
        let ev = |pressed| Event::Key { key, physical_key: None, pressed, repeat: false, modifiers };
        self.run(vec![ev(true)], modifiers);
        self.run(vec![ev(false)], NONE);
        self.settle();
    }

    /// Typed one character at a time.
    pub fn text(&mut self, s: &str) {
        for c in s.chars() {
            self.run(vec![Event::Text(c.to_string())], NONE);
        }
        self.settle();
    }

    /// Controls with this role and label that are not greyed out, top to bottom, then left to right.
    pub fn all(&self, role: Role, label: &str) -> Vec<(NodeId, Rect)> {
        let mut v: Vec<(NodeId, Rect)> = self
            .nodes
            .iter()
            .filter(|(_, n)| n.role() == role && !n.is_disabled() && same(n, label))
            .map(|(id, n)| {
                let b = n.bounds().unwrap_or_default();
                let rect = Rect::from_min_max(pos2(b.x0 as f32, b.y0 as f32), pos2(b.x1 as f32, b.y1 as f32));
                (*id, rect)
            })
            .collect();
        v.sort_by(|a, b| (a.1.top(), a.1.left()).partial_cmp(&(b.1.top(), b.1.left())).unwrap());
        v
    }

    pub fn find(&self, role: Role, label: &str, nth: usize) -> Option<(NodeId, Rect)> {
        self.all(role, label).get(nth).copied()
    }

    pub fn greyed(&self, label: &str) -> bool {
        self.nodes.iter().any(|(_, n)| n.is_disabled() && entry(n, label))
    }

    /// The labels of all controls with this role, top to bottom, then left to right.
    pub fn labels(&self, role: Role) -> Vec<&str> {
        let mut v: Vec<_> = self.nodes.iter().filter(|(_, n)| n.role() == role).collect();
        let at = |n: &Node| n.bounds().map_or((0.0, 0.0), |b| (b.y0, b.x0));
        v.sort_by(|a, b| at(&a.1).partial_cmp(&at(&b.1)).unwrap());
        v.into_iter().map(|(_, n)| words(n)).collect()
    }

    pub fn act(&mut self, id: NodeId, action: Action, data: Option<ActionData>) {
        let req = ActionRequest { action, target_tree: TreeId::ROOT, target_node: id, data };
        self.run(vec![Event::AccessKitActionRequest(req)], NONE);
        self.settle();
    }

    pub fn click(&mut self, role: Role, label: &str, nth: usize) {
        let Some((id, _)) = self.find(role, label, nth) else {
            panic!("no {role:?} {label:?} #{nth}; there are {:?}", self.labels(role));
        };
        self.act(id, Action::Click, None);
    }

    /// Opens a menu and picks the entry that came with it (a button bar button may carry the same words).
    pub fn menu(&mut self, title: &str, item: &str) {
        let ids = |r: &Rig| -> Vec<NodeId> {
            let all = r.nodes.iter();
            let hit = all.filter(|(_, n)| n.role() == Role::Button && !n.is_disabled() && entry(n, item));
            hit.map(|x| x.0).collect()
        };
        let before = ids(self);
        self.click(Role::MenuItem, title, 0);
        let Some(id) = ids(self).into_iter().find(|id| !before.contains(id)) else {
            panic!("no entry {item:?} in {title:?}; there are {:?}", self.labels(Role::Button));
        };
        self.act(id, Action::Click, None);
    }

    /// Replaces the text of the `nth` text field (the command line is the lowest one).
    pub fn fill(&mut self, nth: usize, s: &str) {
        let mut fields = self.all(Role::TextInput, "");
        // the search of the settings window is no field of the page
        fields.retain(|f| f.0 != conf::find_id().accesskit_id());
        fields.extend(self.all(Role::PasswordInput, ""));
        fields.sort_by(|a, b| (a.1.top(), a.1.left()).partial_cmp(&(b.1.top(), b.1.left())).unwrap());
        let (id, _) = *fields.get(nth).expect("a text field");
        self.act(id, Action::SetValue, Some(ActionData::Value(s.into())));
    }

    pub fn mouse(&mut self, pos: Pos2, button: PointerButton, times: usize) {
        // a pause first, or an earlier click would make this one a double or triple click
        for _ in 0..24 {
            self.run(vec![], NONE);
        }
        self.run(vec![Event::PointerMoved(pos)], NONE);
        for pressed in [true, false].repeat(times) {
            let ev = Event::PointerButton { pos, button, pressed, modifiers: NONE };
            self.run(vec![ev], NONE);
        }
        self.settle();
        self.run(vec![Event::PointerGone], NONE);
    }

    pub fn row(&self, name: &str, nth: usize) -> Pos2 {
        let Some((_, rect)) = self.find(Role::ListBoxOption, name, nth) else {
            panic!("no list row {name:?} #{nth}; there are {:?}", self.labels(Role::ListBoxOption));
        };
        rect.center()
    }

    pub fn go(&mut self, i: usize, rel: &str) {
        let dir = self.p(rel);
        self.app.goto(i, dir, None, None);
        self.settle();
    }

    /// Puts the active panel's cursor on a name (a set-up shortcut; the arrow keys have their own check).
    pub fn on(&mut self, name: &str) {
        let p = &mut self.app.panels[self.app.active];
        let at = p.entries.iter().position(|e| e.name == name);
        p.cursor = at.unwrap_or_else(|| panic!("{name} is not listed"));
    }

    pub fn names(&self, i: usize) -> Vec<&str> {
        let all = self.app.panels[i].entries.iter();
        all.map(|e| e.name.as_str()).collect()
    }

    pub fn marked(&self, i: usize) -> Vec<&str> {
        let all = self.app.panels[i].entries.iter();
        all.filter(|e| e.selected).map(|e| e.name.as_str()).collect()
    }

    pub fn cur(&self, i: usize) -> &str {
        &self.app.panels[i].cur().unwrap().name
    }

    pub fn dir(&self, i: usize) -> PathBuf {
        self.app.panels[i].dir.clone()
    }

    pub fn has(&self, rel: &str) -> bool {
        self.p(rel).exists()
    }

    pub fn read(&self, rel: &str) -> String {
        std::fs::read_to_string(self.p(rel)).unwrap_or_else(|e| format!("<{rel}: {e}>"))
    }

    /// Nothing is in front of the panels.
    pub fn calm(&self) -> bool {
        matches!(self.app.dlg, Dlg::None) && self.app.job.is_none() && self.app.busy.is_none()
    }

    /// Lets a tool that runs in a thread of its own, a copy or the background queue finish.
    pub fn wait(&mut self) {
        // some work only begins with the next frame
        self.run(vec![], NONE);
        let t = Instant::now();
        while self.app.busy.is_some() || self.app.job.is_some() || !self.app.bg.is_empty() {
            assert!(t.elapsed() < Duration::from_secs(20), "the work did not finish");
            std::thread::sleep(Duration::from_millis(5));
            self.run(vec![], NONE);
        }
        self.settle();
    }

    /// Lets a copy from or to a server run until it asks about a file that exists.
    pub fn asked(&mut self) {
        let t = Instant::now();
        while !self.app.ftp_asks() {
            assert!(t.elapsed() < Duration::from_secs(20), "the copy did not ask: {:?}", self.labels(Role::Label));
            std::thread::sleep(Duration::from_millis(5));
            self.run(vec![], NONE);
        }
        self.settle();
    }

    /// Marks exactly these names in the active panel (a set-up shortcut; Insert has its own check).
    pub fn mark(&mut self, names: &[&str]) {
        for e in &mut self.app.panels[self.app.active].entries {
            e.selected = names.contains(&e.name.as_str());
        }
        assert_eq!(self.marked(self.app.active).len(), names.len());
    }

    /// A rig ready for input after a layout pass.
    pub fn plain(name: &str, files: &[(&str, &str)]) -> Rig {
        let mut r = Rig::new(name, files);
        r.settle();
        r
    }

    /// The message that is showing; Enter closes it.
    pub fn said(&mut self) -> (String, String) {
        let (title, text) = self.info();
        let said = (title.to_string(), text.to_string());
        self.key(Key::Enter, NONE);
        assert!(self.calm());
        said
    }

    /// A control with this role and label is there and not greyed out.
    pub fn sees(&self, role: Role, label: &str) -> bool {
        self.find(role, label, 0).is_some()
    }

    /// Lets the background queue run until its first copy asks about a file that exists.
    pub fn queue_asks(&mut self) {
        for _ in 0..400 {
            if self.app.bg.first().is_some_and(|j| j.ask.is_some()) {
                return self.settle();
            }
            // what comes before it may be no copy: that takes its time beside the frames
            std::thread::sleep(Duration::from_millis(5));
            self.run(vec![], NONE);
        }
        panic!("the queue did not ask");
    }

    pub fn popup(&self) -> bool {
        egui::Popup::is_any_open(&self.ctx)
    }

    pub fn info(&self) -> (&str, &str) {
        match &self.app.dlg {
            Dlg::Info { title, text } => (title, text),
            _ => panic!("no message is showing"),
        }
    }

    pub fn input(&self) -> &str {
        match &self.app.dlg {
            Dlg::Input { text, .. } => text,
            Dlg::Tool(t) if (t.as_ref() as &dyn std::any::Any).is::<find::Group>() => {
                &(t.as_ref() as &dyn std::any::Any).downcast_ref::<find::Group>().unwrap().pat
            }
            other => copydlg::target_of(other).unwrap_or_else(|| panic!("no input dialog is showing")),
        }
    }

    /// One setting, as if picked in the settings window and applied (a set-up shortcut; the window has its own check).
    pub fn set(&mut self, k: &str, v: &str) {
        self.app.set.set(k, v);
        assert_eq!(self.app.set.get(k), v, "{k} is not a setting");
        self.app.opts_changed();
        self.app.reload_keep();
        self.settle();
    }
}

/// What a control says: its label; a plain text carries its words as the value.
fn words(n: &Node) -> &str {
    let plain = n.role() == Role::Label;
    let text = n.label().or(n.value().filter(|_| plain)).unwrap_or("").trim();
    text.strip_prefix("✔ ").unwrap_or(text)
}

fn same(n: &Node, label: &str) -> bool {
    words(n) == label.trim()
}

/// A menu entry: its words, then the key that does the same.
fn entry(n: &Node, item: &str) -> bool {
    let have = words(n);
    have == item || have.starts_with(&format!("{item} "))
}

fn pair(a: &str, b: &str) -> (String, String) {
    (a.into(), b.into())
}

fn age(p: &Path, secs: u64) {
    let t = std::time::UNIX_EPOCH + Duration::from_secs(1_600_000_000 + secs);
    let f = std::fs::File::options().write(true).open(p).unwrap();
    f.set_modified(t).unwrap();
}

#[test]
fn a_dialog_bigger_than_the_window_can_be_used_whole() {
    let mut r = Rig::plain("smallwin", &[("a.txt", "a"), ("b.txt", "b")]);
    r.size = vec2(640.0, 360.0);
    for open in [Cmd::Diff, Cmd::Sync] {
        r.app.todo.push(open);
        // the list of the second one takes some frames to its full height
        (0..8).for_each(|_| r.settle());
        assert!(!r.calm());
        let (_, close) = r.find(Role::Button, "Schließen", 0).unwrap();
        // where the layer of the dialog draws it
        let layer = r.ctx.memory(|m| m.top_modal_layer()).unwrap();
        let close = r.ctx.layer_transform_to_global(layer).unwrap() * close;
        assert!(Rect::from_min_size(Pos2::ZERO, r.size).contains_rect(close), "{close:?}");
        r.mouse(close.center(), PointerButton::Primary, 1);
        assert!(r.calm());
    }
}

/// Deterministic data and warm frames keep disk and window creation out of these timings.
/// Run alone with cargo test --release large_folder_timing -- --ignored --nocapture.
#[test]
#[ignore = "local timing, not a pass/fail performance threshold"]
fn large_folder_timing() {
    let mut r = Rig::plain("timing", &[]);
    r.app.x.watch_off = true;
    let entries: Vec<Entry> = (0..50_000usize)
        .map(|i| {
            let n = (i * 13_337) % 50_000;
            Entry {
                name: format!("Photo-{n:05}-version{}.{}", i % 31, ["jpg", "png", "txt"][n % 3]),
                is_dir: i % 19 == 0,
                selected: i % 47 == 0,
                size: n as u64,
                order: i,
                ..Default::default()
            }
        })
        .collect();
    for p in &mut r.app.panels {
        p.entries = entries.clone().into();
    }
    let mut median = |label: &str, mut work: Box<dyn FnMut(&mut Rig) -> Duration + '_>| {
        let mut times: Vec<_> = (0..5).map(|_| work(&mut r)).collect();
        times.sort();
        println!("{label}: {:?}", times[2]);
    };
    median(
        "name sort",
        Box::new(|r| {
            let p = &mut r.app.panels[0];
            p.entries = entries.clone().into();
            p.sort = (0, false);
            let start = Instant::now();
            p.resort(None);
            std::hint::black_box(&p.entries);
            start.elapsed()
        }),
    );
    median(
        "filter",
        Box::new(|_| {
            let pattern = std::hint::black_box("*.jpg;*.png | *7.png");
            let start = Instant::now();
            let hits = entries.iter().filter(|e| mech::wild(pattern, &e.name)).count();
            std::hint::black_box(hits);
            start.elapsed()
        }),
    );
    for (mode, label) in [(0, "details frame"), (1, "brief frame")] {
        median(
            label,
            Box::new(|r| {
                for p in &mut r.app.panels {
                    p.mode = mode;
                }
                r.settle();
                let start = Instant::now();
                for i in 0..40 {
                    r.app.panels[0].top = i * 19;
                    r.run(vec![], NONE);
                }
                start.elapsed() / 40
            }),
        );
    }
}

#[test]
fn navigation() {
    let mut r = Rig::new("nav", &[("sub/deep/", ""), ("sub/x.txt", "x"), ("a.txt", "a"), ("b.txt", "b")]);
    let base = r.base.clone();
    let sub = base.join("sub");
    assert_eq!(r.names(0), ["..", "sub", "a.txt", "b.txt"]);

    assert!(r.calm());
    assert!(r.sees(Role::Button, "Programm-Information"));

    r.key(Key::ArrowDown, NONE);
    r.key(Key::Enter, NONE);
    assert_eq!(r.dir(0), sub);
    assert_eq!(r.names(0), ["..", "deep", "x.txt"]);
    r.key(Key::Backspace, NONE);
    assert_eq!((r.dir(0), r.cur(0)), (base.clone(), "sub"));
    r.key(Key::PageDown, CTRL);
    assert_eq!(r.dir(0), sub);
    r.key(Key::Enter, NONE); // on the parent row
    assert_eq!((r.dir(0), r.cur(0)), (base.clone(), "sub"));
    r.key(Key::PageDown, CTRL);
    r.key(Key::PageUp, CTRL);
    assert_eq!(r.dir(0), base);
    r.key(Key::ArrowLeft, ALT);
    assert_eq!(r.dir(0), sub);
    r.key(Key::ArrowRight, ALT);
    assert_eq!(r.dir(0), base);
    r.key(Key::ArrowRight, ALT); // nothing newer
    assert_eq!(r.dir(0), base);

    r.key(Key::End, NONE);
    assert_eq!(r.cur(0), "b.txt");
    r.key(Key::ArrowDown, NONE);
    assert_eq!(r.cur(0), "b.txt");
    r.key(Key::Home, NONE);
    assert_eq!(r.cur(0), "..");
    r.key(Key::PageDown, NONE);
    assert_eq!(r.cur(0), "b.txt");
    r.key(Key::PageUp, NONE);
    r.key(Key::ArrowUp, NONE);
    assert_eq!(r.cur(0), "..");

    // drive root: no parent row there
    let root = base.ancestors().last().unwrap().to_path_buf();
    r.key(Key::Backslash, CTRL);
    assert_eq!(r.dir(0), root);
    assert!(!r.names(0).contains(&".."));
    r.key(Key::Backspace, NONE);
    assert_eq!(r.dir(0), root);
    r.key(Key::ArrowLeft, ALT);
    assert_eq!(r.dir(0), base);

    // the two small buttons of each panel; using the right one's makes the right panel active
    r.go(1, "sub");
    r.click(Role::Button, "..", 1);
    assert_eq!((r.app.active, r.dir(1)), (1, base.clone()));
    r.click(Role::Button, if cfg!(windows) { "\\" } else { "/" }, 0);
    assert_eq!((r.app.active, r.dir(0)), (0, root.clone()));

    // folder history
    r.click(Role::Button, "Verlauf", 0);
    assert!(r.popup());
    r.click(Role::Button, &sub.display().to_string(), 0);
    assert_eq!(r.dir(0), sub);
    assert!(!r.popup());

    // a click on the path line asks for a folder
    let line = |r: &Rig| format!("{}{SEP}*.*", r.app.panels[0].shown());
    r.click(Role::Label, &line(&r), 0);
    assert!(matches!(r.app.dlg, Dlg::Input { ask: Ask::Cd, .. }));
    r.fill(0, &base.display().to_string());
    r.key(Key::Enter, NONE);
    assert_eq!(r.dir(0), base);
    r.click(Role::Label, &line(&r), 0);
    r.fill(0, &base.join("is-not-there").display().to_string());
    r.key(Key::Enter, NONE);
    assert_eq!(r.info().0, "Fehler");
    r.key(Key::Enter, NONE);
    assert!(r.calm());
    assert_eq!(r.dir(0), base);

    // drive lists
    r.key(Key::F1, ALT);
    assert!(r.popup());
    r.key(Key::Escape, NONE);
    assert!(!r.popup());
    let was = r.dir(1);
    let head = format!("[-{}-]", drive_name(&root));
    let pick = |r: &mut Rig| {
        // the drive's name and size stand behind its letter once they are known
        let row = r.labels(Role::Button).into_iter().find(|l| l.starts_with(&head)).unwrap().to_string();
        r.click(Role::Button, &row, 0);
    };
    r.key(Key::F2, ALT);
    pick(&mut r);
    if cfg!(windows) {
        assert_eq!(r.dir(1), was); // the folder last seen on that drive
    }
    r.set("operation.beim_laufwerkswechsel_immer", "1");
    r.key(Key::F2, ALT);
    pick(&mut r);
    assert_eq!(r.dir(1), root);
}

#[test]
fn sorting() {
    let mut r = Rig::new("sort", &[("a.zzz", "0123456789"), ("b.txt", "012"), ("c.aaa", "0"), ("d/", ""), ("e/", "")]);
    age(&r.p("a.zzz"), 0);
    age(&r.p("c.aaa"), 100);
    age(&r.p("b.txt"), 200);
    r.key(Key::F2, NONE);
    let files = |r: &Rig, i: usize| r.names(i)[3..].join(" ");
    let sort = |r: &Rig, i: usize| r.app.panels[i].sort;
    assert_eq!(r.names(0)[..3], ["..", "d", "e"]);
    assert_eq!(files(&r, 0), "a.zzz b.txt c.aaa");

    r.on("b.txt");
    r.key(Key::F3, CTRL); // by name once more: the other way round
    assert_eq!((sort(&r, 0), files(&r, 0)), ((0, true), "c.aaa b.txt a.zzz".into()));
    assert_eq!(r.names(0)[..3], ["..", "d", "e"]); // folders stay A-Z
    assert_eq!(r.cur(0), "b.txt"); // the cursor stays on its file
    r.key(Key::F4, CTRL);
    assert_eq!((sort(&r, 0), files(&r, 0)), ((1, false), "c.aaa b.txt a.zzz".into()));
    r.key(Key::F4, CTRL);
    assert_eq!((sort(&r, 0), files(&r, 0)), ((1, true), "a.zzz b.txt c.aaa".into()));
    r.key(Key::F6, CTRL); // size starts with the biggest
    assert_eq!((sort(&r, 0), files(&r, 0)), ((2, true), "a.zzz b.txt c.aaa".into()));
    r.key(Key::F6, CTRL);
    assert_eq!((sort(&r, 0), files(&r, 0)), ((2, false), "c.aaa b.txt a.zzz".into()));
    r.key(Key::F5, CTRL); // date starts with the newest
    assert_eq!((sort(&r, 0), files(&r, 0)), ((3, true), "b.txt c.aaa a.zzz".into()));
    r.key(Key::F7, CTRL);
    assert_eq!(sort(&r, 0).0, 4);

    r.click(Role::ColumnHeader, "Name", 0);
    assert_eq!((sort(&r, 0), files(&r, 0)), ((0, false), "a.zzz b.txt c.aaa".into()));
    r.click(Role::ColumnHeader, "Erw.", 0);
    assert_eq!(sort(&r, 0), (1, false));
    r.click(Role::ColumnHeader, "Datum", 0);
    assert_eq!(sort(&r, 0), (3, true));
    r.click(Role::ColumnHeader, "Attr.", 0); // no order by attributes
    assert_eq!(sort(&r, 0), (3, true));
    r.click(Role::ColumnHeader, "Größe", 1); // the right panel's header
    assert_eq!((r.app.active, sort(&r, 1), sort(&r, 0)), (1, (2, true), (3, true)));

    r.menu("Ansicht", "Absteigend sortiert");
    assert_eq!((sort(&r, 1), files(&r, 1)), ((2, false), "c.aaa b.txt a.zzz".into()));
    r.menu("Ansicht", "Nach Erweiterung");
    assert_eq!(sort(&r, 1), (1, false));
    r.menu("Ansicht", "Nach Datum/Zeit");
    assert_eq!(sort(&r, 1), (3, true));
    r.menu("Ansicht", "Nach Größe");
    assert_eq!(sort(&r, 1), (2, true));
    r.menu("Ansicht", "Unsortiert");
    assert_eq!(sort(&r, 1).0, 4);
    r.menu("Ansicht", "Nach Namen");
    assert_eq!(sort(&r, 1), (0, false));

    // Escape closes an open menu
    r.click(Role::MenuItem, "Dateien", 0);
    assert!(r.popup());
    assert!(!r.greyed("Teste Archiv(e)..."));
    r.key(Key::Escape, NONE);
    assert!(!r.popup());
}

#[test]
fn nothing_is_greyed_out() {
    let mut r = Rig::plain("live", &[("f.txt", "x")]);
    let off = |r: &Rig| -> Vec<String> {
        let dead = r.nodes.iter().filter(|(_, n)| n.is_disabled());
        dead.map(|(_, n)| words(n).to_string()).collect()
    };
    assert_eq!(off(&r), Vec::<String>::new()); // the button bar
    let menus = ["Dateien", "Markieren", "Befehle", "Netz", "Ansicht", "Tabs", "Konfigurieren", "Starter", "Hilfe"];
    for title in menus {
        r.click(Role::MenuItem, title, 0);
        assert!(r.popup(), "{title}");
        assert_eq!(off(&r), Vec::<String>::new(), "{title}");
        r.key(Key::Escape, NONE);
    }
}

#[test]
fn toolbar_presets_and_information_never_block_startup() {
    let mut r = Rig::new("panel_presets", &[("item", "content")]);
    r.key(Key::ArrowDown, NONE);
    assert_eq!(r.app.panels[0].cursor, 1);
    for (number, share) in [("1", 0.3), ("3", 0.7), ("2", 0.5)] {
        r.click(Role::Button, number, 0);
        assert_eq!(r.app.split(), share);
        assert!(r.calm());
    }
    r.click(Role::Button, "Programm-Information", 0);
    r.click(Role::Button, "Schließen", 0);
    assert_eq!(r.app.panels[0].cursor, 1);
    assert!(r.calm());
}

#[test]
fn selection() {
    let k = "x".repeat(1024);
    let (k2, k4) = (k.repeat(2), k.repeat(4));
    let mut r =
        Rig::new("sel", &[("a.txt", &k2), ("b.txt", &k), ("c.doc", "0123456789"), ("noext", "1"), ("d/in.bin", &k4)]);
    r.key(Key::Escape, NONE);
    let foot = |r: &Rig| mech::footer(&r.app.panels[0].entries, true, 1, &mech::Fmt::default(), true, None);
    assert_eq!(r.names(0), ["..", "d", "a.txt", "b.txt", "c.doc", "noext"]);
    assert_eq!(foot(&r), "0 k / 3 k in 0 / 4 Datei(en), 0 / 1 Verzeichnis(sen)");
    assert!(r.find(Role::Label, &foot(&r), 0).is_some(), "{:?}", r.labels(Role::Label));

    r.key(Key::ArrowDown, NONE);
    r.text(" "); // space marks a folder and counts what is in it
    r.wait();
    let d = &r.app.panels[0].entries[1];
    assert!(d.selected && d.sized && d.size == 4096);
    assert_eq!(foot(&r), "4 k / 3 k in 0 / 4 Datei(en), 1 / 1 Verzeichnis(sen)");
    assert!(r.find(Role::Label, &foot(&r), 0).is_some());
    r.key(Key::Insert, NONE); // unmarks and steps down
    assert_eq!((r.marked(0).len(), r.cur(0)), (0, "a.txt"));
    r.key(Key::Insert, NONE);
    r.key(Key::ArrowDown, SHIFT);
    assert_eq!((r.marked(0), r.cur(0)), (vec!["a.txt", "b.txt"], "c.doc"));
    assert_eq!(foot(&r), "3 k / 3 k in 2 / 4 Datei(en), 0 / 1 Verzeichnis(sen)");
    r.key(Key::ArrowUp, SHIFT);
    assert_eq!((r.marked(0), r.cur(0)), (vec!["a.txt", "b.txt", "c.doc"], "b.txt"));

    r.key(Key::Minus, CTRL);
    assert!(r.marked(0).is_empty());
    r.key(Key::A, CTRL);
    assert_eq!(r.marked(0), ["d", "a.txt", "b.txt", "c.doc", "noext"]); // never the parent row
    r.text("*");
    assert!(r.marked(0).is_empty());
    r.key(Key::Plus, CTRL);
    assert_eq!(r.marked(0).len(), 5);

    r.text("-");
    assert_eq!(r.input(), "*.*");
    r.text("*.txt"); // the suggestion is marked, typing replaces it
    assert_eq!(r.input(), "*.txt");
    r.key(Key::Enter, NONE);
    assert_eq!(r.marked(0), ["d", "c.doc", "noext"]);
    r.text("+");
    assert_eq!(r.input(), "*.txt"); // the last pattern comes back
    r.fill(0, "*.xyz");
    r.key(Key::Enter, NONE);
    assert_eq!(r.info().1, "Keine Dateien gefunden!");
    r.key(Key::Enter, NONE);
    assert!(r.calm());
    r.key(Key::Minus, CTRL);
    r.text("+");
    r.fill(0, "*.* | *.txt");
    r.key(Key::Enter, NONE);
    assert_eq!(r.marked(0), ["d", "c.doc", "noext"]);

    // Alt with Num +: same extension; the "+" that Windows sends along opens nothing
    r.key(Key::Minus, CTRL);
    r.on("c.doc");
    let plus = Event::Key { key: Key::Plus, physical_key: None, pressed: true, repeat: false, modifiers: ALT };
    r.run(vec![plus, Event::Text("+".into())], ALT);
    r.settle();
    assert!(r.calm());
    assert_eq!(r.marked(0), ["c.doc"]);
    r.key(Key::Minus, CTRL);
    r.on("noext");
    r.key(Key::Plus, ALT);
    assert_eq!(r.marked(0), ["d", "noext"]);

    r.menu("Markieren", "Auswahl umkehren");
    assert_eq!(r.marked(0), ["a.txt", "b.txt", "c.doc"]);
    r.menu("Markieren", "Keine Datei markieren");
    assert!(r.marked(0).is_empty());
    r.menu("Markieren", "Alle Dateien markieren");
    assert_eq!(r.marked(0).len(), 5);
    r.menu("Markieren", "Gruppenauswahl rückgängig...");
    assert_eq!(r.input(), "*.* | *.txt");
    r.key(Key::Escape, NONE);
    assert!(r.calm());
    r.menu("Markieren", "Gruppe markieren...");
    r.click(Role::Button, "Abbrechen", 0);
    assert!(r.calm());
    r.on("c.doc");
    r.menu("Markieren", "Keine Datei markieren");
    r.menu("Markieren", "Alle Dateien mit gleicher Erweiterung markieren");
    assert_eq!(r.marked(0), ["c.doc"]);
    r.key(Key::Minus, CTRL);

    // mouse: right button marks, left button moves the cursor, a double click opens
    let (a, b, up) = (r.row("a.txt", 0), r.row("b.txt", 0), r.row("..", 0));
    r.mouse(b, PointerButton::Secondary, 1);
    assert_eq!((r.marked(0), r.cur(0)), (vec!["b.txt"], "b.txt"));
    r.mouse(up, PointerButton::Secondary, 1);
    assert_eq!((r.marked(0), r.cur(0)), (vec!["b.txt"], ".."));
    r.mouse(a, PointerButton::Primary, 1);
    assert_eq!((r.marked(0), r.cur(0)), (vec!["b.txt"], "a.txt"));
    let c = r.row("c.doc", 1);
    r.mouse(c, PointerButton::Primary, 1);
    assert_eq!((r.app.active, r.cur(1)), (1, "c.doc"));
    let d = r.row("d", 0);
    r.mouse(d, PointerButton::Primary, 2);
    assert_eq!((r.app.active, r.dir(0)), (0, r.p("d")));
}

#[test]
fn copy_move_rename_delete() {
    let mut r = Rig::new(
        "ops",
        &[
            ("a/one.txt", "hello"),
            ("a/two.txt", "world"),
            ("a/mv.txt", "move me"),
            ("a/dir/in.txt", "deep"),
            ("b/", ""),
        ],
    );
    r.key(Key::Escape, NONE);
    r.go(0, "a");
    r.go(1, "b");
    let to_b_one = format!("{}{SEP}one.txt", r.p("b").display());
    assert_eq!(r.names(0), ["..", "dir", "mv.txt", "one.txt", "two.txt"]);

    // F5: the dialog can be left again
    r.on("one.txt");
    r.key(Key::F5, NONE);
    assert_eq!(r.input(), to_b_one);
    r.click(Role::Button, "Abbrechen", 0);
    assert!(r.calm() && !r.has("b/one.txt"));
    r.key(Key::F5, NONE);
    r.key(Key::Escape, NONE);
    assert!(r.calm() && !r.has("b/one.txt"));
    // typing replaces the suggested target; a bare name stays in the same folder
    r.key(Key::F5, NONE);
    r.text("copy2.txt");
    assert_eq!(r.input(), "copy2.txt");
    r.key(Key::Enter, NONE);
    assert_eq!(r.read("a/copy2.txt"), "hello");
    assert_eq!(r.cur(0), "one.txt");
    // to the other panel, then the question when the file is there already
    r.key(Key::F5, NONE);
    r.click(Role::Button, "OK", 0);
    assert_eq!(r.read("b/one.txt"), "hello");
    assert!(r.names(1).contains(&"one.txt"));
    std::fs::write(r.p("a/one.txt"), "HELLO2").unwrap();
    r.key(Key::F5, NONE);
    r.key(Key::Enter, NONE);
    assert!(r.app.job.as_ref().is_some_and(|j| j.ask.is_some()));
    r.click(Role::Button, "Überspringen", 0);
    assert!(r.calm());
    assert_eq!(r.read("b/one.txt"), "hello");
    r.key(Key::F5, NONE);
    r.key(Key::Enter, NONE);
    r.click(Role::Button, "Abbrechen", 0);
    assert!(r.calm());
    assert_eq!(r.read("b/one.txt"), "hello");
    r.key(Key::F5, NONE);
    r.key(Key::Enter, NONE);
    r.click(Role::Button, "Überschreiben", 0);
    assert!(r.calm());
    assert_eq!(r.read("b/one.txt"), "HELLO2");
    // under a new name in another folder
    r.key(Key::F5, NONE);
    r.fill(0, &r.p("b/other.txt").display().to_string());
    r.key(Key::Enter, NONE);
    assert_eq!(r.read("b/other.txt"), "HELLO2");

    // several at once, folders with what is in them
    r.key(Key::A, CTRL);
    r.key(Key::F5, NONE);
    assert!(crate::copydlg::copy_of(&r.app.dlg)
        .is_some_and(|w| w.heading(r.app.de) == "Kopieren von 5 Datei(en)/Verzeichnis(sen) nach"));
    r.key(Key::Enter, NONE);
    r.click(Role::Button, "Alle überspringen", 0);
    assert!(r.calm());
    assert_eq!(r.read("b/one.txt"), "HELLO2");
    assert_eq!(r.read("b/dir/in.txt"), "deep");
    assert_eq!(r.read("b/two.txt"), "world");
    assert!(r.marked(0).is_empty());
    std::fs::write(r.p("a/one.txt"), "HELLO3").unwrap();
    r.key(Key::A, CTRL);
    r.key(Key::F5, NONE);
    r.key(Key::Enter, NONE);
    r.click(Role::Button, "Alle", 0);
    r.wait();
    assert!(r.calm(), "a window is open: {:?}", r.labels(Role::Label));
    assert_eq!(r.read("b/one.txt"), "HELLO3");

    // F6: move, and rename by giving a name
    std::fs::remove_file(r.p("b/mv.txt")).unwrap();
    r.key(Key::F2, NONE);
    r.on("mv.txt");
    r.key(Key::F6, NONE);
    assert_eq!(r.input(), format!("{}{SEP}mv.txt", r.p("b").display()));
    r.key(Key::Enter, NONE);
    assert!(!r.has("a/mv.txt"));
    assert_eq!(r.read("b/mv.txt"), "move me");
    r.key(Key::Tab, NONE);
    assert_eq!(r.app.active, 1);
    r.on("mv.txt");
    r.key(Key::F6, NONE);
    r.text("renamed.txt");
    r.key(Key::Enter, NONE);
    assert!(!r.has("b/mv.txt"));
    assert_eq!(r.read("b/renamed.txt"), "move me");
    assert_eq!(r.cur(1), "renamed.txt");
    r.key(Key::Tab, NONE);

    // Shift+F6: rename in the list; the whole name is marked, or the name without its extension
    r.on("copy2.txt");
    r.key(Key::F6, SHIFT);
    r.text("copy9.txt");
    r.key(Key::Enter, NONE);
    assert!(r.has("a/copy9.txt") && !r.has("a/copy2.txt"));
    std::fs::rename(r.p("a/copy9.txt"), r.p("a/copy2.txt")).unwrap();
    r.set("operation.beim_umbenennen_nur", "1");
    r.on("copy2.txt");
    r.key(Key::F6, SHIFT);
    assert_eq!(r.app.rename.as_ref().map(|x| x.0.as_str()), Some("copy2.txt"));
    r.text("inline");
    r.key(Key::Enter, NONE);
    assert!(r.has("a/inline.txt") && !r.has("a/copy2.txt"));
    assert_eq!(r.cur(0), "inline.txt");
    r.key(Key::F6, SHIFT); // a name that is taken: refused, nothing lost
    r.fill(0, "one.txt");
    r.key(Key::Enter, NONE);
    assert!(r.info().1.contains("existiert"));
    r.key(Key::Enter, NONE);
    assert_eq!((r.read("a/inline.txt"), r.read("a/one.txt")), ("hello".into(), "HELLO3".into()));
    r.key(Key::F6, SHIFT);
    r.text("zzz");
    r.key(Key::Escape, NONE);
    assert!(r.app.rename.is_none() && r.has("a/inline.txt") && !r.has("a/zzz.txt"));
    r.key(Key::F6, SHIFT); // only upper/lower case changes
    r.fill(0, "INLINE.TXT");
    r.key(Key::Enter, NONE);
    assert!(r.names(0).contains(&"INLINE.TXT"));
    r.on("..");
    r.key(Key::F6, SHIFT);
    assert!(r.app.rename.is_none());

    // F7: a folder inside a new folder
    r.key(Key::F7, NONE);
    r.text("n1/n2");
    r.key(Key::Enter, NONE);
    assert!(r.p("a/n1/n2").is_dir());
    assert_eq!(r.cur(0), "n1");

    // deleting
    r.on("dir");
    r.key(Key::F8, SHIFT);
    assert!(crate::copydlg::delete_of(&r.app.dlg)
        .is_some_and(|d| !d.1 && d.0 == "Soll das markierte Verzeichnis dir wirklich endgültig gelöscht werden?"));
    r.click(Role::Button, "Nein", 0);
    assert!(r.calm() && r.has("a/dir/in.txt"));
    r.key(Key::Delete, SHIFT);
    r.key(Key::Escape, NONE);
    assert!(r.calm() && r.has("a/dir/in.txt"));
    r.key(Key::Delete, SHIFT);
    r.click(Role::Button, "Ja", 0);
    // a folder that is not empty asks once more
    assert_eq!(r.app.job.as_ref().map(|j| j.why), Some(3));
    r.click(Role::Button, "Überspringen", 0);
    r.wait();
    assert!(r.calm() && r.has("a/dir/in.txt"));
    r.on("dir");
    r.key(Key::Delete, SHIFT);
    r.click(Role::Button, "Ja", 0);
    r.click(Role::Button, "Löschen", 0);
    r.wait();
    assert!(r.calm() && !r.has("a/dir"));
    r.set("diverses.loeschen_von_nicht", "0"); // switched off: no second question
    std::fs::create_dir_all(r.p("a/full/sub")).unwrap();
    r.app.reload();
    r.settle();
    r.on("full");
    r.key(Key::Delete, SHIFT);
    r.click(Role::Button, "Ja", 0);
    r.wait();
    assert!(r.calm() && !r.has("a/full"));
    r.set("diverses.loeschen_von_nicht", "1");
    r.on("..");
    r.key(Key::F8, NONE);
    assert_eq!(r.said().0, "Nichts markiert");
    r.on("two.txt"); // F8 without Shift: into the recycle bin
    r.key(Key::F8, NONE);
    assert!(crate::copydlg::delete_of(&r.app.dlg)
        .is_some_and(|d| d.1 && d.0 == "Soll die markierte Datei two.txt in den Papierkorb?"));
    r.key(Key::Enter, NONE);
    for _ in 0..50 {
        if r.calm() {
            break;
        }
        r.settle();
    }
    assert!(r.calm() && !r.has("a/two.txt"));

    // files through the clipboard
    r.key(Key::Tab, NONE);
    r.on("renamed.txt");
    r.run(vec![Event::Copy], NONE);
    r.settle();
    assert_eq!(r.copied.last().unwrap(), &r.p("b/renamed.txt").display().to_string());
    r.key(Key::Tab, NONE);
    r.run(vec![Event::Paste(r.copied.last().unwrap().clone())], NONE);
    r.settle();
    assert_eq!(r.read("a/renamed.txt"), "move me");
    assert!(r.has("b/renamed.txt"));
    r.on("renamed.txt");
    r.run(vec![Event::Cut], NONE);
    r.settle();
    r.key(Key::Backspace, NONE);
    assert_eq!(r.dir(0), r.base);
    r.run(vec![Event::Paste("unrelated text".into())], NONE);
    r.settle();
    assert!(r.has("a/renamed.txt") && !r.has("renamed.txt") && r.app.clip.is_none());
    r.go(0, "a");
    r.on("renamed.txt");
    r.run(vec![Event::Cut], NONE);
    r.key(Key::Backspace, NONE);
    r.run(vec![Event::Paste(r.copied.last().unwrap().clone())], NONE);
    r.settle();
    assert_eq!(r.read("renamed.txt"), "move me");
    assert!(!r.has("a/renamed.txt") && r.app.clip.is_none());

    // everything that is left, for good
    r.go(0, "a");
    assert_eq!(r.names(0), ["..", "n1", "INLINE.TXT", "one.txt"]);
    r.key(Key::A, CTRL);
    r.key(Key::Delete, SHIFT);
    assert!(crate::copydlg::delete_of(&r.app.dlg)
        .is_some_and(|d| d.0 == "Sollen die 3 markierten Dateien/Verzeichnisse wirklich endgültig gelöscht werden?"));
    r.key(Key::Enter, NONE);
    r.click(Role::Button, "Alle", 0); // n1 is not empty
    r.wait();
    assert_eq!(r.names(0), [".."]);
}

#[test]
fn archives() {
    let mut r = Rig::new("zip", &[("src/a.txt", "alpha"), ("src/d/inner.txt", "inner"), ("out/", ""), ("out2/", "")]);
    r.key(Key::Escape, NONE);
    r.go(0, "src");
    let text = |r: &Rig, rel: &str| r.p(rel).display().to_string();
    let zip_note = |r: &mut Rig| {
        assert_eq!(r.info().0, "ZIP");
        r.key(Key::Enter, NONE);
        assert!(r.calm());
    };

    // Alt+F5: the suggested name comes from the file, or from the folder when several are marked
    let packs = |r: &Rig, rel: &str| matches!(&r.app.dlg, Dlg::Pack(d) if d.target == format!("zip:{}", text(r, rel)));
    r.on("a.txt");
    r.key(Key::F5, ALT);
    assert!(packs(&r, "a.zip"));
    r.key(Key::Escape, NONE);
    r.key(Key::A, CTRL);
    r.key(Key::F5, ALT);
    assert!(packs(&r, "src.zip"));
    r.key(Key::Enter, NONE);
    r.wait();
    assert!(r.calm() && r.has("src.zip"));

    // Enter goes into the archive like into a folder
    r.key(Key::Tab, NONE);
    r.on("src.zip");
    r.key(Key::Enter, NONE);
    assert!(r.app.panels[1].zip.is_some());
    assert_eq!(r.names(1), ["..", "d", "a.txt"]);
    assert!(r.app.panels[1].shown().ends_with(&format!("src.zip{SEP}")));
    r.on("a.txt");
    r.key(Key::F3, NONE);
    assert!(matches!(&r.app.dlg, Dlg::View(v) if v.lines() == ["alpha"]));
    r.key(Key::Escape, NONE);
    assert!(r.calm());
    r.key(Key::Enter, NONE); // a file in an archive: open, unpack all, or view
    r.click(Role::Button, "Ansehen", 0);
    assert!(matches!(r.app.dlg, Dlg::View(..)));
    r.key(Key::Escape, NONE);
    assert!(r.calm());
    r.on("d");
    r.key(Key::Enter, NONE);
    assert_eq!(r.names(1), ["..", "inner.txt"]);
    r.key(Key::Backspace, NONE);
    assert_eq!((r.names(1), r.cur(1)), (vec!["..", "d", "a.txt"], "d"));

    // what does not work inside an archive says so; deleting asks first
    for m in [NONE, SHIFT] {
        r.key(Key::F8, m);
        assert!(
            matches!(&r.app.dlg, Dlg::Confirm { title, text, .. } if title == "Löschen" && text == "\"d\" aus dem Archiv löschen?")
        );
        r.key(Key::Escape, NONE);
        assert!(r.calm());
    }
    r.key(Key::L, CTRL);
    zip_note(&mut r);

    // copying out of the archive
    r.go(0, "out");
    r.on("a.txt");
    r.key(Key::F5, NONE);
    assert_eq!(r.input(), format!("{}{SEP}*.*", text(&r, "out")));
    r.key(Key::Enter, NONE);
    r.wait();
    assert_eq!(r.read("out/a.txt"), "alpha");
    r.on("d");
    r.key(Key::F9, ALT); // inside an archive, unpacking is copying out
    assert!(crate::copydlg::copy_of(&r.app.dlg).is_some());
    r.key(Key::Enter, NONE);
    r.wait();
    assert_eq!(r.read("out/d/inner.txt"), "inner");

    // towards an archive, copying and moving are packing
    r.key(Key::Tab, NONE);
    r.on("a.txt");
    for (key, mv) in [(Key::F5, false), (Key::F6, true)] {
        r.key(key, NONE);
        assert!(matches!(&r.app.dlg, Dlg::Pack(d) if d.mv == mv && d.inside.is_some()) && packs(&r, "src.zip"));
        r.key(Key::Escape, NONE);
    }
    r.key(Key::Tab, NONE);

    // the other panel can show the same archive; Backspace leaves it
    r.menu("Befehle", "Fenster angleichen");
    assert!(r.app.panels[0].zip.is_some());
    r.key(Key::Tab, NONE);
    r.key(Key::Backspace, NONE);
    assert!(r.app.panels[0].zip.is_none());
    assert_eq!((r.dir(0), r.cur(0)), (r.base.clone(), "src.zip"));
    r.key(Key::Tab, NONE);
    r.key(Key::Backspace, NONE);
    assert!(r.app.panels[1].zip.is_none());
    assert_eq!(r.cur(1), "src.zip");

    // Alt+F9 on the archive file unpacks all of it
    r.go(0, "out2");
    r.key(Key::F9, ALT);
    assert_eq!(r.input(), text(&r, "out2"));
    r.key(Key::Enter, NONE);
    r.wait();
    assert_eq!((r.read("out2/a.txt"), r.read("out2/d/inner.txt")), ("alpha".into(), "inner".into()));
    r.key(Key::F6, ALT);
    assert!(crate::copydlg::unpack_open(&r.app.dlg));
    r.key(Key::Escape, NONE);
    r.click(Role::Button, "Entpacken", 0);
    assert!(crate::copydlg::unpack_open(&r.app.dlg));
    r.key(Key::Escape, NONE);
    r.menu("Dateien", "Entpacken...");
    assert!(crate::copydlg::unpack_open(&r.app.dlg));
    r.key(Key::Escape, NONE);
    for nth in [0, 1] {
        r.click(Role::Button, "Packen", nth); // button bar, middle strip
        assert!(matches!(r.app.dlg, Dlg::Pack(..)));
        r.key(Key::Escape, NONE);
    }
    r.menu("Dateien", "Packen...");
    assert!(matches!(r.app.dlg, Dlg::Pack(..)));
    r.key(Key::Escape, NONE);
    r.on("out");
    r.key(Key::F9, ALT); // not an archive
    zip_note(&mut r);
}

#[test]
fn search_and_viewer() {
    let big = "0123456789abcde\n".repeat((VIEW_MAX / 16 + 1) as usize) + "the end";
    let mut r = Rig::new(
        "find",
        &[
            ("t.txt", "line1\n\tline2\n"),
            ("bin.dat", "\0\u{1}\u{2}ABC"),
            ("big.txt", &big),
            ("s/needle.txt", "has needle here"),
            ("s/other.txt", "nothing"),
        ],
    );
    r.key(Key::Escape, NONE);
    let found = |r: &mut Rig| {
        let done = |r: &mut Rig| form::state::<find::Find>(&mut r.app.dlg).expect("the search window").complete;
        for _ in 0..400 {
            if done(r) {
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
            r.settle();
        }
        assert!(done(r));
        r.settle();
        let base = r.base.clone();
        let f = form::state::<find::Find>(&mut r.app.dlg).unwrap();
        let mut v: Vec<String> = f
            .list
            .iter()
            .map(|h| h.path.strip_prefix(&base).unwrap().display().to_string().replace('\\', "/"))
            .collect();
        v.sort();
        v
    };

    r.key(Key::F7, ALT);
    assert!(form::state::<find::Find>(&mut r.app.dlg).is_some());
    r.text("*.txt");
    r.key(Key::Enter, NONE);
    assert_eq!(found(&mut r), ["big.txt", "s/needle.txt", "s/other.txt", "t.txt"]);
    r.click(Role::CheckBox, "Text suchen:", 0);
    r.fill(2, "needle"); // text inside the files
    r.click(Role::Button, "Suche starten", 0);
    assert_eq!(found(&mut r), ["s/needle.txt"]);
    // a click on a hit chooses it, "gehe zu" goes there
    let hit = r.p("s/needle.txt").display().to_string();
    r.click(Role::Button, &hit, 0);
    r.click(Role::Button, "gehe zu", 0);
    assert!(r.calm());
    assert_eq!((r.dir(0), r.cur(0)), (r.p("s"), "needle.txt"));
    r.key(Key::Backspace, NONE);
    r.click(Role::Button, "Suchen", 0); // button bar
    r.text("needle"); // a plain word finds the names that contain it
    r.key(Key::Enter, NONE);
    assert_eq!(found(&mut r), ["s/needle.txt"]);
    // F3 shows the files found; the window is back once the viewer closes
    r.key(Key::F3, NONE);
    assert!(matches!(r.app.dlg, Dlg::View(_)));
    r.key(Key::Escape, NONE);
    r.click(Role::Button, "Abbrechen", 0);
    assert!(r.calm());
    r.menu("Befehle", "Suchen...");
    assert!(form::state::<find::Find>(&mut r.app.dlg).is_some());
    r.key(Key::Escape, NONE);
    assert!(r.calm());

    // viewer: text, bytes, and the end of a long file
    let lines = |r: &Rig| match &r.app.dlg {
        Dlg::View(v) => v.lines(),
        _ => panic!("the viewer is not open"),
    };
    r.on("t.txt");
    r.key(Key::F3, NONE);
    assert_eq!(lines(&r), ["line1", "        line2"]);
    r.key(Key::Escape, NONE);
    assert!(r.calm());
    r.on("bin.dat");
    r.click(Role::Button, "F3 Anzeigen", 0);
    assert_eq!(lines(&r), ["...ABC"]);
    r.key(Key::Q, NONE);
    assert!(r.calm());
    r.on("big.txt");
    r.click(Role::Button, "Anzeigen", 0); // middle strip
    r.key(Key::End, NONE);
    assert_eq!(lines(&r).last().unwrap(), "the end");
    r.key(Key::Escape, NONE);
    r.on("s");
    r.key(Key::F3, NONE); // nothing to show for a folder
    assert!(r.calm());

    // properties and occupied space
    r.on("t.txt");
    r.key(Key::Enter, ALT);
    let (title, text) = r.info();
    assert_eq!(title, "Eigenschaften");
    assert!(text.starts_with("t.txt\n") && text.contains("\n13 Bytes\n"), "{text}");
    r.key(Key::Enter, NONE);
    assert!(r.calm());
    r.menu("Dateien", "Eigenschaften...");
    assert_eq!(r.info().0, "Eigenschaften");
    r.click(Role::Button, "OK", 0);
    assert!(r.calm());
    r.on("s");
    r.key(Key::L, CTRL);
    r.wait();
    let (title, text) = r.info();
    assert_eq!(title, "Speicherbedarf");
    assert!(text.contains("2 Datei(en)") && text.contains("22 Bytes"), "{text}");
    r.key(Key::Escape, NONE);
    assert!(r.calm());
    r.menu("Dateien", "Speicherbedarf ermitteln...");
    r.wait();
    assert_eq!(r.info().0, "Speicherbedarf");
}

/// One line of a megabyte must not stall the viewer.
#[test]
fn viewer_takes_a_very_long_line() {
    let long = "x".repeat(1 << 20);
    let mut r = Rig::new("longline", &[("long.txt", &long)]);
    r.key(Key::Escape, NONE);
    r.on("long.txt");
    let t = Instant::now();
    r.key(Key::F3, NONE);
    assert!(matches!(r.app.dlg, Dlg::View(..)));
    let per_frame = t.elapsed() / 8;
    // a debug build under the load of the other tests takes up to 0.3 s; a stall is many seconds
    assert!(per_frame < Duration::from_millis(600), "{per_frame:?} per frame");
}

#[test]
fn command_line() {
    let mut r = Rig::new("cmd", &[("sub/", ""), ("my dir/", ""), ("f.txt", "f"), ("sp ace.txt", "s")]);
    r.key(Key::Escape, NONE);
    let base = r.base.clone();

    // letters go to the command line; cd is done by the program itself
    r.text("cd sub");
    assert_eq!(r.app.cmdline, "cd sub");
    r.key(Key::Enter, NONE);
    assert_eq!((r.dir(0), r.app.cmdline.as_str()), (r.p("sub"), ""));
    r.text("cd..");
    r.key(Key::Enter, NONE);
    assert_eq!((r.dir(0), r.cur(0)), (base.clone(), "sub"));
    r.text("cd \"my dir\"");
    r.key(Key::Enter, NONE);
    assert_eq!(r.dir(0), r.p("my dir"));
    r.text("cd ..");
    r.key(Key::Enter, NONE);
    assert_eq!(r.dir(0), base);
    r.text("cd sub");
    r.key(Key::Enter, NONE);
    r.text("cd..");
    r.key(Key::Enter, NONE);
    // newest first, each command once
    assert_eq!(r.app.cmd_hist, ["cd..", "cd sub", "cd ..", "cd \"my dir\""]);

    r.on("f.txt");
    r.key(Key::Enter, CTRL);
    assert_eq!(r.app.cmdline, "f.txt ");
    r.key(Key::Y, CTRL);
    assert_eq!(r.app.cmdline, "");
    r.key(Key::Enter, CTRL | SHIFT);
    assert_eq!(r.app.cmdline, format!("{} ", base.join("f.txt").display()));
    r.key(Key::Escape, NONE);
    assert_eq!(r.app.cmdline, "");
    r.on("sp ace.txt");
    r.key(Key::Enter, CTRL);
    assert_eq!(r.app.cmdline, "\"sp ace.txt\" ");
    r.text("+ -*"); // these belong to the line once it has text
    assert_eq!(r.app.cmdline, "\"sp ace.txt\" + -*");
    assert!(r.calm() && r.marked(0).is_empty());
    r.key(Key::Escape, NONE);
    r.key(Key::P, CTRL);
    let shown = r.app.panels[0].shown();
    assert_eq!(r.app.cmdline, shown);
    r.key(Key::Backspace, NONE);
    assert_eq!(r.app.cmdline, shown[..shown.len() - 1]);
    r.key(Key::Escape, NONE);

    r.go(0, "sub");
    r.key(Key::E, CTRL); // the last command again
    assert_eq!(r.app.cmdline, "cd..");
    r.key(Key::Enter, NONE);
    assert_eq!(r.dir(0), base);
    r.go(0, "sub");
    r.key(Key::Backspace, NONE); // empty line: up one folder
    assert_eq!(r.dir(0), base);

    // the list of earlier commands
    r.click(Role::Button, "Liste öffnen", 2);
    assert!(r.popup());
    r.click(Role::Button, "cd sub", 0);
    assert!(!r.popup());
    assert_eq!(r.app.cmdline, "cd sub");
    r.key(Key::Enter, NONE);
    assert_eq!(r.dir(0), r.p("sub"));

    // clicked into, the line takes the typing itself
    let line = r.find(Role::TextInput, "", 0).unwrap().1.center();
    r.mouse(line, PointerButton::Primary, 1);
    assert_eq!(r.ctx.memory(|m| m.focused()), Some(cmd_id()));
    r.text("cd..");
    r.key(Key::Enter, NONE);
    assert_eq!((r.dir(0), r.app.cmdline.as_str()), (base.clone(), ""));
    r.mouse(line, PointerButton::Primary, 1);
    r.text("abc");
    assert_eq!(r.app.cmdline, "abc");
    r.key(Key::Escape, NONE);
    assert_eq!(r.app.cmdline, "");
    // and the keys are back with the list
    r.key(Key::Home, NONE);
    r.key(Key::ArrowDown, NONE);
    assert_eq!(r.app.panels[0].cursor, 1);
}

#[test]
fn windows_tools_and_language() {
    let mut r = Rig::new("misc", &[("x/", ""), ("y/", ""), ("gone/", ""), ("t.txt", "t"), (".hid", "h")]);
    if cfg!(windows) {
        let ok = std::process::Command::new("attrib").arg("+h").arg(r.p(".hid")).status();
        assert!(ok.unwrap().success());
    }
    let base = r.base.clone();

    assert!(r.calm());
    r.key(Key::F2, NONE);
    assert!(!r.names(0).contains(&".hid"));
    r.key(Key::ArrowDown, NONE);
    assert_eq!(r.app.panels[0].cursor, 1);
    assert!(r.calm());

    // exchange panels, same folder in both
    r.go(0, "x");
    r.go(1, "y");
    r.key(Key::U, CTRL);
    assert_eq!((r.dir(0), r.dir(1), r.app.active), (r.p("y"), r.p("x"), 1));
    r.menu("Befehle", "Fenster tauschen");
    assert_eq!((r.dir(0), r.dir(1), r.app.active), (r.p("x"), r.p("y"), 0));
    r.menu("Befehle", "Fenster angleichen");
    assert_eq!(r.dir(1), r.p("x"));

    // rereading picks up what changed outside the program
    std::fs::write(r.p("x/n1"), "").unwrap();
    r.key(Key::R, CTRL);
    assert_eq!(r.names(0), ["..", "n1"]);
    std::fs::write(r.p("x/n2"), "").unwrap();
    r.click(Role::Button, "Quelle neu einlesen", 0);
    assert_eq!(r.names(1), ["..", "n1", "n2"]);
    std::fs::write(r.p("x/n3"), "").unwrap();
    r.menu("Ansicht", "Quelle neu einlesen");
    assert_eq!(r.names(0), ["..", "n1", "n2", "n3"]);

    // back and forward
    r.click(Role::Button, "Zurück", 0);
    assert_eq!(r.dir(0), base);
    r.click(Role::Button, "Vorwärts", 0);
    assert_eq!(r.dir(0), r.p("x"));
    r.menu("Befehle", "Zurück");
    assert_eq!(r.dir(0), base);

    // the folder vanishes: the panel climbs to one that is there
    r.go(0, "gone");
    std::fs::remove_dir(r.p("gone")).unwrap();
    r.key(Key::F2, NONE);
    assert_eq!(r.dir(0), base);

    // hidden files
    r.menu("Ansicht", "Verstecktes zeigen");
    assert!(r.app.hidden && r.names(0).contains(&".hid"));
    r.menu("Ansicht", "Verstecktes zeigen");
    assert!(!r.app.hidden && !r.names(0).contains(&".hid"));

    // names to the clipboard
    r.on("t.txt");
    r.menu("Markieren", "Kopiere markierte Namen in Zwischenablage");
    assert_eq!(r.copied.last().unwrap(), "t.txt");
    r.click(Role::Button, "Namen mit Pfad kopieren", 0);
    assert_eq!(r.copied.last().unwrap(), &r.p("t.txt").display().to_string());
    r.key(Key::A, CTRL);
    r.menu("Markieren", "Kopiere Namen mit Pfad in Zwischenablage");
    assert_eq!(r.copied.last().unwrap().lines().count(), 3);
    r.click(Role::Button, "Auswahl umkehren", 0);
    assert!(r.marked(0).is_empty());

    // the buttons at the bottom and in the middle open the same dialogs as the keys
    for label in ["F5 Kopieren", "F6 Bewegen", "F7 Neuer Ordner", "F8 Löschen", "Kopieren", "Bewegen", "Neuer Ordner"]
    {
        r.on("t.txt");
        r.click(Role::Button, label, 0);
        assert!(!r.calm(), "{label}");
        r.key(Key::Escape, NONE);
        assert!(r.calm(), "{label}");
    }

    // a tip over a button does not take the keys away
    let tip = r.find(Role::Button, "Suchen", 0).unwrap().1.center();
    r.run(vec![Event::PointerMoved(tip)], NONE);
    for _ in 0..90 {
        r.run(vec![], NONE);
    }
    r.key(Key::Tab, NONE);
    assert_eq!(r.app.active, 1);
    r.key(Key::Tab, NONE);
    r.run(vec![Event::PointerGone], NONE);
    r.settle();

    // language
    r.menu("Konfigurieren", "Sprache: English");
    assert!(!r.app.de);
    assert!(r.find(Role::Button, "F5 Copy", 0).is_some());
    assert!(r.find(Role::MenuItem, "Files", 0).is_some());
    r.key(Key::F1, NONE);
    assert_eq!(r.info().0, "Keyboard");
    r.click(Role::Button, "OK", 0);
    r.menu("Configuration", "Language: Deutsch");
    assert!(r.app.de);
    r.menu("Hilfe", "Tastatur");
    assert_eq!(r.info().0, "Tastatur");
    r.key(Key::Enter, NONE);
    r.menu("Hilfe", "Über Twin Panel...");
    assert!(r.sees(Role::Button, "Andere Version …"));
    r.key(Key::Enter, NONE);
    assert!(r.calm());

    // Desktop folder
    if let Some(desk) = fsops::home().map(|h| h.join("Desktop")).filter(|d| d.is_dir()) {
        r.menu("Befehle", "Öffne Desktop-Verzeichnis");
        assert_eq!(r.dir(0), desk);
    }

    // leaving
    r.key(Key::F4, ALT);
    assert!(std::mem::take(&mut r.closed));
    r.click(Role::Button, "Alt+F4 Beenden", 0);
    assert!(std::mem::take(&mut r.closed));
    r.menu("Dateien", "Beenden");
    assert!(r.closed);
}

#[test]
fn history_keeps_current_folder_on_resize_or_failed_back() {
    let mut r = Rig::plain("histresize", &[("before/", ""), ("current/", ""), ("after/", "")]);
    for dir in ["before", "current", "after"] {
        r.go(0, dir);
    }
    r.key(Key::ArrowLeft, ALT);
    assert_eq!(r.dir(0), r.p("current"));
    std::fs::remove_dir(r.p("before")).unwrap();
    r.key(Key::ArrowLeft, ALT);
    assert_eq!(r.dir(0), r.p("current"));
    r.key(Key::Enter, NONE);
    let p = &r.app.panels[0];
    assert_eq!(p.hist[p.hist_pos], r.p("current"));
    r.set("verlauf.verlauf_max", "2");
    assert_eq!(r.app.panels[0].hist, [r.p("current"), r.p("after")]);
    r.key(Key::ArrowRight, ALT);
    assert_eq!(r.dir(0), r.p("after"));
    r.set("verlauf.verlauf_max", "0");
    assert_eq!(r.app.panels[0].hist, [r.p("after")]);
    r.go(0, "");
    assert_eq!(r.app.panels[0].hist, [r.base.clone()]);
}

#[test]
fn long_lists_scroll() {
    let names: Vec<String> = (0..60).map(|n| format!("f{n:02}.txt")).collect();
    let files: Vec<(&str, &str)> = names.iter().map(|n| (n.as_str(), "")).collect();
    let mut r = Rig::new("long", &files);
    r.key(Key::Escape, NONE);
    let rows = r.app.panels[0].rows;
    let last = 61 - rows; // highest first row: 60 files and the parent row
    let at = |r: &Rig| (r.app.panels[0].cursor, r.app.panels[0].top);
    assert_eq!(rows, 33);

    r.key(Key::PageDown, NONE);
    assert_eq!(at(&r), (rows - 1, 0));
    r.key(Key::PageDown, NONE);
    assert_eq!(at(&r), (60, last));
    r.key(Key::PageUp, NONE);
    assert_eq!(at(&r), (60 - (rows - 1), last));
    r.key(Key::Home, NONE);
    assert_eq!(at(&r), (0, 0));
    r.key(Key::End, NONE);
    assert_eq!(at(&r), (60, last));
    r.key(Key::Home, NONE);

    // stepping down keeps four more rows in view below the cursor (settings page "Bedienung")
    for _ in 0..rows - 4 {
        r.key(Key::ArrowDown, NONE);
    }
    assert_eq!(at(&r), (rows - 4, 1));
    r.key(Key::End, NONE);
    for _ in 0..rows - 4 {
        r.key(Key::ArrowUp, NONE);
    }
    assert_eq!(at(&r), (last + 3, last - 1));
    r.set("operation.extra_zeilen", "18");
    r.key(Key::Home, NONE);
    for _ in 0..rows - 1 {
        r.key(Key::ArrowDown, NONE);
    }
    assert_eq!(at(&r), (rows - 1, 0));
    r.set("operation.extra_zeilen", "4");
    r.set("operation.extra_zeilen_unterhalb", "0");
    r.key(Key::Home, NONE);
    for _ in 0..rows {
        r.key(Key::ArrowDown, NONE);
    }
    assert_eq!(at(&r), (rows, 1));
    r.set("operation.extra_zeilen_unterhalb", "1");
    r.key(Key::Home, NONE);

    // one notch of the wheel moves three rows
    let wheel = |r: &mut Rig, y: f32| {
        let ev = Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta: vec2(0.0, y),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: NONE,
        };
        r.run(vec![ev], NONE);
        for _ in 0..60 {
            r.run(vec![], NONE);
        }
    };
    let over = r.row("f10.txt", 0);
    r.run(vec![Event::PointerMoved(over)], NONE);
    wheel(&mut r, -1.0);
    assert_eq!(r.app.panels[0].top, 3);
    wheel(&mut r, -1.0);
    assert_eq!(r.app.panels[0].top, 6);
    wheel(&mut r, 1.0);
    wheel(&mut r, 1.0);
    assert_eq!(r.app.panels[0].top, 0);
    r.run(vec![Event::PointerGone], NONE);

    // scroll bar
    let bar = r.find(Role::ScrollBar, "", 0).unwrap().1;
    r.mouse(pos2(bar.center().x, bar.bottom() - 2.0), PointerButton::Primary, 1);
    assert_eq!(r.app.panels[0].top, last);
    r.mouse(pos2(bar.center().x, bar.top() + 2.0), PointerButton::Primary, 1);
    assert_eq!(r.app.panels[0].top, 0);
}

#[test]
fn attributes_archive_test_and_compare() {
    let mut r = Rig::plain(
        "ftools",
        &[
            ("l/one.txt", "same"),
            ("l/two.txt", "line a\nline b\n"),
            ("l/three.txt", "line a\nline c\n"),
            ("r/one.txt", "same"),
        ],
    );
    r.go(0, "l");
    r.go(1, "r");
    let locked = |r: &Rig| std::fs::metadata(r.p("l/one.txt")).unwrap().permissions().readonly();
    let date = |r: &Rig| {
        let mut all = r.app.panels[0].entries.iter();
        all.find(|e| e.name == "one.txt").unwrap().date.clone()
    };

    // attributes and date of one file: a box is grey (unchanged), one tick sets, one more clears
    r.on("one.txt");
    r.menu("Dateien", "Dateiattribute ändern...");
    assert!(r.sees(Role::Label, "– = unverändert, Haken = setzen, leer = entfernen"));
    // Linux has the write right of the owner instead of a read-only flag, and three fields for rights and owner
    let (flag, lock, first) =
        if cfg!(all(unix, not(target_os = "macos"))) { ("schreiben", 2, 3) } else { ("r  schreibgeschützt", 1, 0) };
    for _ in 0..lock {
        r.click(Role::CheckBox, flag, 0);
    }
    r.click(Role::CheckBox, "Datum/Zeit ändern:", 0);
    r.fill(first, "kein Datum");
    assert!(r.greyed("OK")); // not a date: nothing to confirm
    r.fill(first, "01.02.2020");
    r.fill(first + 1, "03:04:00");
    r.click(Role::Button, "OK", 0);
    r.wait();
    assert!(r.calm() && locked(&r));
    assert_eq!(date(&r), "01.02.2020 03:04");
    // Cancel changes nothing
    r.on("one.txt");
    r.menu("Dateien", "Dateiattribute ändern...");
    r.click(Role::CheckBox, flag, 0);
    r.click(Role::Button, "Abbrechen", 0);
    assert!(r.calm() && locked(&r));
    // writable again (a box is set by one click and cleared by two), the date stays
    r.menu("Dateien", "Dateiattribute ändern...");
    for _ in 0..3 - lock {
        r.click(Role::CheckBox, flag, 0);
    }
    r.click(Role::Button, "OK", 0);
    r.wait();
    assert!(r.calm() && !locked(&r));
    assert_eq!(date(&r), "01.02.2020 03:04");

    // testing an archive
    r.on("one.txt");
    r.key(Key::F9, ALT | SHIFT);
    assert_eq!(r.said().0, "ZIP"); // not an archive
    r.key(Key::F5, ALT);
    r.key(Key::Enter, NONE);
    r.wait();
    assert!(r.has("r/one.zip"));
    r.key(Key::Tab, NONE);
    r.on("one.zip");
    r.menu("Dateien", "Teste Archiv(e)...");
    r.wait();
    assert_eq!(r.said(), pair("Archiv testen", "one.zip: 1 Dateien in Ordnung"));
    std::fs::write(r.p("r/bad.zip"), "this is not an archive").unwrap();
    r.key(Key::F2, NONE);
    r.on("bad.zip");
    r.key(Key::F9, ALT | SHIFT);
    r.wait();
    let (title, text) = r.said();
    assert!(title == "Archiv testen" && text.starts_with("bad.zip: ") && !text.contains("in Ordnung"), "{text}");
    r.key(Key::Tab, NONE);

    // comparing by content: the file of the same name in the other panel
    r.on("one.txt");
    r.menu("Dateien", "Vergleich nach Inhalt...");
    cmpdlg::settle(&mut r);
    let c = form::state::<cmpdlg::Cmp>(&mut r.app.dlg).expect("the comparison window is open");
    assert!(c.paths[0].ends_with("one.txt") && c.paths[1].ends_with("one.txt"), "{:?}", c.paths);
    assert_eq!(c.status, "Die beiden Dateien haben den gleichen Inhalt!");
    // two marked files
    r.mark(&["two.txt", "three.txt"]);
    r.menu("Dateien", "Vergleich nach Inhalt...");
    cmpdlg::settle(&mut r);
    let c = form::state::<cmpdlg::Cmp>(&mut r.app.dlg).expect("the comparison window is open");
    assert!(c.paths[0].ends_with("three.txt") && c.paths[1].ends_with("two.txt"), "{:?}", c.paths);
    let rows = &c.rows;
    assert_eq!((rows[0].l.as_deref(), rows[0].r.as_deref()), (Some("line a"), Some("line a")));
    assert!(rows.iter().any(|x| x.l.as_deref() == Some("line c") && x.l != x.r));
    assert!(rows.iter().any(|x| x.r.as_deref() == Some("line b") && x.l != x.r));
    r.click(Role::Button, "Schließen", 0);
    assert!(form::state::<cmpdlg::Cmp>(&mut r.app.dlg).is_none());
    // nothing to compare: the window opens with empty fields
    r.mark(&[]);
    r.on("..");
    r.menu("Dateien", "Vergleich nach Inhalt...");
    let c = form::state::<cmpdlg::Cmp>(&mut r.app.dlg).expect("the comparison window is open");
    assert!(c.paths.iter().all(|p| p.is_empty()));
}

#[test]
fn multi_rename_and_comments() {
    let mut r = Rig::plain("mren", &[("one.txt", "1"), ("two.txt", "2"), ("keep.doc", "k")]);
    r.mark(&["one.txt", "two.txt"]);
    r.key(Key::M, CTRL);
    assert!(matches!(r.app.dlg, Dlg::Tool(_)));
    assert!(
        r.sees(Role::ListBoxOption, "one.txt") && r.sees(Role::ListBoxOption, "two.txt"),
        "{:?}",
        r.labels(Role::ListBoxOption)
    );
    r.fill(0, "zzz[C]");
    assert!(r.sees(Role::ListBoxOption, "one.txt -> zzz1.txt") && r.sees(Role::ListBoxOption, "two.txt -> zzz2.txt"));
    r.click(Role::Button, "Schließen", 0); // closed: nothing renamed
    assert!(r.calm());
    assert_eq!(r.names(0), ["..", "keep.doc", "one.txt", "two.txt"]);

    // two files would get one name, which is also taken by keep.doc: no start
    r.key(Key::M, CTRL);
    r.fill(0, "keep");
    r.fill(1, "doc");
    assert!(r.sees(Role::ListBoxOption, "one.txt -> keep.doc"));
    assert!(!r.sees(Role::Button, "Start!"));
    r.fill(0, "doc[C]");
    r.fill(1, "[E]");
    assert!(r.sees(Role::ListBoxOption, "one.txt -> doc1.txt") && r.sees(Role::ListBoxOption, "two.txt -> doc2.txt"));
    r.click(Role::Button, "Start!", 0);
    r.wait();
    assert!(matches!(r.app.dlg, Dlg::Tool(_)), "the window stays open after Start!");
    r.click(Role::Button, "Schließen", 0);
    assert!(r.calm());
    assert_eq!(r.names(0), ["..", "doc1.txt", "doc2.txt", "keep.doc"]);
    assert_eq!((r.read("doc1.txt"), r.read("doc2.txt"), r.read("keep.doc")), ("1".into(), "2".into(), "k".into()));
    r.on("doc1.txt");
    r.menu("Dateien", "Mehrere umbenennen...");
    // the two panels list doc2.txt too; the tool itself has only doc1.txt
    let rows = r.labels(Role::ListBoxOption).iter().filter(|l| **l == "doc2.txt").count();
    assert!(r.sees(Role::ListBoxOption, "doc1.txt") && rows == 2, "{:?}", r.labels(Role::ListBoxOption));
    r.key(Key::Escape, NONE);
    assert!(r.calm());

    // comments
    r.on("doc1.txt");
    r.key(Key::Z, CTRL);
    assert!(form::state::<attrdlg::CommentWin>(&mut r.app.dlg).is_some());
    r.text("first draft");
    r.key(Key::F2, NONE);
    assert!(r.calm());
    assert_eq!(r.read("descript.ion"), "doc1.txt first draft\n");
    r.menu("Ansicht", "Kommentare");
    assert_eq!(r.app.panels[0].mode, 2);
    assert_eq!(r.app.panels[0].notes.get("doc1.txt").map(String::as_str), Some("first draft"));
    r.on("doc1.txt");
    r.menu("Dateien", "Kommentar bearbeiten...");
    assert_eq!(form::state::<attrdlg::CommentWin>(&mut r.app.dlg).unwrap().text, "first draft");
    r.key(Key::Escape, NONE);
    assert_eq!(r.read("descript.ion"), "doc1.txt first draft\n");
    r.key(Key::Z, CTRL);
    form::state::<attrdlg::CommentWin>(&mut r.app.dlg).unwrap().text.clear();
    r.key(Key::F2, NONE); // no comment left: the list of comments goes too
    assert!(r.calm() && !r.has("descript.ion"));
    r.key(Key::F2, CTRL);
    assert_eq!(r.app.panels[0].mode, 0);
}

#[test]
fn split_combine_encode_decode() {
    let body = "0123456789".repeat(300);
    let mut r = Rig::plain("split", &[("src/big.bin", &body), ("parts/", ""), ("back/", ""), ("dec/", "")]);
    r.go(0, "src");
    r.go(1, "parts");
    r.on("big.bin");
    r.menu("Dateien", "Datei aufspalten...");
    assert!(form::state::<attrdlg::Files>(&mut r.app.dlg).is_some());
    r.fill(0, "viel");
    r.click(Role::Button, "OK", 0);
    assert_eq!(r.info().0, "Fehler");
    r.key(Key::Escape, NONE); // the window waits behind the message
    r.fill(0, "1 k");
    r.click(Role::Button, "OK", 0);
    r.wait();
    assert_eq!(r.said(), (String::from("Aufspalten"), String::from("3 Teile erzeugt")));
    assert_eq!(r.names(1), ["..", "big.bin.001", "big.bin.002", "big.bin.003", "big.bin.crc"]);
    assert_eq!(std::fs::metadata(r.p("parts/big.bin.003")).unwrap().len(), 3000 - 2048);
    // a folder under the cursor is nothing to split: the message of the file check, no window
    r.on("..");
    r.menu("Dateien", "Datei aufspalten...");
    assert_eq!(r.said().0, "Datei");

    // joining: from the first part or the .crc file, into the other panel, never over a file that is there
    r.key(Key::Tab, NONE);
    r.go(0, "back");
    r.on("big.bin.002");
    r.menu("Dateien", "Dateien zusammenfügen...");
    r.click(Role::Button, "OK", 0);
    assert_eq!(r.info().0, "Fehler");
    r.key(Key::Escape, NONE);
    r.fill(0, "big.bin.crc");
    r.click(Role::Button, "OK", 0);
    r.wait();
    assert_eq!(r.said().0, "Zusammenfügen");
    assert_eq!(r.read("back/big.bin"), body);
    assert!(r.names(0).contains(&"big.bin"));
    std::fs::write(r.p("back/big.bin"), "mine").unwrap();
    r.menu("Dateien", "Dateien zusammenfügen...");
    r.fill(0, "big.bin.001");
    r.click(Role::Button, "OK", 0);
    r.wait();
    assert_eq!(r.said().0, "Fehler");
    assert_eq!(r.read("back/big.bin"), "mine");

    // coding a file as text and back: the kind is a radio choice, the target the other panel
    r.key(Key::Tab, NONE);
    r.go(0, "src");
    r.on("big.bin");
    r.menu("Dateien", "Datei codieren...");
    r.click(Role::Button, "Abbrechen", 0);
    assert!(r.calm() && r.names(1).len() == 5);
    for (kind, ext) in [("MIME (Base64)", "b64"), ("UUE", "uue"), ("XXE", "xxe")] {
        r.on("big.bin");
        r.menu("Dateien", "Datei codieren...");
        r.click(Role::RadioButton, kind, 0);
        r.click(Role::Button, "OK", 0);
        r.wait();
        assert_eq!(r.said().0, "Codieren", "{kind}");
        assert!(r.has(&format!("parts/big.bin.{ext}")), "{kind}");
    }
    r.key(Key::Tab, NONE);
    for ext in ["b64", "uue", "xxe"] {
        let name = format!("big.bin.{ext}");
        r.go(0, "src"); // the name is taken there: refused
        r.on(&name);
        r.menu("Dateien", "Datei decodieren...");
        r.click(Role::Button, "OK", 0);
        r.wait();
        assert_eq!(r.said().0, "Fehler", "{ext}");
        assert_eq!(r.read("src/big.bin"), body);
        let _ = std::fs::remove_file(r.p("dec/big.bin"));
        r.go(0, "dec");
        r.on(&name);
        r.menu("Dateien", "Datei decodieren...");
        r.click(Role::Button, "OK", 0);
        r.wait();
        assert_eq!(r.said().0, "Decodieren", "{ext}");
        assert_eq!(r.read("dec/big.bin"), body, "{ext}");
    }
}

#[test]
fn checksum_files() {
    let mut r = Rig::plain("sums", &[("d/a.txt", "alpha"), ("d/b.txt", "beta"), ("d/c.txt", "gamma")]);
    r.go(0, "d");
    let made = "Prüfsummen erzeugen".to_string();
    r.mark(&["a.txt", "b.txt"]);
    r.menu("Dateien", "Erzeuge Prüfsummen...");
    r.click(Role::Button, "Abbrechen", 0);
    assert!(r.calm() && !r.has("d/d.sfv"));
    r.menu("Dateien", "Erzeuge Prüfsummen...");
    r.click(Role::RadioButton, "MD5", 0);
    r.click(Role::Button, "OK", 0);
    r.wait();
    assert_eq!(r.said(), (made.clone(), "2 Dateien".to_string()));
    let sums = r.read("d/d.md5");
    let lines: Vec<&str> = sums.lines().collect();
    assert!(lines.len() == 2 && lines[0].ends_with(" *a.txt") && lines[1].ends_with(" *b.txt"), "{sums}");
    assert_eq!(lines[0].len(), 32 + " *a.txt".len());

    // the verify window lists every line; a file changed and one gone are wrong and missing
    r.on("d.md5");
    r.menu("Dateien", "Verifiziere Prüfsummen");
    r.wait();
    assert_eq!(check_title(&mut r), "MD5: Fehler: 0");
    r.click(Role::Button, "Schließen", 0);
    assert!(r.calm());
    std::fs::write(r.p("d/b.txt"), "BETA!").unwrap();
    std::fs::remove_file(r.p("d/a.txt")).unwrap();
    r.on("d.md5");
    r.menu("Dateien", "Verifiziere Prüfsummen");
    r.wait();
    let w = form::state::<attrdlg::CheckWin>(&mut r.app.dlg).unwrap();
    assert_eq!(w.title, "MD5: Fehler: 2");
    assert_eq!(w.v.rows, vec![(tools::Mark::Missing, "a.txt".to_string()), (tools::Mark::Bad, "b.txt".to_string())]);
    r.click(Role::Button, "Schließen", 0);
    r.on("b.txt"); // not a list of checksums
    r.menu("Dateien", "Verifiziere Prüfsummen");
    let (title, text) = r.said();
    assert!(title == "Prüfsummen prüfen" && text.contains(".sfv"), "{text}");

    // the name is there already: replaced only after a yes
    std::fs::write(r.p("d/a.txt"), "alpha").unwrap();
    r.mark(&["b.txt", "c.txt"]);
    r.menu("Dateien", "Erzeuge Prüfsummen...");
    r.click(Role::RadioButton, "MD5", 0);
    r.click(Role::Button, "OK", 0);
    assert!(matches!(&r.app.dlg, Dlg::Confirm { title, .. } if title == &made));
    r.click(Role::Button, "Nein", 0);
    assert!(r.calm());
    assert_eq!(r.read("d/d.md5"), sums);
    r.mark(&["b.txt", "c.txt"]);
    r.menu("Dateien", "Erzeuge Prüfsummen...");
    r.click(Role::RadioButton, "MD5", 0);
    r.click(Role::Button, "OK", 0);
    r.click(Role::Button, "Ja", 0);
    r.wait();
    assert_eq!(r.said(), (made.clone(), "2 Dateien".to_string()));
    let sums = r.read("d/d.md5");
    assert!(sums.contains(" *b.txt") && sums.contains(" *c.txt") && !sums.contains("a.txt"), "{sums}");
    r.on("d.md5");
    r.menu("Dateien", "Verifiziere Prüfsummen");
    r.wait();
    assert_eq!(check_title(&mut r), "MD5: Fehler: 0");
    r.click(Role::Button, "Schließen", 0);

    // one file: the name takes the method's extension; each method checks its own file
    for (kind, label, ext, hex) in [
        ("CRC32 (SFV)", "CRC32", "sfv", 8),
        ("SHA1", "SHA1", "sha", 40),
        ("SHA224", "SHA224", "sha224", 56),
        ("SHA256", "SHA256", "sha256", 64),
        ("BLAKE3", "BLAKE3", "blake3", 64),
        ("SHA384", "SHA384", "sha384", 96),
        ("SHA512", "SHA512", "sha512", 128),
        ("SHA3_224", "SHA3", "sha3", 56),
        ("SHA3_256", "SHA3", "sha3", 64),
        ("SHA3_384", "SHA3", "sha3", 96),
        ("SHA3_512", "SHA3", "sha3", 128),
    ] {
        r.mark(&[]);
        r.on("c.txt");
        r.menu("Dateien", "Erzeuge Prüfsummen...");
        r.click(Role::RadioButton, kind, 0);
        r.click(Role::Button, "OK", 0);
        if matches!(r.app.dlg, Dlg::Confirm { .. }) {
            assert_eq!(ext, "sha3");
            r.click(Role::Button, "Ja", 0);
        }
        r.wait();
        let name = format!("c.txt.{ext}");
        assert_eq!(r.said(), (made.clone(), "1 Datei".to_string()));
        let line = r.read(&format!("d/{name}"));
        assert_eq!(
            line.trim_end().len(),
            hex + if ext == "sfv" { "c.txt".len() + 1 } else { "c.txt".len() + 2 },
            "{line}"
        );
        r.on(&name);
        r.menu("Dateien", "Verifiziere Prüfsummen");
        r.wait();
        assert_eq!(check_title(&mut r), format!("{label}: Fehler: 0"), "{kind}");
        r.click(Role::Button, "Schließen", 0);
        assert!(r.calm());
    }
}

#[test]
fn background_checksum_can_finish_or_be_cancelled() {
    let mut r = Rig::plain("sum-background", &[("a.txt", "abc")]);
    for cancel in [false, true] {
        let (send, receive) = mpsc::channel();
        let file = r.p("a.txt");
        r.app.spawn_checksum("SHA512", move |stop, _| {
            receive.recv_timeout(Duration::from_secs(10)).unwrap();
            match tools::hash_file(&file, hash::Algo::Sha512, stop) {
                Ok(sum) => Out::Msg("SHA512".into(), sum, false),
                Err(e) => extra::fail(e),
            }
        });
        r.settle();
        r.click(Role::Button, "Hintergrund", 0);
        assert!(r.app.busy.is_none() && r.app.bg_open && r.app.x.checks_bg.len() == 1);
        let was = r.app.active;
        r.key(Key::Tab, NONE);
        assert_ne!(was, r.app.active);
        if cancel {
            r.click(Role::Button, "Abbrechen", 0);
            assert!(r.app.x.checks_bg[0].stop.load(Ordering::Relaxed));
        }
        send.send(()).unwrap();
        let start = Instant::now();
        while !r.app.x.checks_bg.is_empty() {
            assert!(start.elapsed() < Duration::from_secs(10));
            std::thread::sleep(Duration::from_millis(5));
            r.run(vec![], NONE);
        }
        r.settle();
        if !cancel {
            let (title, sum) = r.said();
            assert_eq!(title, "SHA512");
            assert_eq!(sum.len(), 128);
        }
        assert!(r.calm());
        r.app.bg_open = false;
    }
}

/// The title of the checksum result window that is open.
fn check_title(r: &mut Rig) -> String {
    form::state::<attrdlg::CheckWin>(&mut r.app.dlg).map(|w| w.title.clone()).unwrap_or_default()
}

/// Printing, sharing and naming a drive hand over to the system: here only up to the question.
#[test]
fn system_helpers_ask_first() {
    let mut r = Rig::plain("sys", &[("d/", ""), ("f.txt", "f")]);
    r.on("f.txt");
    r.menu("Dateien", "Drucken");
    assert!(matches!(&r.app.dlg, Dlg::Choice { title, .. } if title == "Drucken"));
    assert!(r.sees(Role::Button, "Datei unter dem Cursor") && r.sees(Role::Button, "Dateiliste"));
    r.click(Role::Button, "Abbrechen", 0);
    assert!(r.calm());
    r.on("d");
    for entry in ["Freigeben als...", "Freigabe beenden..."] {
        r.menu("Netz", entry);
        let shown = r.p("d").display().to_string();
        assert!(
            matches!(&r.app.dlg, Dlg::Confirm { title, text, .. } if title == "Netzwerkfreigabe" && text.starts_with(&shown))
        );
        r.click(Role::Button, "Nein", 0);
        assert!(r.calm());
    }
    r.menu("Befehle", "Name des Datenträgers...");
    assert!(form::state::<attrdlg::LabelWin>(&mut r.app.dlg).is_some());
    r.key(Key::Escape, NONE);
    assert!(r.calm());
    r.menu("Befehle", "System-Information...");
    assert!(form::state::<picks::SysWin>(&mut r.app.dlg).is_some());
    assert!(r.sees(Role::Button, "OK"));
    r.key(Key::Escape, NONE);
    assert!(r.calm());
}

#[test]
fn compare_folders_and_keep_marks() {
    let mut r = Rig::plain(
        "cmp",
        &[
            ("l/a.txt", "aa"),
            ("l/b.txt", "bbb"),
            ("l/c.txt", "c"),
            ("r/a.txt", "aa"),
            ("r/b.txt", "b"),
            ("r/d.txt", "d"),
        ],
    );
    for (rel, secs) in [("l/a.txt", 0), ("r/a.txt", 0), ("l/b.txt", 500), ("r/b.txt", 100)] {
        age(&r.p(rel), secs);
    }
    r.go(0, "l");
    r.go(1, "r");

    // marked: what the other side lacks, and the newer one of two
    r.key(Key::F2, SHIFT);
    assert_eq!((r.marked(0), r.marked(1)), (vec!["b.txt", "c.txt"], vec!["d.txt"]));
    r.key(Key::Minus, CTRL);
    r.menu("Markieren", "Verzeichnisse vergleichen");
    assert_eq!(r.marked(0), ["b.txt", "c.txt"]);
    r.menu("Markieren", "Neue markieren, gleiche verstecken");
    assert_eq!((r.names(0), r.names(1)), (vec!["..", "b.txt", "c.txt"], vec!["..", "b.txt", "d.txt"]));
    assert_eq!((r.marked(0), r.marked(1)), (vec!["b.txt", "c.txt"], vec!["d.txt"]));
    r.key(Key::R, CTRL);
    assert_eq!(r.names(0), ["..", "a.txt", "b.txt", "c.txt"]);
    r.go(1, "l");
    r.key(Key::F2, SHIFT);
    assert_eq!(r.said(), pair("Verzeichnisse vergleichen", "Die beiden Verzeichnisse sehen identisch aus!"));

    // a selection remembered, and one written to a file
    r.mark(&["a.txt", "c.txt"]);
    r.menu("Markieren", "Auswahl merken");
    r.menu("Markieren", "Keine Datei markieren");
    assert!(r.marked(0).is_empty());
    r.menu("Markieren", "Auswahl wiederherstellen");
    assert_eq!(r.marked(0), ["a.txt", "c.txt"]);
    if cfg!(windows) {
        r.key(Key::A, CTRL);
        r.text("/");
        assert_eq!(r.marked(0), ["a.txt", "c.txt"]);
    }
    let save = "Markierung in Datei speichern";
    r.menu("Markieren", "Auswahl in Datei speichern");
    assert_eq!(r.input(), "auswahl.txt");
    r.key(Key::Enter, NONE);
    assert!(r.calm());
    assert_eq!(r.read("l/auswahl.txt"), "a.txt\nc.txt\n");
    assert_eq!(r.marked(0), ["a.txt", "c.txt"]);
    r.menu("Markieren", "Auswahl in Datei speichern");
    r.key(Key::Enter, NONE); // the file is there: never replaced
    assert_eq!(r.said().0, "Fehler");
    assert_eq!(r.read("l/auswahl.txt"), "a.txt\nc.txt\n");
    r.key(Key::Minus, CTRL);
    r.menu("Markieren", "Auswahl in Datei speichern");
    assert_eq!(r.said(), pair(save, "Keine Dateien markiert!"));
    r.on("auswahl.txt");
    r.menu("Markieren", "Auswahl aus Datei laden");
    assert_eq!(r.input(), "auswahl.txt");
    r.key(Key::Enter, NONE);
    assert!(r.calm());
    assert_eq!(r.marked(0), ["a.txt", "c.txt"]);
    std::fs::write(r.p("l/none.txt"), "zzz\n..\n").unwrap();
    r.key(Key::F2, NONE);
    r.key(Key::Minus, CTRL);
    r.on("none.txt");
    r.menu("Markieren", "Auswahl aus Datei laden");
    r.key(Key::Enter, NONE);
    assert_eq!(r.said(), pair("Markieren", "Keine Dateien gefunden!"));
    assert!(r.marked(0).is_empty());
    r.on("..");
    r.menu("Markieren", "Auswahl aus Datei laden");
    r.fill(0, "is-not-there.txt");
    r.key(Key::Enter, NONE);
    assert_eq!(r.said().0, "Fehler");

    r.on("b.txt");
    r.menu("Markieren", "Kopiere Namen mit allen Details");
    let line = r.copied.last().unwrap();
    assert!(line.starts_with("b.txt\t3\t") && line.matches('\t').count() == 3, "{line}");
}

#[test]
fn tree_window_and_hotlist() {
    let mut r = Rig::plain("cdtree", &[("ta/tx/", ""), ("ta/ty/", ""), ("tb/", ""), ("f.txt", "f")]);
    let base = r.base.clone();

    // Alt+F10: the tree stands on the folder of the panel
    r.key(Key::F10, ALT);
    assert!(form::state::<picks::TreeWin>(&mut r.app.dlg).is_some_and(|t| t.tree.rows[t.tree.cur].0 == base));
    r.key(Key::ArrowRight, NONE); // opens the folder
    r.key(Key::ArrowDown, NONE);
    r.key(Key::Enter, NONE);
    assert!(r.calm());
    assert_eq!(r.dir(0), r.p("ta"));
    r.menu("Befehle", "CD-Verzeichnisbaum...");
    r.key(Key::ArrowRight, NONE);
    r.key(Key::ArrowDown, NONE);
    r.key(Key::ArrowDown, NONE); // the list follows the cursor
    r.key(Key::ArrowUp, NONE);
    r.click(Role::TreeItem, "ty", 0);
    r.click(Role::Button, "OK", 0);
    assert_eq!(r.dir(0), r.p("ta/ty"));
    r.key(Key::F10, ALT);
    r.key(Key::ArrowUp, NONE);
    r.click(Role::Button, "Abbrechen", 0);
    assert!(r.calm());
    assert_eq!(r.dir(0), r.p("ta/ty"));
    r.key(Key::F10, ALT);
    r.key(Key::ArrowLeft, NONE); // up to the folder it lies in
    r.key(Key::Escape, NONE);
    assert!(r.calm());
    assert_eq!(r.dir(0), r.p("ta/ty"));

    // Ctrl+D: favourite folders
    let here = r.p("ta/ty");
    r.key(Key::D, CTRL);
    assert!(matches!(r.app.dlg, Dlg::Hot(_)) && r.sees(Role::Label, "Noch keine Favoriten."));
    r.click(Role::Button, "Aktuelles Verzeichnis hinzufügen", 0);
    assert_eq!(r.app.hot, [crate::favs::fav(&here.display().to_string(), &here.display().to_string(), "")]);
    assert!(!r.sees(Role::Button, "Aktuelles Verzeichnis hinzufügen")); // listed already
    r.click(Role::Button, "Schließen", 0);
    assert!(r.calm());
    r.go(0, "tb");
    r.menu("Befehle", "Ordnerfavoriten");
    assert!(r.sees(Role::Button, "Aktuelles Verzeichnis hinzufügen"));
    r.click(Role::Button, &here.display().to_string(), 0);
    assert!(r.calm());
    assert_eq!(r.dir(0), here);
    r.key(Key::D, CTRL);
    // the entry gets a name and a letter, and a submenu beside it
    r.click(Role::Button, "Bearbeiten …", 0);
    let path = here.display().to_string();
    r.click(Role::Button, &format!("{path}   ({path})"), 0);
    r.fill(0, "&Ziel");
    r.click(Role::Button, "Ändern", 0);
    r.fill(0, "&Mehr");
    r.click(Role::Button, "Untermenü", 0);
    r.fill(0, "Oben");
    r.fill(1, "cd ..");
    r.click(Role::Button, "Hinzufügen", 0);
    r.click(Role::Button, "OK", 0);
    assert_eq!(r.app.hot.iter().map(|f| f[0].as_str()).collect::<Vec<_>>(), ["&Ziel", "-&Mehr", "Oben", "--"]);
    r.go(0, "tb");
    r.key(Key::D, CTRL);
    r.text("z");
    assert!(r.calm());
    assert_eq!(r.dir(0), here);
    r.key(Key::D, CTRL);
    r.text("m");
    assert!(r.sees(Role::Button, "Oben") && !r.sees(Role::Button, "Ziel"));
    r.text("o");
    assert!(r.calm());
    assert_eq!(r.dir(0), r.p("ta"));
    r.app.hot.clear();
    r.key(Key::D, CTRL);
    assert!(r.sees(Role::Label, "Noch keine Favoriten."));
    r.key(Key::Escape, NONE);
    assert!(r.calm());
}

#[test]
fn synchronize_folders() {
    let mut r = Rig::plain(
        "sync",
        &[
            ("l/same.txt", "s"),
            ("l/newer.txt", "NEW"),
            ("l/only.txt", "only-l"),
            ("l/sub/deep.txt", "deep"),
            ("r/same.txt", "s"),
            ("r/newer.txt", "old"),
            ("r/right.txt", "only-r"),
        ],
    );
    for (rel, secs) in [("l/same.txt", 0), ("r/same.txt", 0), ("l/newer.txt", 500), ("r/newer.txt", 100)] {
        age(&r.p(rel), secs);
    }
    r.go(0, "l");
    r.go(1, "r");
    // the rows as (path, action): 0 equal, 1 copy right, 2 copy left, 3 undecided
    let plan =
        |r: &mut Rig| -> Vec<(String, u8)> { syncdlg::list_of(&mut r.app.dlg).expect("no comparison is showing") };
    let row = |rel: &str, act: u8| (rel.to_string(), act);

    r.click(Role::Button, "Ordner abgleichen", 0); // button bar
    assert!(crate::form::state::<syncdlg::SyncWin>(&mut r.app.dlg).is_some());
    r.key(Key::Escape, NONE);
    assert!(r.calm());
    r.menu("Befehle", "Ordner abgleichen...");
    assert!(r.greyed("Synchronisieren...")); // nothing compared yet
    r.click(Role::Button, "Vergleichen", 0);
    r.wait();
    let flat = vec![row("newer.txt", 1), row("only.txt", 1), row("right.txt", 2), row("same.txt", 0)];
    assert_eq!(plan(&mut r), flat);
    r.click(Role::CheckBox, "Unterverzeichnisse", 0);
    r.click(Role::Button, "Vergleichen", 0);
    r.wait();
    let mut all = flat.clone();
    all.push(row("sub/deep.txt", 1));
    assert_eq!(plan(&mut r), all);
    assert_eq!(r.all(Role::Button, "→").len(), 4); // three rows and the "Anzeigen" toggle

    // a click on the arrow turns it to "≠" (nth 1: the first "←" is the "Anzeigen" toggle)
    r.click(Role::Button, "←", 1);
    assert_eq!(plan(&mut r)[2], row("right.txt", 3));
    r.click(Role::Button, "Synchronisieren...", 0);
    assert!(r.sees(Role::CheckBox, "Von links nach rechts: Kopiere 3 Datei(en), totale Größe: 13 Bytes"));
    r.click(Role::Button, "OK", 0);
    assert!(r.app.job.as_ref().is_some_and(|j| j.ask.is_some())); // newer.txt is there
    r.click(Role::Button, "Überschreiben", 0);
    r.wait();
    assert_eq!(
        (r.read("r/newer.txt"), r.read("r/only.txt"), r.read("r/sub/deep.txt")),
        ("NEW".into(), "only-l".into(), "deep".into())
    );
    assert!(!r.has("l/right.txt") && r.has("r/right.txt"));
    // the window compared again after the run: only right.txt is left to do
    assert_eq!(plan(&mut r).iter().filter(|x| x.1 != 0).collect::<Vec<_>>(), [&row("right.txt", 2)]);

    // the other way round
    r.click(Role::Button, "Synchronisieren...", 0);
    r.click(Role::Button, "OK", 0);
    r.wait();
    assert_eq!(r.read("l/right.txt"), "only-r");
    assert!(plan(&mut r).iter().all(|x| x.1 == 0));
    assert!(r.greyed("Synchronisieren..."));
    r.click(Role::Button, "Schließen", 0);
    assert!(r.calm());
}

#[test]
fn branch_view_and_background_queue() {
    let mut r = Rig::plain("branch", &[("src/top.txt", "t"), ("src/x/deep/f.txt", "f"), ("dst/", "")]);
    r.go(0, "src");
    r.go(1, "dst");
    let deep = format!("x{SEP}deep{SEP}f.txt");

    // Ctrl+B: every file below the folder in one list
    r.key(Key::B, CTRL);
    assert!(r.app.panels[0].branch);
    assert_eq!(r.names(0), ["..", "top.txt", deep.as_str()]);
    r.on(&deep);
    r.key(Key::F5, NONE);
    r.key(Key::Enter, NONE);
    r.wait();
    assert_eq!(r.read("dst/f.txt"), "f"); // files arrive side by side
    assert!(!r.has("dst/x"));
    // the tool renames the nested file where it lies, not in the folder the view starts in
    r.key(Key::M, CTRL);
    assert!(matches!(r.app.dlg, Dlg::Tool(_)));
    r.fill(0, "g[N]");
    assert!(r.sees(Role::ListBoxOption, "f.txt -> gf.txt"), "{:?}", r.labels(Role::ListBoxOption));
    r.click(Role::Button, "Start!", 0);
    r.wait();
    r.click(Role::Button, "Schließen", 0);
    assert!(r.calm());
    assert!(r.has("src/x/deep/gf.txt") && !r.has("src/x/deep/f.txt") && !r.has("src/gf.txt"));
    assert_eq!(r.read("src/x/deep/gf.txt"), "f");
    r.key(Key::B, CTRL);
    assert_eq!(r.names(0), ["..", "x", "top.txt"]);
    r.click(Role::Button, "Zweigansicht", 0); // button bar
    assert!(r.app.panels[0].branch);
    r.menu("Befehle", "Zweigansicht (mit Unterverzeichnissen)");
    assert!(!r.app.panels[0].branch);

    // copies in the background: the queue asks, waits while paused, and can be dropped
    let empty = "Keine Transfers in der Warteschlange.";
    r.menu("Befehle", "Hintergrund-Transfermanager...");
    assert!(r.app.bg_open && r.sees(Role::Label, empty), "{:?}", r.labels(Role::Label));
    std::fs::write(r.p("dst/top.txt"), "old").unwrap();
    r.key(Key::F2, NONE);
    r.on("top.txt");
    r.key(Key::F5, NONE);
    r.click(Role::Button, "F2 Einreihen", 0);
    assert!(matches!(r.app.dlg, Dlg::None) && r.app.job.is_none() && r.app.bg.len() == 1);
    r.queue_asks();
    r.click(Role::Button, "Pause", 0);
    r.click(Role::Button, "Überschreiben", 0);
    assert!(r.app.bg.len() == 1 && r.sees(Role::Button, "Fortsetzen"));
    assert_eq!(r.read("dst/top.txt"), "old");
    r.key(Key::ArrowDown, NONE); // the panels stay usable meanwhile
    r.key(Key::Home, NONE);
    assert_eq!(r.app.panels[0].cursor, 0);
    r.click(Role::Button, "Fortsetzen", 0);
    r.wait();
    assert_eq!(r.read("dst/top.txt"), "t");
    assert!(r.sees(Role::Label, empty));
    std::fs::write(r.p("src/top.txt"), "t2").unwrap();
    r.on("top.txt");
    r.key(Key::F5, NONE);
    r.click(Role::Button, "F2 Einreihen", 0);
    r.queue_asks();
    r.click(Role::Button, "Abbrechen", 0);
    assert!(r.app.bg.is_empty());
    assert_eq!(r.read("dst/top.txt"), "t");
    r.key(Key::F5, NONE);
    r.click(Role::Button, "F2 Einreihen", 0);
    r.queue_asks();
    r.click(Role::Button, "Überspringen", 0);
    r.wait();
    assert_eq!(r.read("dst/top.txt"), "t");
}

#[test]
fn list_styles_quick_view_and_tree_panel() {
    let mut r = Rig::plain(
        "views",
        &[("ta/in/", ""), ("tb/", ""), ("a.txt", "alpha text"), ("b.txt", "beta text"), ("c.txt", "c")],
    );
    image::RgbaImage::new(4, 4).save(r.p("pic.png")).unwrap();
    r.key(Key::F2, NONE);
    let mode = |r: &Rig, i: usize| r.app.panels[i].mode;
    let all = ["..", "ta", "tb", "a.txt", "b.txt", "c.txt", "pic.png"];
    assert_eq!(r.names(0), all);

    // brief: names only, in columns
    r.key(Key::F1, CTRL);
    assert_eq!((mode(&r, 0), mode(&r, 1)), (1, 0));
    assert_eq!(r.all(Role::ListBoxOption, "b.txt").len(), 2);
    r.key(Key::End, NONE);
    assert_eq!(r.cur(0), "pic.png");
    r.key(Key::Home, NONE);
    r.key(Key::ArrowDown, NONE);
    assert_eq!(r.cur(0), "ta");
    let b = r.row("b.txt", 0);
    r.mouse(b, PointerButton::Primary, 1);
    assert_eq!(r.cur(0), "b.txt");
    r.mouse(b, PointerButton::Secondary, 1);
    assert_eq!(r.marked(0), ["b.txt"]);
    let ta = r.row("ta", 0);
    r.mouse(ta, PointerButton::Primary, 2);
    assert_eq!(r.dir(0), r.p("ta"));
    r.key(Key::Backspace, NONE);
    assert_eq!((r.dir(0), r.cur(0)), (r.base.clone(), "ta"));
    r.click(Role::Button, "Lang", 0); // button bar
    assert_eq!(mode(&r, 0), 0);
    r.menu("Ansicht", "Kurz");
    assert_eq!(mode(&r, 0), 1);
    r.menu("Ansicht", "Lang");
    assert_eq!(mode(&r, 0), 0);
    r.click(Role::Button, "Kurz", 0);
    assert_eq!(mode(&r, 0), 1);

    // thumbnails
    r.key(Key::F1, CTRL | SHIFT);
    assert_eq!(mode(&r, 0), 3);
    r.settle();
    // the long list on the right has the name too, and higher up
    let both = r.all(Role::ListBoxOption, "pic.png");
    let pic = both.iter().map(|x| x.1.center()).min_by(|a, b| a.x.total_cmp(&b.x)).unwrap();
    r.mouse(pic, PointerButton::Primary, 1);
    assert_eq!(r.cur(0), "pic.png");
    r.key(Key::Home, NONE);
    r.key(Key::ArrowRight, NONE);
    assert_eq!(r.cur(0), "ta");
    r.key(Key::End, NONE);
    assert_eq!(r.cur(0), "pic.png");
    r.menu("Ansicht", "Lang");
    r.click(Role::Button, "Vorschaubilder", 0);
    assert_eq!(mode(&r, 0), 3);
    r.menu("Ansicht", "Lang");
    r.menu("Ansicht", "Vorschaubilder");
    assert_eq!(mode(&r, 0), 3);
    r.key(Key::F2, CTRL | SHIFT);
    assert_eq!(mode(&r, 0), 2);
    r.key(Key::F2, CTRL);
    assert_eq!((mode(&r, 0), mode(&r, 1)), (0, 0));

    // one panel above the other
    let (one, two) = (r.row("a.txt", 0), r.row("a.txt", 1));
    assert!(one.y == two.y && one.x < two.x);
    r.menu("Ansicht", "Vertikale Anordnung");
    let (one, two) = (r.row("a.txt", 0), r.row("a.txt", 1));
    assert!(r.app.vertical && one.x == two.x && one.y < two.y);
    r.menu("Ansicht", "Vertikale Anordnung");
    assert!(!r.app.vertical);

    // Ctrl+Q: the other panel shows the file under the cursor
    let quick = |r: &Rig| {
        let q = r.app.qcache.as_ref().expect("a quick view");
        (q.title.clone(), q.v.lines(), q.v.pic_size())
    };
    r.on("a.txt");
    r.key(Key::Q, CTRL);
    assert_eq!(r.app.quick, Some(1));
    assert_eq!(quick(&r), ("a.txt".to_string(), vec!["alpha text".to_string()], None));
    assert!(r.sees(Role::Label, "a.txt"));
    assert_eq!(r.all(Role::ListBoxOption, "a.txt").len(), 1); // the list over there made room
    r.key(Key::ArrowDown, NONE);
    assert_eq!(quick(&r), ("b.txt".to_string(), vec!["beta text".to_string()], None));
    r.on("pic.png");
    r.settle();
    assert!(quick(&r).2.is_some());
    r.on("ta");
    r.settle();
    assert_eq!(quick(&r).1, ["<DIR>"]);
    r.key(Key::Q, CTRL);
    assert!(r.app.quick.is_none());
    assert_eq!(r.all(Role::ListBoxOption, "a.txt").len(), 2);
    r.menu("Ansicht", "Schnellansicht");
    assert_eq!(r.app.quick, Some(1));
    r.menu("Ansicht", "Schnellansicht");
    assert!(r.app.quick.is_none());

    // Ctrl+F8: a tree in this panel; Enter shows the folder under its cursor in the other one
    r.key(Key::F8, CTRL);
    assert!(r.app.panels[0].tree.is_some() && r.sees(Role::Tree, ""));
    let other = r.dir(1);
    r.key(Key::ArrowRight, NONE); // opens the folder
    r.key(Key::ArrowDown, NONE);
    assert_eq!(r.dir(1), other);
    r.key(Key::Enter, NONE);
    assert_eq!((r.dir(1), r.app.active), (r.p("ta"), 0));
    r.set("ansicht.baum_eingabe_druecken", "0"); // now the other panel follows the cursor
    r.key(Key::ArrowDown, NONE);
    assert_eq!(r.dir(1), r.p("tb"));
    r.click(Role::TreeItem, "ta", 0);
    assert_eq!((r.dir(1), r.app.active), (r.p("ta"), 0));
    r.key(Key::ArrowRight, NONE);
    r.key(Key::ArrowDown, NONE);
    assert_eq!(r.dir(1), r.p("ta/in"));
    r.key(Key::ArrowLeft, NONE); // up to the folder it lies in
    assert_eq!(r.dir(1), r.p("ta"));
    r.key(Key::Enter, NONE); // over to the list
    assert_eq!(r.app.active, 1);
    r.key(Key::Tab, NONE);
    r.key(Key::F8, CTRL);
    assert!(r.app.panels[0].tree.is_none() && !r.sees(Role::Tree, ""));
    assert_eq!(r.names(0), ["..", "in"]);
    r.click(Role::Button, "Verzeichnisbaum", 0); // button bar
    assert!(r.app.panels[0].tree.is_some());
    r.menu("Ansicht", "Verzeichnisbaum");
    assert!(r.app.panels[0].tree.is_none());
}

#[test]
fn folder_tabs() {
    let mut r = Rig::plain("tabs", &[("one/", ""), ("two/", "")]);
    let base = r.base.clone();
    let home = base.file_name().unwrap().to_string_lossy().into_owned();
    let tabs = |r: &Rig| (r.app.tabs[0].len(), r.app.tab[0]);
    assert!(r.labels(Role::Tab).is_empty());
    r.key(Key::W, CTRL); // the only one stays
    assert_eq!(tabs(&r), (0, 0));

    r.key(Key::T, CTRL);
    assert_eq!(tabs(&r), (2, 1));
    assert_eq!(r.labels(Role::Tab), [home.as_str(), home.as_str()]);
    r.go(0, "one");
    assert_eq!(r.labels(Role::Tab), [home.as_str(), "one"]);
    r.click(Role::Tab, &home, 0);
    assert_eq!((tabs(&r), r.dir(0)), ((2, 0), base.clone()));
    r.key(Key::Tab, CTRL);
    assert_eq!((tabs(&r), r.dir(0)), ((2, 1), r.p("one")));
    r.key(Key::Tab, CTRL);
    assert_eq!(tabs(&r), (2, 0));
    r.key(Key::Tab, CTRL | SHIFT);
    assert_eq!(tabs(&r), (2, 1));
    r.menu("Tabs", "Neuer Ordner-Tab");
    assert_eq!(tabs(&r), (3, 2));
    r.go(0, "two");
    assert_eq!(r.labels(Role::Tab), [home.as_str(), "one", "two"]);
    r.key(Key::W, CTRL);
    assert_eq!((tabs(&r), r.dir(0)), ((2, 1), r.p("one")));
    assert_eq!(r.labels(Role::Tab), [home.as_str(), "one"]);

    // a double click or the middle button closes a tab; the last one loses its tab strip
    let one = r.find(Role::Tab, "one", 0).unwrap().1.center();
    r.mouse(one, PointerButton::Primary, 2);
    assert_eq!((tabs(&r), r.dir(0)), ((0, 0), base.clone()));
    assert!(r.labels(Role::Tab).is_empty());
    r.key(Key::T, CTRL);
    r.go(0, "two");
    let first = r.find(Role::Tab, &home, 0).unwrap().1.center();
    r.mouse(first, PointerButton::Middle, 1);
    assert_eq!((tabs(&r), r.dir(0)), ((0, 0), r.p("two")));

    // each side has its own
    r.key(Key::Tab, NONE);
    r.key(Key::T, CTRL);
    assert_eq!((r.app.tabs[0].len(), r.app.tabs[1].len()), (0, 2));
    assert_eq!(r.labels(Role::Tab), [home.as_str(), home.as_str()]);
    r.key(Key::Tab, NONE);
    r.click(Role::Tab, &home, 0); // a tab of the other side: that side takes over
    assert_eq!((r.app.active, r.app.tab[1], r.app.tabs[0].len()), (1, 0, 0));
}

#[test]
fn options_button_bar_position_and_starter() {
    let mut r = Rig::plain("options", &[("d/", ""), ("f.txt", "12345"), ("50%.txt", "x")]);
    // the same seven switches on their pages of the settings window; `mouse` is the radio button to pick
    fn flip(r: &mut Rig, mouse: &str, size: (&str, &str), editor: &str) {
        let pages: [(&str, &[&str]); 3] = [
            ("Bereiche", &["Symbolleiste oben", "Befehlszeile", "Schaltflächen für F3 bis F8"]),
            ("Dateiliste", &["Versteckte Einträge zeigen", "Ordnernamen in [ ] setzen"]),
            ("Kopieren und Löschen", &["F8 und Entf nutzen den Papierkorb, mit Umschalt nicht"]),
        ];
        for (page, boxes) in pages {
            r.click(Role::TreeItem, page, 0);
            for b in boxes {
                r.click(Role::CheckBox, b, 0);
            }
        }
        r.click(Role::TreeItem, "Bedienung", 0);
        r.click(Role::RadioButton, mouse, 0);
        r.click(Role::TreeItem, "Formate", 0);
        r.click(Role::ComboBox, size.0, 0);
        r.click(Role::Button, size.1, 0);
        r.click(Role::TreeItem, "Anzeigen und Bearbeiten", 0);
        r.fill(1, editor);
    }
    let (left, right) =
        ("Linke Maustaste markiert wie in Windows", "Rechte Maustaste markiert, langes Drücken öffnet das Menü");
    let state = |r: &Rig| {
        let o = &r.app.opts;
        let flags = [o.trash, o.rmb, o.brackets, r.app.hidden, o.show_bar, o.show_cmd, o.show_fkeys];
        (flags, o.size_fmt, o.editor.clone())
    };
    let fresh = ([true, true, true, false, true, true, true], 0, String::new());
    assert_eq!(state(&r), fresh);

    // the settings window: nothing changes before OK
    r.menu("Konfigurieren", "Einstellungen...");
    assert!(r.greyed("Anwenden"));
    flip(&mut r, left, ("Bytes", "KB"), " notepad ");
    assert!(!r.greyed("Anwenden"));
    r.click(Role::Button, "Abbrechen", 0);
    assert!(r.calm());
    assert_eq!(state(&r), fresh);
    r.menu("Konfigurieren", "Einstellungen...");
    flip(&mut r, left, ("Bytes", "KB"), " notepad ");
    r.click(Role::Button, "OK", 0);
    assert!(r.calm());
    assert_eq!(state(&r), ([false, false, false, true, false, false, false], 1, "notepad".into()));
    // and the window follows
    assert!(!r.sees(Role::Button, "Editor") && !r.sees(Role::Button, "F5 Kopieren"));
    assert!(r.all(Role::TextInput, "").is_empty());
    r.text("abc"); // no command line: letters go nowhere
    assert_eq!(r.app.cmdline, "");
    let f = r.row("f.txt", 0);
    r.mouse(f, PointerButton::Secondary, 1);
    assert!(r.marked(0).is_empty());
    // the right button opens the menu instead
    assert!(matches!(&r.app.dlg, Dlg::Choice { title, .. } if title == "Datei"));
    r.key(Key::Escape, NONE);
    r.on("f.txt");
    r.key(Key::F8, NONE);
    assert!(crate::copydlg::delete_of(&r.app.dlg).is_some_and(|d| !d.1));
    r.key(Key::Escape, NONE);
    r.menu("Konfigurieren", "Einstellungen...");
    flip(&mut r, right, ("KB", "k, M, G mit einer"), "");
    r.click(Role::TreeItem, "Sprache", 0);
    r.click(Role::Button, "English", 0);
    // "Apply" takes over at once and leaves the window open, in the new language
    r.click(Role::Button, "Anwenden", 0);
    assert_eq!(state(&r), ([true, true, true, false, true, true, true], 3, String::new()));
    assert!(!r.app.de && r.sees(Role::Button, "F5 Copy") && r.sees(Role::Button, "Editor"));
    assert!(r.greyed("Apply") && r.sees(Role::TreeItem, "Language"));
    r.click(Role::Button, "Cancel", 0);
    assert!(r.calm() && !r.app.de);
    r.menu("Configuration", "Options...");
    r.click(Role::TreeItem, "Language", 0);
    r.click(Role::Button, "Deutsch", 0);
    r.click(Role::TreeItem, "Formats", 0);
    r.click(Role::ComboBox, "k, M, G with one", 0);
    r.click(Role::Button, "Bytes", 0);
    r.click(Role::Button, "OK", 0);
    assert!(r.app.de);
    assert_eq!(state(&r), fresh);

    // greyed controls wake up with their switch, and what a page's own button does shows next to OK
    r.menu("Konfigurieren", "Einstellungen...");
    r.click(Role::TreeItem, "Kopieren und Löschen", 0);
    assert!(r.greyed("Vorsichtig schreiben auf (* = alle):"));
    r.click(Role::CheckBox, "Automatisch das passende Verfahren wählen", 0);
    assert!(!r.greyed("Vorsichtig schreiben auf (* = alle):"));
    r.click(Role::TreeItem, "Tasten und Rückfragen", 0);
    let before = r.labels(Role::Label).len();
    r.click(Role::Button, "Vorhandene …", 0);
    assert_eq!(r.labels(Role::Label).len(), before + 1);
    r.key(Key::Escape, NONE);
    assert!(r.calm());
    assert_eq!(state(&r), fresh);

    // the button bar
    let standard = bars::standard(0);
    let reread = "Quelle neu einlesen";
    let conf_bar = |r: &mut Rig| r.menu("Konfigurieren", "Symbolleiste bearbeiten...");
    conf_bar(&mut r);
    assert!(!r.sees(Role::Button, "Nach vorn")); // the first one is chosen
    r.click(Role::Button, "Löschen", 0);
    r.click(Role::Button, "Abbrechen", 0);
    assert!(r.calm());
    assert!(r.app.bars[0] == standard);
    conf_bar(&mut r);
    r.click(Role::Button, "Löschen", 0);
    r.click(Role::Button, "OK", 0);
    assert!(r.calm());
    assert!(r.app.bars[0] == standard[1..]);
    assert!(!r.sees(Role::Button, reread));
    conf_bar(&mut r);
    r.click(Role::Button, "Standard", 0);
    r.click(Role::Button, "Nach hinten", 0);
    r.click(Role::Button, "OK", 0);
    assert!(r.app.bars[0][0].gap() && r.app.bars[0][1] == standard[0]);
    assert!(r.sees(Role::Button, reread));
    conf_bar(&mut r);
    r.click(Role::Button, "Standard", 0);
    r.click(Role::Button, "Anfügen", 0); // a gap after the first button
    r.click(Role::Button, "Nach vorn", 0);
    r.click(Role::Button, "OK", 0);
    assert_eq!(r.app.bars[0].len(), standard.len() + 1);
    assert!(r.app.bars[0][0].gap() && r.app.bars[0][1] == standard[0] && r.app.bars[0][2].gap());
    conf_bar(&mut r);
    r.click(Role::Button, "Standard", 0);
    r.click(Role::Button, "OK", 0);
    assert!(r.app.bars[0] == standard);
    r.click(Role::Button, reread, 0);
    assert!(r.calm());

    r.menu("Konfigurieren", "Position speichern");
    assert_eq!(r.said().0, "Position speichern");
    let pos = r.app.pos.unwrap();
    assert!(pos[0].is_nan() && pos[1].is_nan()); // no real window here
    assert_eq!(pos[2..], [1084.0, 761.0]);

    // the Start menu: the person's own commands
    r.menu("Starter", "Starter-Menü ändern...");
    assert!(r.sees(Role::Label, "Noch keine Einträge.") && !r.sees(Role::Button, "Hinzufügen"));
    r.fill(0, "Echo");
    r.fill(1, "echo %N");
    r.click(Role::Button, "Hinzufügen", 0);
    r.click(Role::Button, "Abbrechen", 0);
    assert!(r.calm() && r.app.starts.is_empty());
    r.menu("Starter", "Starter-Menü ändern...");
    r.fill(0, "Echo");
    r.fill(1, "echo %N");
    r.click(Role::Button, "Hinzufügen", 0);
    assert!(r.sees(Role::Button, "Echo   (echo %N)"));
    r.click(Role::Button, "OK", 0);
    assert_eq!(r.app.starts, [crate::favs::fav("Echo", "echo %N", "")]);
    // a name that would change the command is not handed to the system
    r.on("50%.txt");
    if cfg!(windows) {
        r.menu("Starter", "Echo");
        let (title, text) = r.said();
        assert!(title == "Fehler" && text.contains("nicht gestartet"), "{text}");
    } else {
        assert_eq!(r.app.fill("echo %N").unwrap(), "echo \"50%.txt\"");
    }
    r.menu("Starter", "Starter-Menü ändern...");
    r.click(Role::Button, "Echo   (echo %N)", 0);
    r.fill(0, "Echo2");
    r.click(Role::Button, "Ändern", 0);
    assert!(r.sees(Role::Button, "Echo2   (echo %N)"));
    r.click(Role::Button, "OK", 0);
    assert_eq!(r.app.starts[0][0], "Echo2");
    r.menu("Starter", "Starter-Menü ändern...");
    r.click(Role::Button, "Echo2   (echo %N)", 0);
    r.click(Role::Button, "Entfernen", 0);
    r.click(Role::Button, "OK", 0);
    assert!(r.calm() && r.app.starts.is_empty());
}

/// FTP against a server of our own on this computer; nothing leaves it.
#[test]
fn ftp_server_in_a_panel() {
    let (port, fs) = ftp::fake_server(&[
        ("/pub/readme.txt", "from the server".as_bytes()),
        ("/pub/docs/a.txt", "A".as_bytes()),
        ("/top.txt", "top".as_bytes()),
    ]);
    let on_server = |path: &str| fs.lock().unwrap().get(path).cloned();
    let file = |s: &str| Some(Some(s.as_bytes().to_vec()));
    let mut r = Rig::plain("ftp", &[("local/up.txt", "upload me"), ("local/updir/in.txt", "inner"), ("down/", "")]);
    r.go(1, "down");
    let at = |r: &Rig| r.app.panels[0].remote.clone().map(|x| x.1);
    let host = "127.0.0.1";
    // a server that is not on the usual port shows it
    let at_port = format!("{host}:{port}");

    r.menu("Netz", "FTP Verbindung trennen");
    assert_eq!(r.said(), pair("FTP", "Keine Verbindung."));
    r.key(Key::F, CTRL); // the list of connections, empty yet
    assert!(matches!(r.app.dlg, Dlg::Tool(_)) && r.sees(Role::Button, "Neue Verbindung..."));
    r.key(Key::Escape, NONE);
    assert!(r.calm());
    for label in ["FTP Verbinden", "FTP Neue Verbindung"] {
        r.click(Role::Button, label, 0); // button bar
        assert!(matches!(r.app.dlg, Dlg::Tool(_)));
        r.click(Role::Button, "Abbrechen", 0);
        assert!(r.calm());
    }

    // a new connection in the list, with the anonymous login; then it is connected from the list
    r.key(Key::F, CTRL);
    r.click(Role::Button, "Neue Verbindung...", 0);
    r.fill(0, "Test");
    r.fill(1, &format!("{host}:{port}"));
    r.click(Role::Button, "Ohne eigenes Konto (die E-Mail-Adresse dient als Passwort)", 0);
    r.click(Role::Button, "OK", 0);
    assert!(matches!(r.app.dlg, Dlg::Tool(_)), "back in the list");
    assert_eq!(r.app.ftps.len(), 1);
    assert_eq!(
        (r.app.ftps[0].name.as_str(), r.app.ftps[0].user.as_str(), r.app.ftps[0].port),
        ("Test", "anonymous", port)
    );
    r.click(Role::Button, &format!("Test   (anonymous@{host}:{port})"), 0);
    r.settle();
    r.click(Role::Button, "Verbinden", 0);
    r.wait();
    assert!(r.calm());
    assert_eq!(at(&r).as_deref(), Some("/"));
    assert_eq!(r.app.panels[0].shown(), format!("ftp://{at_port}/"));
    assert!(r.names(0).contains(&"pub") && r.names(0).contains(&"top.txt"), "{:?}", r.names(0));

    // moving about, looking into a file
    r.on("pub");
    r.key(Key::Enter, NONE);
    r.wait();
    assert_eq!(at(&r).as_deref(), Some("/pub"));
    assert_eq!(r.names(0), ["..", "docs", "readme.txt"]);
    r.on("readme.txt");
    r.key(Key::F3, NONE);
    r.wait();
    assert!(matches!(&r.app.dlg, Dlg::View(v) if v.lines() == ["from the server"]));
    r.key(Key::Escape, NONE);
    assert!(r.calm());

    // down from the server: a file, again with the question, a folder
    let down = format!("{}{SEP}", r.p("down").display());
    r.key(Key::F5, NONE);
    assert_eq!(r.input(), down);
    r.key(Key::Enter, NONE);
    r.wait();
    assert!(r.calm());
    assert_eq!(r.read("down/readme.txt"), "from the server");
    assert!(r.names(1).contains(&"readme.txt"));
    fs.lock().unwrap().insert("/pub/readme.txt".into(), Some(b"v2".to_vec()));
    r.key(Key::F5, NONE);
    r.key(Key::Enter, NONE);
    r.asked();
    r.click(Role::Button, "Überspringen", 0);
    r.wait();
    assert!(r.calm());
    assert_eq!(r.read("down/readme.txt"), "from the server");
    r.key(Key::F5, NONE);
    r.key(Key::Enter, NONE);
    r.asked();
    r.click(Role::Button, "Überschreiben", 0);
    r.wait();
    assert_eq!(r.read("down/readme.txt"), "v2");
    r.on("docs");
    r.key(Key::F5, NONE);
    r.key(Key::Enter, NONE);
    r.wait();
    assert_eq!(r.read("down/docs/a.txt"), "A");
    assert!(!r.has("down/readme.txt.part"));

    // up to the server from the other panel
    r.key(Key::Tab, NONE);
    r.go(1, "local");
    r.on("up.txt");
    r.key(Key::F5, NONE);
    assert_eq!(r.input(), format!("ftp://{at_port}/pub/"));
    r.key(Key::Enter, NONE);
    r.wait();
    assert!(r.calm());
    assert_eq!(on_server("/pub/up.txt"), file("upload me"));
    assert!(r.names(0).contains(&"up.txt"));
    r.on("updir");
    r.key(Key::F5, NONE);
    r.key(Key::Enter, NONE);
    r.wait();
    assert_eq!(on_server("/pub/updir"), Some(None));
    assert_eq!(on_server("/pub/updir/in.txt"), file("inner"));
    std::fs::write(r.p("local/up.txt"), "second").unwrap();
    r.on("up.txt");
    r.key(Key::F5, NONE);
    r.key(Key::Enter, NONE);
    r.asked();
    r.click(Role::Button, "Überspringen", 0);
    r.wait();
    assert_eq!(on_server("/pub/up.txt"), file("upload me"));
    r.key(Key::F5, NONE);
    r.key(Key::Enter, NONE);
    r.asked();
    r.click(Role::Button, "Überschreiben", 0);
    r.wait();
    assert_eq!(on_server("/pub/up.txt"), file("second"));

    // on the server: new folder, rename, delete
    r.key(Key::Tab, NONE);
    r.key(Key::F7, NONE);
    assert!(matches!(r.app.dlg, Dlg::Input { ask: Ask::FtpMkDir, .. }));
    r.text("made");
    r.key(Key::Enter, NONE);
    r.wait();
    assert!(r.calm());
    assert_eq!((on_server("/pub/made"), r.cur(0)), (Some(None), "made"));
    r.key(Key::F6, SHIFT);
    r.fill(0, "renamed");
    r.key(Key::Enter, NONE);
    r.wait();
    assert!(r.calm());
    assert_eq!((on_server("/pub/made"), on_server("/pub/renamed")), (None, Some(None)));
    assert_eq!(r.cur(0), "renamed");
    r.on("updir");
    r.key(Key::F8, NONE);
    assert!(matches!(&r.app.dlg, Dlg::Confirm { title, .. } if title == "Löschen"));
    r.click(Role::Button, "Nein", 0);
    assert_eq!(on_server("/pub/updir/in.txt"), file("inner"));
    r.key(Key::F8, NONE);
    r.click(Role::Button, "Ja", 0);
    r.wait();
    assert!(r.calm());
    assert!(!fs.lock().unwrap().keys().any(|k| k.starts_with("/pub/updir")));
    assert!(!r.names(0).contains(&"updir"));
    r.key(Key::F5, ALT); // no archives on a server
    assert_eq!(r.said(), pair("FTP", "Das geht auf einem FTP-Server nicht."));
    r.on("..");
    r.key(Key::Enter, NONE);
    r.wait();
    assert_eq!((at(&r).as_deref(), r.cur(0)), (Some("/"), "pub"));
    r.key(Key::Backspace, NONE);
    assert_eq!(at(&r).as_deref(), Some("/"));

    // leaving, and back through the list of remembered connections
    r.key(Key::F, CTRL | SHIFT);
    assert!(at(&r).is_none() && r.app.link().is_none());
    assert_eq!(r.dir(0), r.base);
    assert!(r.names(0).contains(&"local"));
    r.key(Key::F, CTRL);
    assert!(matches!(r.app.dlg, Dlg::Tool(_)));
    r.click(Role::Button, &format!("Test   (anonymous@{host}:{port})"), 0);
    r.settle();
    r.click(Role::Button, "Verbinden", 0);
    r.wait();
    assert_eq!(at(&r).as_deref(), Some("/"));
    r.menu("Netz", "FTP Verbindung trennen");
    assert!(r.calm() && at(&r).is_none());

    // nobody answers: an error; the quick connection is not kept in the list
    let closed = std::net::TcpListener::bind((host, 0)).unwrap().local_addr().unwrap().port();
    r.key(Key::N, CTRL);
    r.fill(0, &format!("ftp://{host}:{closed}"));
    r.click(Role::Button, "OK", 0);
    r.wait();
    assert_eq!(r.said().0, "Fehler");
    assert!(at(&r).is_none() && r.app.ftps.len() == 1);

    // the saved connection is deleted again, after the question
    r.key(Key::F, CTRL);
    r.click(Role::Button, &format!("Test   (anonymous@{host}:{port})"), 0);
    r.settle();
    r.click(Role::Button, "Löschen", 0);
    assert!(matches!(&r.app.dlg, Dlg::Confirm { title, .. } if title == "Verbindung löschen"));
    r.click(Role::Button, "Ja", 0);
    assert!(r.app.ftps.is_empty());
    r.key(Key::Escape, NONE); // the list is back in front
    assert!(r.calm());
}

#[test]
fn a_setting_is_found_by_its_words() {
    let mut r = Rig::new("find-setting", &[("a.txt", "")]);
    let page = |r: &Rig| match &r.app.dlg {
        Dlg::Options(w) => w.page,
        _ => panic!("no settings"),
    };
    r.menu("Konfigurieren", "Einstellungen...");
    let start = page(&r);
    r.key(Key::F, CTRL);
    r.text("papierkorb ENTF");
    // the pages give way to what was found; nothing moves before a hit is taken
    assert!(!r.sees(Role::TreeItem, "Sprache") && page(&r) == start);
    r.key(Key::Enter, NONE);
    assert_eq!(page(&r), conf::page_of("kopieren"));
    // Escape ends the search first, then it closes the window
    r.key(Key::Escape, NONE);
    assert!(r.sees(Role::TreeItem, "Sprache") && page(&r) == conf::page_of("kopieren"));
    r.key(Key::F, CTRL);
    r.text("rar");
    r.click(Role::TreeItem, "RAR – Programme zum Packen", 0);
    assert_eq!(page(&r), conf::page_of("packer"));
    // the hit far down on the page is in view
    let field = r.find(Role::Button, "Packprogramme eintragen …", 0).expect("in view").1;
    assert!(field.bottom() < 761.0);
    r.key(Key::A, CTRL);
    r.text("gibtsnicht");
    assert!(r.sees(Role::Label, "Nichts gefunden."));
    r.key(Key::Escape, NONE);
    r.key(Key::Escape, NONE);
    assert!(r.calm());
}

#[test]
fn settings_survive_a_restart() {
    // the settings file goes to a folder of its own, the person's real one stays untouched
    let cfg = std::env::temp_dir().join(format!("twin-panel-e2e-conf-{}", std::process::id()));
    let data = cfg.join("data");
    std::fs::create_dir_all(data.join("x")).unwrap();
    let var = if cfg!(windows) { "APPDATA" } else { "XDG_CONFIG_HOME" };
    let old = std::env::var_os(var);
    std::env::set_var(var, &cfg);
    let mut r = Rig::with(App::new(None), data.clone());
    r.go(0, "x");
    r.menu("Konfigurieren", "Sprache: English");
    r.menu("Show", "Show what is hidden");
    let all = folder::read(&folder::usual().unwrap()).unwrap();
    let hist = |l: &&str| l.starts_with("hist");
    let conf: String = all.lines().filter(|l| !hist(l)).map(|l| format!("{l}\n")).collect();
    assert!(all.lines().any(|l| l == format!("hist0={}", data.display())), "{all}");
    let want = format!("hidden=1\nlang=en\nleft={}\nright={}\n", data.join("x").display(), data.display());
    assert_eq!(conf, want);
    let again = App::new(None);
    assert!(!again.de && again.hidden);
    assert_eq!(again.panels[0].hist.last(), Some(&data.join("x")));
    assert!(again.panels[0].hist.contains(&data)); // the folders seen before are kept
    assert_eq!((&again.panels[0].dir, &again.panels[1].dir), (&data.join("x"), &data));

    // everything else that is kept: list style, tabs, arrangement, options, bar, favourites, starter, servers
    r.key(Key::F1, CTRL);
    r.key(Key::T, CTRL);
    r.app.vertical = true;
    for (k, v) in [
        ("ansicht.zeige_eckige_klammern", "0"),
        ("format.groesse_liste", "2"),
        ("viewer.editor", "my editor"),
        ("farben.text", "#102030"),
        ("ignorier.liste", "*.bak\nthumbs.db"),
    ] {
        r.app.set.set(k, v);
    }
    r.app.set.set_recs("cols", &[["Mine", "Bytes", "90", "1", "4"].map(String::from).to_vec()]);
    r.app.pos = Some([10.0, 20.0, 900.0, 700.0]);
    r.app.bars[0] = bars::from_ids(&[17, 255, 0]);
    r.app.bars[1].push(bars::Btn {
        cmd: "notepad.exe".into(),
        par: "%N".into(),
        tip: "Notes".into(),
        show: 2,
        ..Default::default()
    });
    r.app.hot = vec![crate::favs::fav("Data", &data.display().to_string(), "")];
    r.app.starts = vec![crate::favs::fav("Echo", "echo %N", "")];
    r.app.bars[2].push(bars::Btn { cmd: "notepad".into(), name: "em_new".into(), ..Default::default() });
    r.app.ftps = vec![crate::ftpdlg::Entry {
        name: "Test".into(),
        host: "example.org".into(),
        port: 2121,
        user: "me".into(),
        passive: true,
        keep_secs: 90,
        ..Default::default()
    }];
    (r.app.panels[0].x.lock, r.app.panels[0].x.title) = (1, "Mine".into());
    // the order, the cursor and the view of the other tab, and a window that fills the screen
    (r.app.panels[0].sort, r.app.panels[0].x.more) = ((2, true), vec![(1, false)]);
    std::fs::write(data.join("x/f.txt"), "1").unwrap();
    r.app.reload();
    r.app.panels[0].cursor = r.app.panels[0].entries.len() - 1;
    let at = r.app.panels[0].cur().unwrap().name.clone();
    (r.app.tabs[0][0].mode, r.app.tabs[0][0].sort, r.app.x.maxed) = (3, (3, true), true);
    r.app.save_conf();
    let conf = folder::read(&folder::usual().unwrap()).unwrap();
    assert!(conf.lines().any(|l| l == format!("ftp={}", r.app.ftps[0].line())), "{conf}");
    assert!(conf.lines().any(|l| l.starts_with("ftp=Test\texample.org\t2121\tme\t1\t")), "{conf}");
    let again = App::new(None);
    assert_eq!((again.panels[0].sort, &again.panels[0].x.more), ((2, true), &vec![(1, false)]));
    assert_eq!((again.panels[0].cur().unwrap().name.as_str(), again.x.maxed), (at.as_str(), true));
    assert!(at != "..");
    assert_eq!((again.tabs[0][0].mode, again.tabs[0][0].sort), (3, (3, true)));
    assert_eq!((again.panels[0].mode, again.panels[1].mode, again.vertical), (1, 0, true));
    assert_eq!((again.tabs[0].len(), again.tab[0], again.tabs[1].len()), (2, 1, 0));
    assert_eq!((again.panels[0].x.lock, again.panels[0].x.title.as_str(), again.tabs[0][0].x.lock), (1, "Mine", 0));
    let o = &again.opts;
    assert_eq!((o.brackets, o.trash, o.size_fmt, o.editor.as_str()), (false, true, 2, "my editor"));
    assert!(again.set == r.app.set);
    assert_eq!(again.panels[0].list.views.sets[0].1[0].width, 90.0);
    assert_eq!(again.set.get("ignorier.liste"), "*.bak\nthumbs.db");

    // a settings file written by the earlier, small settings window still counts
    // the connection lines of the first versions (4 fields: passive; 5 fields: the flag) still read
    let old_lines = "lang=de\nhidden=0\ntrash=0\nrmb=0\nbrackets=0\nshowbar=0\nshowcmd=0\nshowfkeys=0\nsizefmt=2\neditor=ed\nset.no.such=1\nset.layout.ordner_tabs=7\nftp=Alt\texample.org\t21\tme\nftp=Neu\texample.org\t2121\tme\t0\n";
    std::fs::write(folder::usual().unwrap(), old_lines).unwrap();
    let old_app = App::new(None);
    assert_eq!(
        old_app.ftps.iter().map(|e| (e.name.as_str(), e.port, e.passive)).collect::<Vec<_>>(),
        [("Alt", 21, true), ("Neu", 2121, false)]
    );
    let o = old_app.opts;
    assert!(!(o.trash || o.rmb || o.brackets || o.show_bar || o.show_cmd || o.show_fkeys));
    assert_eq!((o.size_fmt, o.editor.as_str()), (3, "ed"));
    assert_eq!(again.pos, Some([10.0, 20.0, 900.0, 700.0]));
    assert!(again.bars == r.app.bars && again.bars[0].len() == 3 && again.bars[1].len() == bars::standard(1).len() + 1);
    assert_eq!((&again.hot, &again.starts), (&r.app.hot, &r.app.starts));
    assert_eq!(again.ftps, r.app.ftps);

    // clearing the history leaves neither a folder nor a typed word, on the other tabs and in the file neither
    r.go(0, "");
    crate::form::remember(&mut r.app.set, "find.name", "secret words");
    assert!(!r.app.x.often.is_empty() && r.app.panels[0].hist.len() > 1);
    let mut win = crate::conf::Win::new(r.app.set.clone(), 0);
    r.app.conf_push(&mut win, "verlauf.verlauf_loeschen");
    assert_eq!(win.note, "The history is cleared.");
    assert!(r.app.x.often.is_empty() && crate::form::history(&r.app.set, "find.name").is_empty());
    assert!(r.app.panels.iter().chain(r.app.tabs.iter().flatten()).all(|p| p.hist == [p.dir.clone()]));
    assert!(!std::fs::read_to_string(folder::usual().unwrap()).unwrap().contains("secret words"));
    match old {
        Some(v) => std::env::set_var(var, v),
        None => std::env::remove_var(var),
    }
    drop(r);
    let _ = std::fs::remove_dir_all(&cfg);
}

/// Commands by their name, the keys that came with them, and what folder tabs do beyond open and close.
#[test]
fn named_commands_and_tab_locks() {
    let files = [("one/", ""), ("two/", ""), ("a.txt", "a"), ("b.md", "b"), ("c.txt", "c")];
    let mut r = Rig::plain("named", &files);
    let base = r.base.clone();
    let home = base.file_name().unwrap().to_string_lossy().into_owned();
    fn cmd(r: &mut Rig, line: &str) {
        r.text(line);
        r.key(Key::Enter, NONE);
    }

    // list style and sorting by the name of the command; a command can name its side
    cmd(&mut r, "cm_SrcShort");
    assert_eq!(r.app.panels[0].mode, 1);
    cmd(&mut r, "cm_SrcLong");
    assert_eq!(r.app.panels[0].mode, 0);
    let before = (r.app.panels[0].sort, r.app.panels[1].sort);
    cmd(&mut r, "cm_RightByExt");
    assert_eq!((r.app.active, r.app.panels[0].sort), (0, before.0));
    assert_ne!(r.app.panels[1].sort, before.1);
    cmd(&mut r, "cm_GoToFirstFile");
    assert_eq!(r.cur(0), "a.txt");
    cmd(&mut r, "cm_CopySrcPathToClip");
    assert!(r.copied.last().unwrap().eq_ignore_ascii_case(&base.display().to_string()));
    cmd(&mut r, "cm_Nothing");
    assert!(r.said().1.contains("Diesen Befehl gibt es nicht"));
    cmd(&mut r, "cm_Register"); // what is not built says so
    assert_eq!(r.said().0, "Hinweis");
    cmd(&mut r, "SELECTFILES *.txt");
    assert_eq!(r.marked(0), ["a.txt", "c.txt"]);
    cmd(&mut r, "SAVESELECTION sel.lst");
    assert_eq!(r.read("sel.lst"), "a.txt\r\nc.txt\r\n");
    std::fs::remove_file(r.p("sel.lst")).unwrap();
    r.key(Key::R, CTRL);
    r.key(Key::Minus, CTRL | SHIFT);
    assert!(r.marked(0).is_empty());

    // only these files; back to all of them
    r.key(Key::F12, CTRL);
    assert_eq!(r.input(), "*.*");
    r.fill(0, "*.md");
    r.key(Key::Enter, NONE);
    assert_eq!(r.names(0), ["..", "one", "two", "b.md"]);
    r.key(Key::F10, CTRL);
    assert_eq!(r.names(0).len(), 6);

    // a locked tab keeps its folder: going elsewhere opens a tab; its star and its own name show
    let tabs = |r: &Rig| (r.app.tabs[0].len(), r.app.tab[0]);
    r.key(Key::T, CTRL);
    cmd(&mut r, "cm_SetTabOptionPathLocked");
    assert_eq!(r.labels(Role::Tab), [home.clone(), format!("*{home}")]);
    r.go(0, "one");
    assert_eq!((tabs(&r), r.dir(0)), ((3, 2), r.p("one")));
    r.click(Role::Tab, &format!("*{home}"), 0);
    assert_eq!((tabs(&r), r.dir(0)), ((3, 1), base.clone()));
    cmd(&mut r, "cm_RenameTab");
    r.fill(0, "Mine");
    r.key(Key::Enter, NONE);
    assert_eq!(r.labels(Role::Tab), [home.as_str(), "*Mine", "one"]);
    r.set("tabs.gesperrte_tabs_mit", "0");
    assert_eq!(r.labels(Role::Tab), [home.as_str(), "Mine", "one"]);

    // Ctrl+Tab as the settings want it: the list of tabs, or back to the tab before
    r.set("tabs.strg_tab_oeffnet", "1");
    r.key(Key::Tab, CTRL);
    assert!(crate::form::state::<crate::lists::ListWin>(&mut r.app.dlg).is_some_and(|w| w.rows.len() == 3));
    r.key(Key::Escape, NONE);
    r.set("tabs.strg_tab_oeffnet", "0");
    r.set("tabs.strg_tab_zum", "1");
    r.click(Role::Tab, "one", 0);
    r.click(Role::Tab, &home, 0);
    r.key(Key::Tab, CTRL);
    assert_eq!(tabs(&r), (3, 2));
    r.key(Key::Tab, CTRL);
    assert_eq!(tabs(&r), (3, 0));

    // closing all the others spares the locked one
    r.set("tabs.bestaetigen_von_alle", "0");
    cmd(&mut r, "cm_CloseAllTabs");
    assert_eq!(tabs(&r), (2, 0));
    assert_eq!(r.labels(Role::Tab), [home.as_str(), "Mine"]);
    r.click(Role::Tab, "Mine", 0);
    cmd(&mut r, "cm_SetTabOptionNormal");
    r.click(Role::Tab, &home, 0);
    cmd(&mut r, "cm_CloseAllTabs");
    assert_eq!(tabs(&r), (0, 0));

    // tabs on several rows when the strip is full
    for _ in 0..14 {
        r.key(Key::T, CTRL);
    }
    let top =
        |r: &Rig| r.all(Role::Tab, &home).iter().map(|t| t.1.top() as i32).collect::<std::collections::BTreeSet<_>>();
    assert_eq!(top(&r).len(), 1);
    r.set("tabs.tabs_auf_mehreren", "1");
    assert!(top(&r).len() > 1, "{:?}", top(&r));
}

/// Columns of the user's own, view modes, and the rules that put a view mode on by folder: made in the settings window, then used.
#[test]
fn own_columns_view_modes_and_rules() {
    let files =
        [("pics/a.jpg", "1"), ("pics/bb.jpg", "22222"), ("docs/x.txt", "x"), ("n.txt", "abc"), ("long-name.md", "z")];
    let mut r = Rig::plain("modes", &files);
    fn cmd(r: &mut Rig, line: &str) {
        r.text(line);
        r.key(Key::Enter, NONE);
    }
    // the OK of the small window in front of the settings; the settings' own OK is 92 wide
    fn front_ok(r: &mut Rig) {
        let ok = r.all(Role::Button, "OK").into_iter().find(|b| b.1.width() != 92.0).expect("the small window's OK");
        r.act(ok.0, Action::Click, None);
    }
    // a button of the settings: the button bar above may carry the same words
    fn low(r: &mut Rig, label: &str) {
        let b = *r.all(Role::Button, label).last().unwrap_or_else(|| panic!("no button {label:?}"));
        r.act(b.0, Action::Click, None);
    }
    fn win(r: &Rig) -> &conf::Win {
        match &r.app.dlg {
            Dlg::Options(w) => w,
            _ => panic!("the settings are not open"),
        }
    }

    // without any, the command says where they are made
    cmd(&mut r, "cm_SrcCustomView1");
    assert!(r.said().1.contains("Einstellungen - Spalten"));

    // a set of columns: the length of the name, and date with time
    cmd(&mut r, "cm_CustomColumnDlg");
    assert_eq!(win(&r).page, conf::page_of("spalten"));
    low(&mut r, "Bearbeiten");
    assert!(win(&r).note.contains("Erst einen Eintrag"));
    low(&mut r, "Neu");
    front_ok(&mut r); // no name yet: the window stays
    assert!(win(&r).front.is_some() && win(&r).note.contains("Namen"));
    r.fill(0, "Maße");
    r.click(Role::ComboBox, "Größe", 0);
    low(&mut r, "Länge des Namens");
    low(&mut r, "Spalte hinzufügen");
    front_ok(&mut r);
    let want = ["Maße", "Länge des Namens", "80", "1", "14", "Datum und Zeit", "110", "0", "1"];
    assert_eq!(win(&r).set.recs("cols"), [want.map(String::from).to_vec()]);
    low(&mut r, "Duplizieren");
    assert_eq!(win(&r).set.recs("cols").len(), 2);
    low(&mut r, "Löschen");
    assert_eq!(win(&r).set.recs("cols").len(), 1);
    r.click(Role::Button, "OK", 0);
    assert!(r.calm());
    assert_eq!(r.app.panels[0].list.views.sets.len(), 1);

    // the list shows them; a click on a column's head orders by it
    cmd(&mut r, "cm_SrcCustomView1");
    assert_eq!(r.app.panels[0].mode, 4);
    assert!(r.sees(Role::ColumnHeader, "Länge des Namens") && r.sees(Role::ColumnHeader, "Datum und Zeit"));
    r.click(Role::ColumnHeader, "Länge des Namens", 0);
    assert_eq!(r.names(0), ["..", "docs", "pics", "n.txt", "long-name.md"]);
    r.click(Role::ColumnHeader, "Länge des Namens", 0);
    assert_eq!(r.names(0), ["..", "docs", "pics", "long-name.md", "n.txt"]);
    cmd(&mut r, "cm_SrcSortByCol2");
    assert_eq!(r.app.panels[0].sort, (10, false));
    cmd(&mut r, "cm_SrcSortByCol1");
    assert_eq!(r.app.panels[0].sort.0, 0);
    cmd(&mut r, "cm_SrcLong");
    assert_eq!(r.app.panels[0].mode, 0);
    cmd(&mut r, "OPENCUSTOMVIEW maße");
    assert_eq!(r.app.panels[0].mode, 4);
    cmd(&mut r, "cm_SrcLong");

    // a view mode: these columns, biggest file last, a black tab with a picture
    cmd(&mut r, "cm_SrcViewModeList");
    assert!(matches!(&r.app.dlg, Dlg::Choice { title, .. } if title == "Ansicht"));
    r.key(Key::Escape, NONE);
    r.app.conf_open("modus");
    r.settle();
    assert!(r.greyed("Ansicht löschen …"));
    low(&mut r, "Neue Ansicht …");
    r.text("Bilder");
    r.key(Key::Enter, NONE);
    assert!(win(&r).front.is_none());
    assert_eq!(win(&r).sel[1], 1);
    assert!(!r.greyed("Ansicht löschen …"));
    r.click(Role::ComboBox, "Unverändert", 0);
    low(&mut r, "Maße");
    r.click(Role::ComboBox, "Unverändert", 0);
    low(&mut r, "Größe");
    r.click(Role::ComboBox, "Standard", 0);
    low(&mut r, "Schwarz");
    r.click(Role::Button, "Auswählen …", 0);
    low(&mut r, "Kurz");
    r.click(Role::Button, "+", 0);
    low(&mut r, "Name, absteigend");
    let want = ["Bilder", "6", "3", "", "-name", "1", "", "", "", "", "2"];
    assert_eq!(win(&r).set.recs("modes")[1], want.map(String::from));
    r.click(Role::Button, "OK", 0);
    cmd(&mut r, "cm_SrcViewMode1");
    let p = &r.app.panels[0];
    assert_eq!((p.mode, p.sort, p.x.vmode, p.x.cols), (4, (2, false), 1, 0));
    assert_eq!(r.names(0), ["..", "docs", "pics", "long-name.md", "n.txt"]);
    cmd(&mut r, "cm_SrcViewMode7");
    assert!(r.said().1.contains("Ansicht"));
    cmd(&mut r, "cm_SrcViewMode0");
    cmd(&mut r, "cm_SrcLong");
    assert_eq!((r.app.panels[0].mode, r.app.panels[0].x.vmode), (0, 0));

    // a rule: folders with pictures get that mode
    r.app.conf_open("automodus");
    r.settle();
    assert!(r.greyed("Bedingung hinzufügen"));
    low(&mut r, "Neue Regel …");
    r.text("Fotos");
    r.key(Key::Enter, NONE);
    r.fill(0, "*pics*");
    r.fill(1, "*.jpg");
    r.click(Role::ComboBox, "<Standard>", 0);
    low(&mut r, "Bilder");
    low(&mut r, "Bedingung hinzufügen");
    assert_eq!(win(&r).set.recs("rules")[0].len(), 6);
    low(&mut r, "Letzte Bedingung entfernen");
    r.click(Role::CheckBox, "Beim Öffnen eines Ordners die passende Ansicht einschalten", 0);
    let want = ["Fotos", "1", "*pics*", "*.jpg"];
    assert_eq!(win(&r).set.recs("rules"), [want.map(String::from).to_vec()]);
    r.click(Role::Button, "OK", 0);
    r.go(0, "docs");
    assert_eq!((r.app.panels[0].mode, r.app.panels[0].x.vmode), (0, 0));
    r.go(0, "pics");
    assert_eq!((r.app.panels[0].mode, r.app.panels[0].x.vmode), (4, 1));
    assert_eq!(r.names(0), ["..", "a.jpg", "bb.jpg"]);
    cmd(&mut r, "cm_ToggleAutoViewModeSwitch");
    assert!(!r.app.panels[0].list.views.auto);

    // deleting the columns leaves the mode with the list as it is
    r.app.conf_open("spalten");
    r.settle();
    low(&mut r, "Löschen");
    assert_eq!(win(&r).set.recs("modes")[1][1], "0");
    r.key(Key::Escape, NONE);
    assert_eq!(r.app.set.recs("cols").len(), 1);

    // a file chooser for the fields that hold a program or file
    r.app.conf_open("viewer");
    r.settle();
    low(&mut r, "Suchen …");
    assert!(win(&r).front.is_some());
    low(&mut r, "bb.jpg");
    assert!(win(&r).front.is_none());
    let picked = r.p("pics/bb.jpg").display().to_string();
    assert!(win(&r).set.lines().iter().any(|l| l.1 == picked), "{picked}");
    r.key(Key::Escape, NONE);
}

/// Icons, tab stops, colours by file type, the dark mode and the other colours: set, then seen in what the lists draw with.
#[test]
fn look_settings_reach_the_lists() {
    let mut r = Rig::plain("look", &[("a.txt", "1"), ("b.md", "22"), ("run.exe", ""), ("sub/x", "")]);
    fn low(r: &mut Rig, label: &str) {
        let b = *r.all(Role::Button, label).last().unwrap_or_else(|| panic!("no button {label:?}"));
        r.act(b.0, Action::Click, None);
    }
    fn win(r: &Rig) -> &conf::Win {
        match &r.app.dlg {
            Dlg::Options(w) => w,
            _ => panic!("the settings are not open"),
        }
    }
    // bigger icons make higher rows
    r.set("symbole.groesse", "32x32");
    assert_eq!((r.app.opts.m.icon, r.app.opts.m.row), (32.0, 33.0));
    r.set("symbole.groesse", "16x16");
    // tab stops from the left edge instead of the right
    let fit = more::stops(&r.app.opts, 0.0, 500.0).attr;
    r.set("format.tabs_an_fensterbreite", "0");
    let fixed = more::stops(&r.app.opts, 0.0, 500.0);
    assert!(fit > 430.0 && fixed.attr != fit && fixed.date < fixed.attr);

    // colours by file type: the table in front of the settings
    r.set("farben.nach_typ", "1");
    r.app.conf_open("farben");
    r.settle();
    low(&mut r, "Festlegen …");
    assert!(win(&r).front.is_some());
    low(&mut r, "Zeile hinzufügen");
    r.fill(0, "*.txt");
    r.fill(1, "#ff0000");
    let ok = r.all(Role::Button, "OK").into_iter().find(|b| b.1.width() != 92.0).expect("the table's OK");
    r.act(ok.0, Action::Click, None);
    assert_eq!(win(&r).set.recs("types"), [vec!["*.txt".to_string(), "#ff0000".to_string()]]);
    r.click(Role::Button, "OK", 0);
    assert!(r.calm());
    assert_eq!(r.app.opts.m.types, [("*.txt".to_string(), rgb(255, 0, 0))]);
    let e = r.app.panels[0].entries.iter().find(|e| e.name == "a.txt").unwrap().clone();
    assert_eq!(more::row_colors(&r.app.opts, 0, &e, false).1, rgb(255, 0, 0));

    // the dark mode: the window's colours and the list's standard colours turn
    assert!(!more::pal().dark);
    r.set("farben.dunkel", "1");
    r.settle();
    // look: a test
    assert!(more::pal().dark && r.app.opts.look.back == more::pal().paper && more::pal().paper != Color32::WHITE);
    r.text("cm_DisableDarkMode");
    r.key(Key::Enter, NONE);
    r.settle();
    // look: a test
    assert!(!more::pal().dark && r.app.opts.look.back == Color32::WHITE);
    // "other colours": the background of the active side's path line, and the tips
    r.set("farben.andere_farbe", "21=#00ff00,27=#010203");
    r.settle();
    assert_eq!((more::pal().bar[0].0, more::other(27)), (rgb(0, 255, 0), Some(rgb(1, 2, 3))));
}

/// The settings wired last: a menu file, redefined keys and aliases, the history list, sounds, the ignore file,
/// and the mouse that drags files and draws a rubber band.
#[test]
fn own_menu_keys_history_and_dragging() {
    let mut r =
        Rig::plain("wired", &[("a.txt", "1"), ("b.txt", "22"), ("c.txt", "333"), ("sub/deep/x", ""), ("to/", "")]);
    fn low(r: &mut Rig, label: &str) {
        let b = *r.all(Role::Button, label).last().unwrap_or_else(|| panic!("no button {label:?}"));
        r.act(b.0, Action::Click, None);
    }
    fn win(r: &mut Rig) -> &mut conf::Win {
        match &mut r.app.dlg {
            Dlg::Options(w) => w,
            _ => panic!("the settings are not open"),
        }
    }
    fn cmd(r: &mut Rig, line: &str) {
        r.text(line);
        r.key(Key::Enter, NONE);
    }
    /// Press at `from`, move to `to`; the button stays down.
    fn drag(r: &mut Rig, from: Pos2, to: Pos2) {
        for _ in 0..24 {
            r.run(vec![], NONE);
        }
        r.run(vec![Event::PointerMoved(from)], NONE);
        r.run(
            vec![Event::PointerButton { pos: from, button: PointerButton::Primary, pressed: true, modifiers: NONE }],
            NONE,
        );
        for q in [from + vec2(12.0, 3.0), from + (to - from) / 2.0, to, to] {
            r.run(vec![Event::PointerMoved(q)], NONE);
        }
    }
    fn release(r: &mut Rig, at: Pos2) {
        r.run(
            vec![Event::PointerButton { pos: at, button: PointerButton::Primary, pressed: false, modifiers: NONE }],
            NONE,
        );
        r.settle();
        r.run(vec![Event::PointerGone], NONE);
    }

    // a menu file takes the place of the built-in menu
    std::fs::write(r.p("my.mnu"), "POPUP \"&Meins\"\n MENUITEM \"Alles markieren\\tStrg+A\", cm_SelectAll\n MENUITEM SEPARATOR\n MENUITEM \"Hoch\", cd ..\nEND_POPUP\n").unwrap();
    let file = r.p("my.mnu").display().to_string();
    r.set("sprache.menuedatei", &file);
    assert!(r.sees(Role::MenuItem, "Meins") && !r.sees(Role::MenuItem, "Dateien"));
    r.menu("Meins", "Alles markieren");
    assert!(r.marked(0).contains(&"a.txt"));
    r.mark(&[]);
    r.set("sprache.menuedatei", "");
    assert!(r.sees(Role::MenuItem, "Dateien") && !r.sees(Role::MenuItem, "Meins"));
    std::fs::remove_file(r.p("my.mnu")).unwrap();
    r.app.reload();
    // "Bearbeiten" writes the built-in menu as a file to start from
    r.app.conf_open("sprache");
    r.settle();
    low(&mut r, "Menü bearbeiten");
    let own = win(&mut r).set.get("sprache.menuedatei").to_string();
    assert_eq!(wired::load_menu(&own).map(|m| m.len()), Some(MENUS.len()), "{own}");
    let _ = std::fs::remove_file(&own);
    r.key(Key::Escape, NONE);

    // Ctrl+F5 gets another command on the page "Tasten und Rückfragen"
    r.app.conf_open("diverses");
    r.settle();
    assert!(r.greyed("Speichern"));
    r.click(Role::CheckBox, "Strg", 0);
    win(&mut r).put("diverses.taste", "4".into());
    r.settle();
    r.fill(0, "cm_SelectAll");
    low(&mut r, "Speichern");
    assert_eq!(
        win(&mut r).set.recs("keys"),
        [vec!["CTRL+F5".to_string(), "cm_SelectAll".to_string(), String::new()]],
        "{}",
        win(&mut r).note
    );
    // the list of definitions brings one back into the form
    win(&mut r).put("diverses.taste", "5".into());
    assert_eq!(win(&mut r).wired_val("diverses.befehl"), Some(String::new()));
    low(&mut r, "Vorhandene …");
    assert!(win(&mut r).front.is_some());
    win(&mut r).front = None;
    // the sounds: one file per kind of work
    low(&mut r, "Töne auswählen …");
    assert!(
        matches!(&win(&mut r).front, Some(confx::Front::Pick { items, .. }) if items.len() == 6 && items[0] == "Kopieren: –")
    );
    win(&mut r).front = None;
    win(&mut r).put("sound.0", "ding.wav".into());
    r.click(Role::Button, "OK", 0);
    assert!(r.calm());
    assert_eq!(r.app.set.free("sound.0"), "ding.wav");
    // the form's own fields never reach the settings
    assert_eq!((r.app.set.get("diverses.strg"), r.app.set.get("diverses.taste")), ("0", ""));
    r.key(Key::F5, CTRL);
    assert!(r.calm() && r.marked(0).contains(&"b.txt"));
    r.mark(&[]);
    // an alias stands for a command in the command line
    r.app.set.set_recs("alias", &[vec!["alle".to_string(), "cm_SelectAll".to_string()]]);
    r.app.opts_changed();
    cmd(&mut r, "alle");
    assert!(r.marked(0).contains(&"c.txt"));
    r.mark(&[]);

    // the history: thinned out, folders only passed on the way down are left out
    r.go(0, "sub");
    r.go(0, "sub/deep");
    r.go(0, "to");
    let options = |r: &mut Rig| {
        let w = crate::form::state::<crate::lists::ListWin>(&mut r.app.dlg).expect("a list to choose from");
        w.rows.iter().map(|o| o.rsplit(SEP).next().unwrap_or("").to_string()).collect::<Vec<_>>()
    };
    cmd(&mut r, "cm_DirectoryHistory");
    assert_eq!(options(&mut r)[..2], ["to", "deep"]);
    r.key(Key::Escape, NONE);
    cmd(&mut r, "cm_DirectoryHistoryNoThinning");
    assert_eq!(options(&mut r)[..3], ["to", "deep", "sub"]);
    r.key(Key::Escape, NONE);
    assert!(r.app.x.often.iter().any(|o| o.0 == r.p("sub/deep") && o.1 == 1));

    // dragging a file to the other panel asks like F5; without the confirmation it copies at once
    r.go(0, "");
    r.go(1, "to");
    r.app.active = 1;
    let name = |r: &Rig, n: &str| r.find(Role::ListBoxOption, n, 0).unwrap().1.left_center() + vec2(30.0, 0.0);
    let right = r.find(Role::ListBox, "RECHTS", 0).unwrap().1.center();
    let from = name(&r, "a.txt");
    drag(&mut r, from, right);
    assert!(matches!(r.app.x.drag, Some(dnd::Drag::Files { side: 0, .. })));
    release(&mut r, right);
    assert!(r.app.x.drag.is_none() && r.app.active == 0);
    assert!(crate::copydlg::copy_of(&r.app.dlg).is_some());
    r.key(Key::Escape, NONE);
    assert!(r.calm() && !r.has("to/a.txt"));
    r.set("diverses.drag_drop_kopieren", "0");
    let from = name(&r, "a.txt");
    drag(&mut r, from, right);
    release(&mut r, right);
    r.wait();
    assert!(r.has("to/a.txt") && r.has("a.txt"));
    // onto the F8 button: the question of deleting
    let f8 = r.find(Role::Button, "F8 Löschen", 0).unwrap().1.center();
    let from = name(&r, "b.txt");
    drag(&mut r, from, f8);
    release(&mut r, f8);
    assert!(crate::copydlg::delete_of(&r.app.dlg).is_some_and(|d| d.2 == [r.p("b.txt")]));
    r.key(Key::Escape, NONE);
    assert!(r.calm() && r.has("b.txt"));

    // marking with the left button: a rubber band from the space beside the names
    r.set("operation.markieren_mit_der", "1");
    r.mark(&[]);
    let beside = |r: &Rig, n: &str| r.find(Role::ListBoxOption, n, 0).unwrap().1.right_center() - vec2(40.0, 0.0);
    let (from, to) = (beside(&r, "b.txt"), beside(&r, "c.txt"));
    drag(&mut r, from, to);
    assert!(matches!(r.app.x.drag, Some(dnd::Drag::Band(0, ..))));
    assert_eq!(r.marked(0), ["b.txt", "c.txt"]);
    release(&mut r, to);
    assert!(r.app.x.drag.is_none() && r.calm());
    assert_eq!(r.marked(0), ["b.txt", "c.txt"]);

    // the ignore list can live in a file
    std::fs::write(r.p("sub/ign.txt"), "b.txt\n").unwrap();
    let file = r.p("sub/ign.txt").display().to_string();
    r.app.set.set("ignorier.datei", file);
    r.set("ignorier.folgende_dateien_und", "1");
    assert!(!r.names(0).contains(&"b.txt") && r.names(0).contains(&"c.txt"));
}

/// The page "Bedienung": paths completed in the command line, marking by touch only, folder sizes that count
/// themselves, and the settings of the file comments.
#[test]
fn the_operation_page_works() {
    let mut r = Rig::plain("opspage", &[("a.txt", "1"), ("Alpha/in/x.bin", "12345"), ("alps/y", "123"), ("to/", "")]);
    // typing a path: what fits is listed, the first name is appended, and the next letter takes its place
    r.text("cd a");
    assert_eq!(r.app.cmdline, "cd alpha");
    assert_eq!(r.app.x.comp.list, (3, vec!["Alpha".to_string(), "alps".to_string()]));
    assert!(r.sees(Role::Button, "alps"), "{:?}", r.labels(Role::Button));
    r.text("lps");
    assert_eq!(r.app.cmdline, "cd alps");
    assert!(!r.sees(Role::Button, "alps"));
    r.key(Key::Enter, NONE);
    assert!(r.dir(0).ends_with("alps") && r.app.cmdline.is_empty());
    r.go(0, "");
    // the first Backspace only takes away what was appended
    r.text("cd Al");
    assert_eq!(r.app.cmdline, "cd Alpha");
    r.key(Key::Backspace, NONE);
    assert_eq!(r.app.cmdline, "cd Al");
    r.key(Key::Backspace, NONE);
    assert_eq!(r.app.cmdline, "cd A");
    r.key(Key::Escape, NONE);
    // without the appending the list alone helps: a click takes the name
    r.set("operation.namen_automatisch_anhaengen", "0");
    r.text("cd al");
    assert_eq!(r.app.cmdline, "cd al");
    r.click(Role::Button, "Alpha", 0);
    assert_eq!(r.app.cmdline, format!("cd Alpha{SEP}"));
    assert!(r.sees(Role::Button, "in"));
    r.key(Key::Enter, NONE);
    assert!(r.dir(0).ends_with("Alpha"));
    r.go(0, "");
    r.set("operation.pfade_auto_vervollstaendigen", "0");
    r.text("cd al");
    assert!(!r.sees(Role::Button, "Alpha") && r.app.cmdline == "cd al");
    r.key(Key::Escape, NONE);

    // a click on the icon marks; "only on a touch screen" leaves that to the finger
    let icon = |r: &Rig, n: &str| r.find(Role::ListBoxOption, n, 0).unwrap().1.left_center() + vec2(9.0, 0.0);
    let at = icon(&r, "a.txt");
    r.mouse(at, PointerButton::Primary, 1);
    assert_eq!(r.marked(0), ["a.txt"]);
    r.mark(&[]);
    r.set("operation.nur_auf_einem", "1");
    r.mouse(at, PointerButton::Primary, 1);
    assert!(r.marked(0).is_empty());
    for _ in 0..24 {
        r.run(vec![], NONE);
    }
    let touch =
        |phase| Event::Touch { device_id: egui::TouchDeviceId(0), id: egui::TouchId(1), phase, pos: at, force: None };
    let button = |pressed| Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: NONE };
    r.run(vec![touch(egui::TouchPhase::Start), Event::PointerMoved(at), button(true)], NONE);
    r.run(vec![touch(egui::TouchPhase::End), button(false)], NONE);
    r.settle();
    assert_eq!(r.marked(0), ["a.txt"]);
    r.mark(&[]);

    // folder sizes count themselves
    let sized =
        |r: &Rig, n: &str| r.app.panels[0].entries.iter().find(|e| e.name == n).map(|e| (e.sized, e.size)).unwrap();
    assert_eq!(sized(&r, "Alpha"), (false, 0));
    r.set("operation.platz_auto", "1");
    let t = Instant::now();
    while !sized(&r, "alps").0 {
        assert!(t.elapsed() < Duration::from_secs(20), "the folders were not counted");
        std::thread::sleep(Duration::from_millis(5));
        r.run(vec![], NONE);
    }
    assert_eq!((sized(&r, "Alpha"), sized(&r, "alps")), ((true, 5), (true, 3)));
    // a reread keeps what was counted; "only with the search program" counts nothing without it
    r.app.reload();
    r.settle();
    assert_eq!(sized(&r, "Alpha"), (true, 5));
    r.app.x.es = Some(None);
    r.set("operation.platz_auto", "3");
    r.app.reload();
    r.settle();
    assert_eq!(sized(&r, "Alpha"), (false, 0));
    r.set("operation.platz_auto", "0");

    // the comments: their kind of file, and that they follow a copy
    r.set("operation.kommentar_typ", "4");
    r.set("operation.kopiere_kommentare_mit", "1");
    tools::set_note(&r.p(""), "a.txt", "hi").unwrap();
    assert_eq!(std::fs::read(r.p("descript.ion")).unwrap(), b"\xEF\xBB\xBFa.txt hi\n");
    r.go(1, "to");
    r.app.active = 0;
    r.on("a.txt");
    r.key(Key::F5, NONE);
    r.key(Key::Enter, NONE);
    r.wait();
    assert!(r.has("to/a.txt"));
    assert_eq!(tools::notes(&r.p("to"))["a.txt"], "hi");
    // without counting first the copy window has no line of bytes
    assert!(ops::job_scope(true, &Job::default()).is_none());
}

/// The built-in viewer: its views, searching, marking and copying, the next file, its own settings.
#[test]
fn viewer_shows_searches_and_steps() {
    fn v(r: &Rig) -> &viewer::Viewer {
        match &r.app.dlg {
            Dlg::View(v) => v,
            _ => panic!("the viewer is not open"),
        }
    }
    let text = format!("Ein Wort\nnoch ein wort\n{}", "lang ".repeat(30));
    let page = "<p>Hallo <a href=\"https://x.test/y\">Link</a></p>";
    let mut r = Rig::plain("viewer", &[("a.txt", &text), ("b.htm", page), ("c.dat", "\0\u{1}AB")]);
    r.on("a.txt");
    r.key(Key::F3, NONE);
    assert_eq!((v(&r).mode, v(&r).title.as_str(), v(&r).lines().len()), (1, "a.txt", 4));
    assert_eq!(v(&r).lines()[..2], ["Ein Wort", "noch ein wort"]);

    // the views by key and by menu
    r.key(Key::Num3, NONE);
    assert!(v(&r).lines()[0].starts_with("00000000: 45 69 6E 20"), "{:?}", v(&r).lines());
    r.menu("Optionen", "1 nur Text");
    assert_eq!(v(&r).mode, 1);
    r.key(Key::W, NONE); // no wrapping: the long line is one row
    assert_eq!((v(&r).wrap, v(&r).lines().len()), (false, 3));
    r.key(Key::W, NONE);
    assert_eq!(v(&r).lines().len(), 4);

    // searching marks the hit; copying takes the marked text
    r.key(Key::F7, NONE);
    r.fill(0, "wort");
    r.click(Role::Button, "OK", 0);
    assert_eq!(v(&r).sel, (4, 8));
    r.key(Key::F3, NONE);
    assert_eq!(v(&r).sel, (18, 22));
    r.run(vec![Event::Copy], NONE);
    assert_eq!(r.copied.last().map(String::as_str), Some("wort"));
    r.key(Key::F3, NONE);
    assert_eq!(v(&r).note, "Nicht gefunden: wort");
    r.key(Key::F3, SHIFT);
    assert_eq!(v(&r).sel, (4, 8));
    r.key(Key::A, CTRL);
    r.menu("Bearbeiten", "Als Text kopieren");
    assert_eq!(r.copied.last(), Some(&text));

    // the next file: a page as text, with its links once the settings say so
    r.key(Key::N, NONE);
    assert_eq!((v(&r).mode, v(&r).title.as_str(), v(&r).lines()), (5, "b.htm", vec!["Hallo Link".to_string()]));
    r.menu("Optionen", "Konfigurieren...");
    r.click(Role::Button, "Multimedia", 0);
    r.click(Role::CheckBox, "Adressen von Links in { } dahinter setzen", 0);
    r.click(Role::Button, "OK", 0);
    assert_eq!(r.app.set.free("view.braces"), "1");
    r.key(Key::F2, NONE);
    assert_eq!(v(&r).lines(), ["Hallo Link {https://x.test/y}"]);
    r.menu("Bearbeiten", "Alle URLs kopieren");
    assert_eq!(r.copied.last().map(String::as_str), Some("https://x.test/y"));

    // bytes open as binary; after the last file comes the first, and back
    r.key(Key::N, NONE);
    assert_eq!((v(&r).mode, v(&r).lines()), (2, vec!["..AB".to_string()]));
    r.key(Key::N, NONE);
    assert_eq!(v(&r).title, "a.txt");
    r.key(Key::P, NONE);
    assert_eq!(v(&r).title, "c.dat");

    // saving under another name; an existing file needs a second OK
    r.menu("Datei", "Speichern unter...");
    r.fill(0, "copy.dat");
    r.click(Role::Button, "OK", 0);
    assert_eq!((v(&r).note.as_str(), r.read("copy.dat").as_str()), ("Gespeichert.", "\0\u{1}AB"));
    r.menu("Datei", "Speichern unter...");
    r.fill(0, "a.txt");
    r.click(Role::Button, "OK", 0);
    assert!(v(&r).note.starts_with("Die Datei gibt es schon."));
    assert_eq!(r.read("a.txt"), text);
    r.key(Key::Escape, NONE); // closes the line first
    assert!(matches!(r.app.dlg, Dlg::View(..)));
    r.key(Key::Escape, NONE);
    assert!(r.calm());

    // the settings window reaches the same settings
    r.menu("Konfigurieren", "Einstellungen...");
    r.click(Role::TreeItem, "Anzeigen und Bearbeiten", 0);
    r.click(Role::Button, "Betrachter einstellen …", 0);
    r.click(Role::Button, "Multimedia", 0);
    assert!(r.sees(Role::CheckBox, "RTF als Text mit einfacher Formatierung"));
}

/// The page "Aktualisieren": the panels follow the disk when the program comes to the
/// front, and by themselves once the settings say so.
#[test]
fn panels_follow_the_disk() {
    let mut r = Rig::plain("watch", &[("a.txt", "a"), ("m.txt", "m")]);
    let pause = |r: &mut Rig| {
        std::thread::sleep(Duration::from_millis(20));
        r.run(vec![], NONE);
    };
    // frames go by until `want` holds
    fn until(r: &mut Rig, want: impl Fn(&Rig) -> bool) {
        for _ in 0..500 {
            if want(r) {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
            r.run(vec![], NONE);
        }
        panic!("it never came: {:?}", r.names(0));
    }
    let away = |r: &mut Rig| {
        let ctx = r.ctx.clone();
        r.app.watch_frame(&ctx, false);
    };
    let size = |r: &Rig, name: &str| r.app.panels[0].entries.iter().find(|e| e.name == name).map(|e| e.size);
    r.mark(&["a.txt"]);
    assert_eq!(r.marked(0), ["a.txt"]);

    // nothing happens by itself as long as the settings say nothing
    std::fs::write(r.p("b.txt"), "b").unwrap();
    for _ in 0..10 {
        pause(&mut r);
    }
    assert_eq!(r.names(0), ["..", "a.txt", "m.txt"]);

    // coming back to the front reads again, with the marks kept; not on the drives named
    r.app.set.set("refresh.nicht_lesen", "*");
    away(&mut r);
    r.run(vec![], NONE);
    assert_eq!(r.names(0), ["..", "a.txt", "m.txt"]);
    r.app.set.set("refresh.nicht_lesen", "");
    away(&mut r);
    r.run(vec![], NONE);
    assert_eq!(
        (r.names(0), r.names(1), r.marked(0)),
        (vec!["..", "a.txt", "b.txt", "m.txt"], vec!["..", "a.txt", "b.txt", "m.txt"], vec!["a.txt"])
    );

    // what changed between reading the list and the first look of the watcher is not lost
    std::fs::write(r.p("early"), "").unwrap();
    r.app.set.set("refresh.refresh_beim_erzeugen", "1");
    until(&mut r, |r| r.names(0).contains(&"early") && r.names(1).contains(&"early"));
    std::fs::remove_file(r.p("early")).unwrap();
    until(&mut r, |r| !r.names(0).contains(&"early") && !r.names(1).contains(&"early"));

    // the watcher: a new file shows by itself, below the others when asked for; the status line keeps its counts
    r.app.set.set("refresh.neue_dateien_am", "1");
    until(&mut r, |r| r.app.x.watch.ready(false));
    std::fs::write(r.p("0.txt"), "0").unwrap();
    until(&mut r, |r| r.names(0).contains(&"0.txt"));
    assert_eq!((r.names(0), r.marked(0)), (vec!["..", "a.txt", "b.txt", "m.txt", "0.txt"], vec!["a.txt"]));
    assert_eq!(r.app.panels[0].x.totals, Some((3, 3, 0)));
    let foot = |r: &Rig| {
        mech::footer(&r.app.panels[0].entries, true, 1, &mech::Fmt::default(), true, r.app.panels[0].x.totals)
    };
    let fresh = |r: &Rig| mech::footer(&r.app.panels[0].entries, true, 1, &mech::Fmt::default(), true, None);
    assert_ne!(foot(&r), fresh(&r));
    assert!(r.sees(Role::Label, &foot(&r)), "{:?}", r.labels(Role::Label));
    // with both adjusted and sorted in again; a file that goes is gone
    r.app.set.set("refresh.neue_dateien_am", "0");
    r.app.set.set("refresh.fusszeile_anpassen_totale", "1");
    std::fs::remove_file(r.p("m.txt")).unwrap();
    until(&mut r, |r| !r.names(0).contains(&"m.txt"));
    assert_eq!((r.names(0), r.app.panels[0].x.totals), (vec!["..", "0.txt", "a.txt", "b.txt"], None));
    assert!(r.sees(Role::Label, &fresh(&r)), "{:?}", r.labels(Role::Label));

    // a size alone counts only when asked for
    std::fs::write(r.p("b.txt"), "bigger").unwrap();
    for _ in 0..10 {
        pause(&mut r);
    }
    assert_eq!(size(&r, "b.txt"), Some(1));
    r.app.set.set("refresh.auch_bei_aenderungen", "1");
    until(&mut r, |r| r.app.x.watch.ready(true));
    std::fs::write(r.p("a.txt"), "longer").unwrap();
    until(&mut r, |r| size(r, "a.txt") == Some(6));
    assert_eq!(size(&r, "b.txt"), Some(6));

    // behind other windows nothing is looked at when the settings say so; the way back to the front reads
    r.app.set.set("refresh.im_hintergrund_nicht", "1");
    away(&mut r);
    std::fs::write(r.p("z.txt"), "z").unwrap();
    for _ in 0..10 {
        std::thread::sleep(Duration::from_millis(20));
        away(&mut r);
    }
    assert!(!r.names(0).contains(&"z.txt"));
    r.run(vec![], NONE);
    assert!(r.names(0).contains(&"z.txt"));

    // drives named for it are not watched
    r.app.set.set("refresh.nicht_auto", "*");
    until(&mut r, |r| !r.app.x.watch.ready(true));
    std::fs::write(r.p("y.txt"), "y").unwrap();
    for _ in 0..10 {
        pause(&mut r);
    }
    assert!(!r.names(0).contains(&"y.txt"));

    // and a folder on a drive named for it is not the one kept at the end
    assert_eq!(r.app.kept_dir(0), r.base);
    r.app.set.set("refresh.nicht_speichern", "*");
    assert_eq!(r.app.kept_dir(0), r.app.start_state.0[0]);
    assert!(watch::listed("c\\", Path::new("\\\\pc\\share")) && !watch::listed("c", Path::new("\\\\pc\\share")));
    assert_eq!(watch::listed("xc", Path::new("C:\\Users")), cfg!(windows));
}

/// The settings page "FTP" at work, against a server of our own on this computer.
#[test]
fn ftp_page_settings() {
    let (port, fs) =
        ftp::fake_server(&[("/pub/readme.txt", "from the server".as_bytes()), ("/pub/big.bin", &[7u8; 50_000])]);
    let on_server =
        |path: &str| fs.lock().unwrap().get(path).cloned().flatten().map(|b| String::from_utf8_lossy(&b).to_string());
    let mut r = Rig::plain("ftpset", &[("down/up.txt", "a\nb")]);
    r.go(1, "down");
    // frames go by until `want` holds
    fn until(r: &mut Rig, want: impl Fn(&Rig) -> bool) {
        let t = Instant::now();
        while !want(r) {
            assert!(t.elapsed() < Duration::from_secs(20), "it never came");
            std::thread::sleep(Duration::from_millis(10));
            r.run(vec![], NONE);
        }
        r.settle();
    }
    let host = "127.0.0.1";
    let log = r.p("ftp.log");
    let talk = || std::fs::read_to_string(&log).unwrap_or_default();
    let passive = "Passiv übertragen (hilft hinter Routern)";
    // a new connection in the list: its details window, OK, then the row is connected from the list
    let new = |r: &mut Rig, name: &str| {
        r.key(Key::F, CTRL);
        r.click(Role::Button, "Neue Verbindung...", 0);
        r.fill(0, name);
        r.fill(1, &format!("{host}:{port}"));
    };
    let connect = |r: &mut Rig, name: &str| {
        r.click(Role::Button, "OK", 0);
        r.click(Role::Button, &format!("{name}   (anonymous@{host}:{port})"), 0);
        r.settle(); // the row is picked: its buttons are on
        r.click(Role::Button, "Verbinden", 0);
        r.wait();
    };
    for (k, v) in
        [("ftp.erzeuge_eine_logdatei", "1"), ("ftp.neu_in", "2"), ("ftp.versuche", "3"), ("ftp.verzoegerung", "0")]
    {
        r.app.set.set(k, v);
    }
    r.app.set.set("ftp.logdatei", log.display().to_string());

    // a busy server is asked again; the server comes to us for the data (PORT mode) unless the window
    // says otherwise; the new connection shows in the panel the settings name; the log holds the talk
    fs.lock().unwrap().insert("/.busy".into(), Some(vec![1]));
    new(&mut r, "Test");
    r.click(Role::CheckBox, passive, 0);
    r.click(Role::CheckBox, passive, 0); // ticked and back: active mode
    connect(&mut r, "Test");
    assert!(r.calm(), "{:?}", talk());
    assert!(r.app.panels[0].remote.is_none() && r.app.panels[1].remote.is_some());
    assert!(r.names(1).contains(&"pub"));
    assert!(talk().contains("< 421") && talk().contains("> PORT 127,0,0,1,") && !talk().contains("PASV"), "{}", talk());
    assert_eq!(r.app.ftps.len(), 1);
    assert!(!r.app.ftps[0].passive && r.app.ftps[0].port == port);
    r.menu("Netz", "FTP Verbindung trennen");
    assert!(r.app.panels[1].remote.is_none());

    // passive by default once the settings say so; it is kept with the connection
    r.app.set.set("ftp.standardmaessig_den_passivmo", "1");
    r.app.set.set("ftp.neu_in", "0");
    new(&mut r, "Test2");
    assert!(r.sees(Role::CheckBox, passive) && r.app.set.on("ftp.standardmaessig_den_passivmo"));
    r.click(Role::Button, "OK", 0);
    r.click(Role::Button, &format!("Test2   (anonymous@{host}:{port})"), 0);
    r.settle();
    r.click(Role::Button, "Verbinden", 0);
    r.wait();
    assert!(r.calm() && r.app.panels[0].remote.is_some() && r.app.panels[1].remote.is_none());
    assert!(talk().contains("> PASV"), "{}", talk());
    assert_eq!(r.app.ftps.len(), 2);
    assert!(r.app.ftps[1].passive && r.app.ftps[1].name == "Test2");

    // transfers beside the window's work: no wait window, a second connection
    r.app.set.set("ftp.alle_transfers_im", "1");
    r.on("pub");
    r.key(Key::Enter, NONE);
    r.wait();
    r.on("readme.txt");
    let logins = talk().matches("> USER").count();
    r.key(Key::F5, NONE);
    r.key(Key::Enter, NONE);
    assert!(r.app.bg_open);
    until(&mut r, |r| r.app.x.ftp_bg.is_empty() && r.has("down/readme.txt"));
    r.wait();
    assert_eq!(r.read("down/readme.txt"), "from the server");
    assert!(r.names(1).contains(&"readme.txt") && r.app.link().is_some());
    assert_eq!(talk().matches("> USER").count(), logins + 1);
    r.app.bg_open = false;
    r.app.set.set("ftp.alle_transfers_im", "0");

    // the page counts for the open connection, too: text travels with the net's line ends
    r.app.set.set("ftp.modus", "2");
    r.app.wired_changed();
    r.key(Key::Tab, NONE);
    r.on("up.txt");
    r.key(Key::F5, NONE);
    assert_eq!(r.input(), format!("ftp://{host}:{port}/pub/"));
    r.key(Key::Enter, NONE);
    r.wait();
    assert!(r.calm());
    assert_eq!(on_server("/pub/up.txt").as_deref(), Some("a\r\nb"));
    assert!(talk().contains("> TYPE A"));
    r.app.set.set("ftp.modus", "1");
    r.app.wired_changed();
    r.key(Key::Tab, NONE);

    // F4 on a file of the server: a copy for the editor; once it changes, the question - or no question
    r.on("readme.txt");
    r.key(Key::F4, NONE);
    r.wait();
    assert!(r.calm());
    let copy = r.app.x.ftp_edits[0].kept.local.clone();
    assert_eq!(std::fs::read_to_string(&copy).unwrap(), "from the server");
    std::fs::write(&copy, "edited").unwrap();
    until(&mut r, |r| !matches!(r.app.dlg, Dlg::None));
    assert!(
        matches!(&r.app.dlg, Dlg::Confirm { text, .. } if text == "Die Datei wurde geändert. Wieder auf den Server hochladen?\n/pub/readme.txt")
    );
    r.click(Role::Button, "Ja", 0);
    r.wait();
    assert_eq!(on_server("/pub/readme.txt").as_deref(), Some("edited"));
    r.app.set.set("viewer.plugins_ftp_geaenderte", "1");
    std::fs::write(&copy, "once more").unwrap();
    until(&mut r, |_| fs.lock().unwrap().get("/pub/readme.txt") == Some(&Some(b"once more".to_vec())));
    r.wait();
    assert!(r.calm());
    // without the connection the changed copy is named
    r.menu("Netz", "FTP Verbindung trennen");
    std::fs::write(&copy, "too late").unwrap();
    until(&mut r, |r| !matches!(r.app.dlg, Dlg::None));
    let said = r.said();
    assert!(
        said.1.starts_with("Die Verbindung zum Server besteht nicht mehr.")
            && said.1.ends_with(&copy.display().to_string()),
        "{said:?}"
    );
    // what never got to the server stays
    assert!(r.app.x.ftp_edits.is_empty() && copy.exists());

    // what happens on a server reaches the log file of the page "Protokoll" under its own tick box
    r.app.set.set("log.erzeuge_eine_logdatei", "1");
    assert!(conf::opts(&r.app.set).log.is_some_and(|l| !l.kinds[4]));
    r.app.set.set("log.dateisystem_plugins", "1");
    assert!(conf::opts(&r.app.set).log.is_some_and(|l| l.kinds[4]));
    let _ = std::fs::remove_dir_all(copy.parent().unwrap().parent().unwrap());
}

#[test]
fn packers_and_the_pack_window() {
    let files = [
        ("src/a.txt", "alpha"),
        ("src/b.txt", "beta"),
        ("src/d/inner.txt", "inner"),
        ("out/", ""),
        ("un/", ""),
        ("tmp/", ""),
    ];
    let mut r = Rig::plain("arch", &files);
    // the lowest control with these words: the one of the window in front
    fn last(r: &mut Rig, role: Role, label: &str) {
        let b = *r.all(role, label).last().unwrap_or_else(|| panic!("no {role:?} {label:?}"));
        r.act(b.0, Action::Click, None);
    }
    fn side(r: &mut Rig, i: usize) {
        if r.app.active != i {
            r.key(Key::Tab, NONE);
        }
        assert_eq!(r.app.active, i);
    }
    fn draft(r: &Rig) -> &arch::Draft {
        match &r.app.dlg {
            Dlg::Pack(d) => d,
            _ => panic!("the pack window is not open"),
        }
    }
    let at = |r: &Rig, pre: &str, rel: &str| format!("{pre}:{}", r.p(rel).display());
    let tmp = r.p("tmp").display().to_string();
    r.set("zip.verzeichnis_fuer_temporaere", "1");
    r.set("zip.temp", &tmp);
    r.set("kopieren.f8_entf_loescht", "0");

    // the pack window: its packers, and the target that follows them
    r.go(0, "src");
    r.key(Key::A, CTRL);
    r.key(Key::F5, ALT);
    assert_eq!(draft(&r).target, at(&r, "zip", "src.zip"));
    assert_eq!(
        r.labels(Role::RadioButton),
        [
            "ZIP", "RAR*", "TAR", "ARJ*", "7-ZIP", "GZ", "LHA*", "ACE*", "TGZ", "TAR.XZ", "TAR.BZ2", "TAR.ZST", "XZ",
            "BZ2", "ZST"
        ]
    );
    assert!(
        r.greyed("Vom markierten Ordner nur den Inhalt packen") && r.sees(Role::CheckBox, "Dateien danach löschen")
    );
    r.click(Role::RadioButton, "TGZ", 0);
    assert_eq!((draft(&r).target.clone(), draft(&r).kind), (at(&r, "tgz", "src.tgz"), 8));
    let typed = at(&r, "tar", "src.tar");
    r.fill(0, &typed); // a prefix typed by hand picks the packer too
    assert_eq!(draft(&r).kind, 2);
    r.click(Role::RadioButton, "TGZ", 0);
    last(&mut r, Role::Button, "OK");
    r.wait();
    assert!(r.calm() && r.has("src.tgz") && r.has("src/a.txt") && !r.has("src.tar"));

    // Enter goes into it like into a ZIP file
    side(&mut r, 1);
    r.on("src.tgz");
    r.key(Key::Enter, NONE);
    r.wait();
    assert!(r.app.panels[1].zip.is_some());
    assert_eq!(r.names(1), ["..", "d", "a.txt", "b.txt"]);
    r.on("a.txt");
    r.key(Key::F3, NONE);
    assert!(matches!(&r.app.dlg, Dlg::View(v) if v.lines() == ["alpha"]));
    r.key(Key::Escape, NONE);
    r.go(0, "out");
    r.key(Key::F5, NONE);
    r.key(Key::Enter, NONE);
    r.wait();
    assert_eq!(r.read("out/a.txt"), "alpha");
    side(&mut r, 0);
    r.on("a.txt");
    r.key(Key::F5, NONE);
    assert_eq!((draft(&r).kind, draft(&r).target.clone()), (8, at(&r, "tgz", "src.tgz")));
    r.key(Key::Escape, NONE);
    side(&mut r, 1);
    r.key(Key::Backspace, NONE);
    assert!(r.app.panels[1].zip.is_none());
    assert_eq!(r.cur(1), "src.tgz");

    // testing and unpacking it as a whole
    r.key(Key::F9, ALT | SHIFT);
    r.wait();
    let (title, text) = r.said();
    assert!(
        title == "Archiv testen" && text.starts_with("src.tgz: ") && text.ends_with("Dateien in Ordnung"),
        "{text}"
    );
    r.go(0, "un");
    r.key(Key::F9, ALT);
    assert_eq!(r.input(), r.p("un").display().to_string());
    r.key(Key::Enter, NONE);
    r.wait();
    assert_eq!((r.read("un/d/inner.txt"), r.read("un/b.txt")), ("inner".into(), "beta".into()));

    // a ZIP file with a password: the window asks twice, entering asks again
    side(&mut r, 0);
    r.go(0, "src");
    r.on("a.txt");
    r.key(Key::F5, ALT);
    assert_eq!(draft(&r).target, at(&r, "zip", "a.zip"));
    r.click(Role::CheckBox, "Verschlüsseln", 0);
    r.fill(1, "geheim");
    r.fill(2, "anders");
    last(&mut r, Role::Button, "OK");
    assert_eq!(draft(&r).note, "Die beiden Passwörter sind verschieden.");
    r.fill(2, "geheim");
    last(&mut r, Role::Button, "OK");
    r.wait();
    assert!(r.calm() && r.has("a.zip"));
    side(&mut r, 1);
    r.on("a.zip");
    r.key(Key::Enter, NONE);
    assert!(matches!(&r.app.dlg, Dlg::Pass { bad, .. } if bad.is_empty()));
    r.fill(0, "falsch");
    r.key(Key::Enter, NONE);
    r.wait();
    assert!(matches!(&r.app.dlg, Dlg::Pass { bad, .. } if bad == "Das Passwort stimmt nicht."));
    r.fill(0, "geheim");
    r.key(Key::Enter, NONE);
    r.wait();
    assert_eq!(r.names(1), ["..", "a.txt"]);
    r.on("a.txt");
    r.key(Key::F3, NONE);
    assert!(matches!(&r.app.dlg, Dlg::View(v) if v.lines() == ["alpha"]));
    r.key(Key::Escape, NONE);

    // F5 towards a ZIP file adds to it; F8 inside deletes from it
    side(&mut r, 0);
    r.mark(&["b.txt", "d"]);
    r.key(Key::F5, NONE);
    assert!(draft(&r).inside.is_some() && draft(&r).target == at(&r, "zip", "a.zip"));
    r.key(Key::Enter, NONE);
    r.wait();
    assert!(r.calm());
    assert_eq!(r.names(1), ["..", "d", "a.txt", "b.txt"]);
    side(&mut r, 1);
    r.mark(&["a.txt", "d"]);
    r.key(Key::F8, NONE);
    assert!(
        matches!(&r.app.dlg, Dlg::Confirm { text, .. } if text == "2 Dateien/Verzeichnisse aus dem Archiv löschen?")
    );
    r.click(Role::Button, "Ja", 0);
    r.wait();
    assert!(r.calm());
    assert_eq!(r.names(1), ["..", "b.txt"]);
    r.key(Key::Backspace, NONE);

    // moving into separate archives: one per file, and the files are gone afterwards
    side(&mut r, 0);
    r.mark(&["a.txt", "b.txt"]);
    r.key(Key::F5, ALT | SHIFT);
    assert!(draft(&r).mv);
    r.click(Role::CheckBox, "Für jede markierte Datei ein eigenes Archiv", 0);
    assert!(!r.greyed("Vom markierten Ordner nur den Inhalt packen"));
    r.click(Role::RadioButton, "TAR", 0);
    last(&mut r, Role::Button, "OK");
    r.wait();
    assert!(r.calm() && r.has("a.tar") && r.has("b.tar"));
    assert!(!r.has("src/a.txt") && !r.has("src/b.txt") && r.has("src/d/inner.txt"));

    // a folder without its content is nothing to pack
    r.on("d");
    r.key(Key::F5, ALT);
    r.click(Role::CheckBox, "Unterordner mit einpacken", 0);
    last(&mut r, Role::Button, "OK");
    assert!(draft(&r).note.starts_with("Nichts zu packen"));
    r.key(Key::Escape, NONE);
    assert!(r.calm() && !r.has("d.zip"));

    // the other own writers; a format with * says where its program is named
    r.go(0, "out");
    for (label, pre, name) in [("GZ", "gz", "a.gz"), ("7-ZIP", "7z", "a.7z")] {
        r.on("a.txt");
        r.key(Key::F5, ALT);
        r.click(Role::RadioButton, label, 0);
        assert_eq!(draft(&r).target, at(&r, pre, name));
        last(&mut r, Role::Button, "OK");
        r.wait();
        assert!(r.calm() && r.has(name), "{name}");
    }
    assert!(std::fs::read(r.p("a.7z")).unwrap().starts_with(b"7z\xBC\xAF"));
    r.on("a.txt");
    r.key(Key::F5, ALT);
    r.click(Role::RadioButton, "RAR*", 0);
    last(&mut r, Role::Button, "OK");
    r.wait();
    let (title, text) = r.said();
    assert!(title == "Fehler" && text.contains("Packprogramm") && !r.has("a.rar"), "{text}");

    // "configure" shows the packer's page, and the window is back afterwards; the tree; the help line
    r.key(Key::F5, ALT);
    last(&mut r, Role::Button, "konfigurieren");
    assert!(matches!(&r.app.dlg, Dlg::Options(w) if conf_data::PAGES[w.page].id == "zip"));
    last(&mut r, Role::Button, "Abbrechen");
    assert_eq!(draft(&r).target, at(&r, "zip", "a.zip"));
    last(&mut r, Role::Button, "Verzeichnisbaum");
    assert!(draft(&r).tree.is_some());
    r.key(Key::Escape, NONE);
    assert!(draft(&r).tree.is_none());
    last(&mut r, Role::Button, "Verzeichnisbaum");
    r.key(Key::Enter, NONE);
    assert!(draft(&r).tree.is_none() && draft(&r).target == at(&r, "zip", "a.zip"));
    last(&mut r, Role::Button, "Hilfe");
    assert!(draft(&r).note.contains("zip:"));
    r.key(Key::Escape, NONE);
    assert!(r.calm());

    // a name beyond the DOS letters: the question comes once, or the settings answer it
    std::fs::write(r.p("out/ж.txt"), "x").unwrap();
    r.app.reload();
    r.settle();
    r.on("ж.txt");
    r.key(Key::F5, ALT);
    r.key(Key::Enter, NONE);
    assert!(
        matches!(&r.app.dlg, Dlg::Choice { title, options, .. } if title == "Unicode-Namen packen" && options.len() == 3)
    );
    r.click(Role::Button, "Im Extra-Feld speichern", 0);
    r.wait();
    assert!(r.calm() && r.has("ж.zip"));
    r.set("zip.unicode", "1");
    r.on("ж.txt");
    r.key(Key::F5, ALT);
    let typed = at(&r, "zip", "u.zip");
    r.fill(0, &typed);
    r.key(Key::Enter, NONE);
    r.wait();
    assert!(r.calm() && r.has("u.zip"));
    side(&mut r, 1);
    r.on("u.zip");
    r.key(Key::Enter, NONE);
    assert_eq!(r.names(1), ["..", "ж.txt"]);
    r.key(Key::Backspace, NONE);

    // the table of further packers, behind its button on the packer page
    r.app.conf_open("packer");
    r.settle();
    last(&mut r, Role::Button, "Packprogramme eintragen …");
    assert!(
        matches!(&r.app.dlg, Dlg::Options(w) if matches!(&w.front, Some(confx::Front::Table { name, heads, .. }) if name == "packers" && heads.len() == 4))
    );
}

#[test]
fn thumbnails_their_store_and_viewer_programs() {
    let mut r = Rig::plain("thumbs", &[("in/note.txt", "hello\nworld\n"), ("out/", "")]);
    image::RgbaImage::new(40, 20).save(r.p("in/pic.png")).unwrap();
    fn last(r: &mut Rig, role: Role, label: &str) {
        let b = *r.all(role, label).last().unwrap_or_else(|| panic!("no {role:?} {label:?}"));
        r.act(b.0, Action::Click, None);
    }
    fn win(r: &Rig) -> &conf::Win {
        match &r.app.dlg {
            Dlg::Options(w) => w,
            _ => panic!("the settings are not open"),
        }
    }
    // frames until the thread that makes the pictures, or a program that was started, got there
    fn until(r: &mut Rig, what: &str, done: impl Fn(&Rig) -> bool) {
        let t = Instant::now();
        while !done(r) {
            assert!(t.elapsed() < Duration::from_secs(20), "{what}");
            std::thread::sleep(Duration::from_millis(5));
            r.run(vec![], NONE);
        }
    }
    let db = r.p("db");
    let kept = |db: &Path| {
        std::fs::read_dir(db)
            .map_or(0, |d| d.flatten().filter(|f| f.file_name().to_string_lossy().ends_with(".png")).count())
    };
    let listed = |db: &Path| std::fs::read_to_string(db.join("index.txt")).map_or(0, |t| t.lines().count());

    // a test keeps nothing in the person's own store; with a place of its own it does
    assert!(r.app.opts.th.store.is_none());
    r.set("miniatur.datenbank", &db.display().to_string());
    r.set("miniatur.benutze_explorer_methode", "0");
    r.set("miniatur.felder", "[Größe]");
    assert!(r.app.opts.th.store.is_some() && thumbs::rows(&r.app.opts.th) == 1);
    r.go(1, "out");
    r.go(0, "in");
    assert_eq!(r.app.active, 0);
    r.key(Key::F1, CTRL | SHIFT);
    until(&mut r, "no picture was kept", |_| listed(&db) == 1);
    assert_eq!(kept(&db), 1);

    // a copy takes its picture along
    r.on("pic.png");
    r.key(Key::F5, NONE);
    r.key(Key::Enter, NONE);
    r.wait();
    assert!(r.has("out/pic.png"));
    assert_eq!((kept(&db), listed(&db)), (2, 2));

    // the clean-up on the settings page finds the picture of a file that went another way
    std::fs::remove_file(r.p("in/pic.png")).unwrap();
    r.app.conf_open("miniatur");
    r.settle();
    last(&mut r, Role::Button, "Aufräumen");
    assert!(win(&r).note.contains("Erst ankreuzen") && kept(&db) == 2);
    r.click(Role::CheckBox, "Bilder, deren Datei fehlt", 0);
    last(&mut r, Role::Button, "Aufräumen");
    assert_eq!(win(&r).note, "1 Vorschaubilder entfernt, 1 behalten.");
    assert_eq!((kept(&db), listed(&db)), (1, 1));

    // the lines below the pictures: fields picked from the list, or by file type
    last(&mut r, Role::Button, "Angabe einfügen …");
    assert!(matches!(&win(&r).front, Some(confx::Front::Pick { items, .. }) if items.len() == modes::FIELDS.len() + 1));
    last(&mut r, Role::Button, "Bildgröße");
    assert!(win(&r).front.is_none());
    assert_eq!(win(&r).set.get("miniatur.felder"), "[Größe][Bildgröße]");
    r.click(Role::Button, "OK", 0);
    assert!(r.calm());
    assert_eq!(r.app.set.get("miniatur.felder"), "[Größe][Bildgröße]");
    r.app.conf_open("miniatur");
    r.settle();
    last(&mut r, Role::Button, "Je Dateityp …");
    assert!(
        matches!(&win(&r).front, Some(confx::Front::Table { name, heads, .. }) if name == "thumbfields" && heads.len() == 2)
    );

    // the page of the plugins: what is built in instead, and the table of viewer programs
    r.app.conf_open("plugins");
    r.settle();
    last(&mut r, Role::Button, "Liste zeigen …");
    assert!(
        matches!(&win(&r).front, Some(confx::Front::Pick { items, .. }) if items.contains(&"Bildgröße".to_string()))
    );
    last(&mut r, Role::Button, "Länge des Namens");
    assert!(win(&r).front.is_none());
    last(&mut r, Role::Button, "Betrachterprogramme …");
    assert!(
        matches!(&win(&r).front, Some(confx::Front::Table { name, heads, .. }) if name == "viewers" && heads.len() == 4)
    );
    r.app.dlg = Dlg::None;
    r.settle();

    // deleting takes the picture along
    r.key(Key::Tab, NONE);
    assert_eq!(r.app.active, 1);
    r.on("pic.png");
    r.key(Key::Delete, SHIFT);
    r.click(Role::Button, "Ja", 0);
    r.wait();
    assert!(!r.has("out/pic.png"));
    assert_eq!(kept(&db), 0);

    // F3 starts the program listed for the file type, here one that leaves a copy
    #[cfg(windows)]
    {
        let seen = r.p("out/seen.txt");
        let row = vec![
            "txt".to_string(),
            std::env::var("ComSpec").unwrap(),
            format!("/c copy /y %F {}", seen.display()),
            String::new(),
        ];
        r.app.set.set_recs("viewers", &[row]);
        r.key(Key::Tab, NONE);
        r.on("note.txt");
        r.key(Key::F3, NONE);
        assert!(r.calm());
        until(&mut r, "the viewer program did not run", |_| {
            std::fs::read_to_string(&seen).is_ok_and(|t| t == "hello\nworld\n")
        });
    }
}

#[test]
fn buttons_of_ones_own_and_bar_files() {
    use bars::Btn;
    let mut r = Rig::plain("bars", &[("in/a b.txt", "x"), ("in/c.txt", "y"), ("in/50%.txt", "z"), ("out/", "")]);
    r.go(1, "out");
    r.go(0, "in");
    let bar = |r: &Rig| match &r.app.dlg {
        Dlg::Bar(e) => (e.k, e.list.len(), e.pick, e.note.clone()),
        _ => panic!("the toolbar window is not open"),
    };

    // the bar between the panels: a button of one's own, written in the window
    r.app.command("cm_ButtonConfig2");
    r.settle();
    assert!(matches!(&r.app.dlg, Dlg::Bar(e) if e.k == 1 && e.list == bars::standard(1)));
    let n = bars::standard(1).len();
    r.click(Role::Button, "Anfügen", 0);
    assert_eq!(bar(&r), (1, n + 1, 1, String::new()));
    r.fill(3, "cd");
    r.fill(4, "%T");
    r.fill(7, "Zum Ziel");
    r.click(Role::Button, "Bilder...", 0);
    r.click(Role::Button, "Bild 23", 0);
    assert!(!r.sees(Role::Button, "Bild 23"));
    // the list of commands, narrowed by what is typed
    r.click(Role::Button, "Anfügen", 0);
    r.click(Role::Button, "Befehle...", 0);
    assert!(form::state::<picks::CmdPick>(&mut r.app.dlg).is_some());
    r.fill(0, "srcthumb");
    r.click(Role::Button, "cm_SrcThumbs", 0);
    r.click(Role::Button, "OK", 0);
    assert!(matches!(&r.app.dlg, Dlg::Bar(_)));
    r.click(Role::Button, "Hilfe", 0);
    assert!(bar(&r).3.contains("%S"));
    r.click(Role::Button, "OK", 0);
    assert!(r.calm());
    let made = r.app.bars[1][1].clone();
    assert!(
        made == Btn {
            cmd: "cd".into(),
            par: "%T".into(),
            icon: "23".into(),
            tip: "Zum Ziel".into(),
            ..Default::default()
        }
    );
    assert!(r.app.bars[1][2].cmd == "cm_SrcThumbs" && r.app.bars[1][2].hit == Some(Cmd::Mode(3)));
    assert_eq!(r.all(Role::Button, "Vorschaubilder").len(), 2);
    r.click(Role::Button, "Vorschaubilder", 1);
    r.settle();
    assert_eq!(r.app.panels[0].mode, 3);
    r.click(Role::Button, "Zum Ziel", 0);
    r.settle();
    assert_eq!(r.dir(0), r.p("out"));
    r.go(0, "in");

    // a button that asks for its parameters first, and one with a name the command line would take apart
    r.app.bars[1][0] =
        Btn { cmd: "SELECTFILES".into(), par: "?*.txt".into(), tip: "Markiere".into(), ..Default::default() };
    r.app.bars[1][3] = Btn { cmd: "echo".into(), par: "%N".into(), tip: "Zeige".into(), ..Default::default() };
    r.settle();
    r.click(Role::Button, "Markiere", 0);
    assert_eq!(r.input(), "*.txt");
    r.text("a*.txt");
    r.key(Key::Enter, NONE);
    assert_eq!(r.marked(0), ["a b.txt"]);
    r.on("50%.txt");
    if cfg!(windows) {
        r.click(Role::Button, "Zeige", 0);
        let (title, text) = r.said();
        assert!(title == "Fehler" && text.contains("nicht gestartet"), "{text}");
    }
    r.mark(&["a b.txt", "c.txt"]);
    r.on("a b.txt");
    let dir = r.p("in").display().to_string();
    assert_eq!(
        r.app.fill("x %P %N %O.%E %M %S %% %K %").unwrap(),
        format!("x \"{dir}\" \"a b.txt\" \"a b\".\"txt\" \"\" \"a b.txt\" \"c.txt\" % %K %")
    );

    // a name behind its folder is one path; a list file holds the marked names
    let sep = std::path::MAIN_SEPARATOR;
    assert_eq!(r.app.fill("%P%N \"%P%N\"").unwrap(), format!("\"{dir}{sep}a b.txt\" \"{dir}{sep}a b.txt\""));
    let list = r.app.fill("%UF").unwrap();
    let text = std::fs::read_to_string(list.trim_matches('"')).unwrap();
    assert_eq!(text.lines().collect::<Vec<_>>(), ["a b.txt", "c.txt"]);
    // a command of one's own, by its name; one that calls itself ends with a message
    r.app.bars[2] = vec![
        Btn { name: "em_ziel".into(), cmd: "cd".into(), par: "%T".into(), ..Default::default() },
        Btn { name: "em_kreis".into(), cmd: "em_kreis".into(), ..Default::default() },
    ];
    r.app.command("em_Kreis");
    assert!(r.said().1.contains("ruft sich selbst auf"));
    r.app.command("em_ziel");
    r.settle();
    assert_eq!(r.dir(0), r.p("out"));
    r.go(0, "in");

    // the bar below the menu: kept in a file, with its looks
    r.menu("Konfigurieren", "Symbolleiste bearbeiten...");
    let file = r.p("my.bar");
    r.fill(0, &file.display().to_string());
    r.fill(1, "5");
    r.click(Role::Button, "OK", 0);
    assert!(bar(&r).3.contains("16 bis 64") && !file.exists());
    r.fill(1, "32");
    r.click(Role::Button, "Löschen", 0);
    r.click(Role::Button, "OK", 0);
    assert!(r.calm());
    // Same 8 px of surrounding space as the measured 24 px default in a 32 px bar.
    assert_eq!(r.app.bar_h(), 40.0);
    assert!(r.app.bars[0] == bars::standard(0)[1..]);
    assert!(r.read("my.bar").starts_with("[Buttonbar]\r\nButtoncount="));
    assert_eq!(r.app.set.free("bar.file0"), file.display().to_string());

    // files of buttons: loaded into either bar, shown as a list, or opened by a button
    let two =
        bars::file_text(&[made.clone(), Btn { cmd: "cm_SrcLong".into(), tip: "Liste".into(), ..Default::default() }]);
    std::fs::write(r.p("two.bar"), two).unwrap();
    std::fs::write(r.p("none.bar"), "nothing").unwrap();
    let two = r.p("two.bar").display().to_string();
    r.app.command(&format!("OPENBAR {}", r.p("none.bar").display()));
    assert!(r.said().1.contains("keine Buttons"));
    r.app.command(&format!("OPENBAR \"{two}\""));
    assert!(r.app.bars[0].len() == 2 && r.app.bars[0][0] == made && r.app.set.free("bar.file0") == two);
    r.app.command(&format!("OPENBAR2 {two}"));
    assert!(r.app.bars[1].len() == 2);
    let menu = bars::file_text(&[
        made.clone(),
        Btn::default(),
        Btn { cmd: "cm_SrcLong".into(), tip: "Als Liste".into(), ..Default::default() },
    ]);
    std::fs::write(r.p("menu.bar"), menu).unwrap();
    r.app.command(&format!("OPENBARMENU {}", r.p("menu.bar").display()));
    r.settle();
    assert!(matches!(&r.app.dlg, Dlg::Choice { options, .. } if options[..] == ["Zum Ziel", "Als Liste"]));
    r.click(Role::Button, "Als Liste", 0);
    r.settle();
    assert!(r.calm() && r.app.panels[0].mode == 0);
    r.app.bars[0].push(Btn { cmd: r.p("my.bar").display().to_string(), tip: "Andere".into(), ..Default::default() });
    r.settle();
    r.click(Role::Button, "Andere", 0);
    assert!(r.app.bars[0] == bars::standard(0)[1..]);
    // the buttons as a list for the keyboard
    r.app.command("cm_FocusButtonBar");
    r.settle();
    assert!(
        matches!(&r.app.dlg, Dlg::Choice { options, .. } if options.len() == bars::standard(0).iter().filter(|b| !b.gap()).count() - 1)
    );
    r.key(Key::Escape, NONE);
    assert!(r.calm());

    // a program with the name under the cursor, started in the folder the button names
    #[cfg(windows)]
    {
        let seen = r.p("out/seen.txt");
        let par = format!("/c copy /y \"{}\" seen.txt", r.p("in/a b.txt").display());
        r.app.bars[1].push(Btn {
            cmd: std::env::var("ComSpec").unwrap(),
            par,
            dir: r.p("out").display().to_string(),
            tip: "Kopie".into(),
            show: 1,
            ..Default::default()
        });
        r.settle();
        r.click(Role::Button, "Kopie", 0);
        let t = Instant::now();
        while !std::fs::read_to_string(&seen).is_ok_and(|t| t == "x") {
            assert!(t.elapsed() < Duration::from_secs(20), "the button's program did not run");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

/// The line between the panels, the trees beside them, and the switches that are commands only.
#[test]
fn panes_trees_and_switches() {
    let mut r =
        Rig::plain("panes", &[("sub/deep/", ""), ("sub/x.txt", "x"), ("other/", ""), ("a.txt", "a"), ("b.txt", "b")]);
    fn cmd(r: &mut Rig, line: &str) {
        r.app.command(line);
        r.settle();
    }
    let width = |r: &Rig, i: usize| r.app.x.rects[i].map_or(0.0, |q| q.width());
    // a place on the line below the buttons that stand on it
    let line = |r: &Rig| {
        let q = r.find(Role::Splitter, "Trennlinie", 0).expect("the line").1;
        pos2(q.center().x, q.bottom() - 6.0)
    };

    // the search box by command: typing moves the cursor
    cmd(&mut r, "cm_ShowQuickSearch");
    assert_eq!(r.app.panels[0].find.as_deref(), Some(""));
    r.text("b");
    assert_eq!((r.app.panels[0].find.as_deref(), r.cur(0)), (Some("b"), "b.txt"));
    r.key(Key::Escape, NONE);
    assert!(r.app.panels[0].find.is_none());
    cmd(&mut r, "cm_QuickSearch");
    assert_eq!(r.app.panels[0].find.as_deref(), Some(""));
    r.key(Key::Escape, NONE);

    // the line: by command, by its menu, by dragging, and back to the middle with a double click
    assert_eq!(width(&r, 0), width(&r, 1));
    cmd(&mut r, "cm_100Percent");
    assert!(r.app.split() == 1.0 && width(&r, 0) > 900.0 && r.app.x.rects[1].is_none());
    cmd(&mut r, "cm_50Percent");
    assert_eq!(width(&r, 0), width(&r, 1));
    let at = line(&r);
    r.mouse(at, PointerButton::Secondary, 1);
    r.click(Role::Button, "30%", 0);
    assert_eq!(r.app.set.free("split"), "30");
    assert!(width(&r, 0) < width(&r, 1));
    let (from, to) = (line(&r), pos2(760.0, at.y));
    let press = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: NONE };
    r.run(vec![Event::PointerMoved(from)], NONE);
    r.run(vec![press(from, true)], NONE);
    for _ in 0..3 {
        r.run(vec![Event::PointerMoved(to)], NONE);
    }
    r.run(vec![press(to, false)], NONE);
    r.run(vec![Event::PointerGone], NONE);
    r.settle();
    assert!(r.app.split() > 0.6 && width(&r, 0) > width(&r, 1), "{}", r.app.split());
    let at = line(&r);
    r.mouse(at, PointerButton::Primary, 2);
    assert!(r.app.split() == 0.5 && width(&r, 0) == width(&r, 1));

    // one tree for the active panel: a click and the cursor keys take the panel along
    r.go(0, "sub");
    cmd(&mut r, "cm_SeparateTree1");
    assert!(r.app.sep() == 1 && r.all(Role::Tree, "").len() == 1);
    assert!(r.sees(Role::TreeItem, "other") && r.sees(Role::TreeItem, "sub"), "{:?}", r.labels(Role::TreeItem));
    r.click(Role::TreeItem, "other", 0);
    assert_eq!((r.dir(0), r.app.x.tree_focus), (r.p("other"), Some(0)));
    r.key(Key::ArrowDown, NONE);
    assert_eq!(r.dir(0), r.p("other")); // the settings ask for Enter
    r.key(Key::Enter, NONE);
    assert_eq!((r.dir(0), r.app.x.tree_focus), (r.p("sub"), Some(0)));
    r.key(Key::Tab, NONE); // back to the files, in the same panel
    assert!(r.app.x.tree_focus.is_none() && r.app.active == 0);
    r.key(Key::ArrowDown, NONE);
    assert_eq!(r.dir(0), r.p("sub"));
    r.set("ansicht.baum_eingabe_druecken", "0");
    cmd(&mut r, "cm_FocusSrcTree");
    assert_eq!(r.app.x.tree_focus, Some(0));
    r.key(Key::ArrowUp, NONE);
    assert_eq!(r.dir(0), r.p("other"));
    r.key(Key::Escape, NONE);
    assert!(r.app.x.tree_focus.is_none());

    // a tree for each panel; the other commands
    cmd(&mut r, "cm_SeparateTree2");
    assert!(r.app.sep() == 2 && r.all(Role::Tree, "").len() == 2);
    cmd(&mut r, "cm_FocusRightTree");
    assert_eq!((r.app.x.tree_focus, r.app.active), (Some(1), 1));
    cmd(&mut r, "cm_FocusLeft");
    assert_eq!((r.app.x.tree_focus, r.app.active), (None, 0));
    cmd(&mut r, "cm_ToggleSeparateTree2");
    assert!(r.app.sep() == 0 && r.all(Role::Tree, "").is_empty());
    cmd(&mut r, "cm_SwitchSeparateTree");
    assert_eq!(r.app.sep(), 1);
    cmd(&mut r, "cm_ToggleSeparateTree1");
    assert_eq!(r.app.sep(), 0);
    cmd(&mut r, "cm_ToggleSeparateTree1");
    cmd(&mut r, "cm_SeparateTreeOff");
    assert_eq!((r.app.sep(), r.app.set.free("septree")), (0, "0"));

    // switches that turn a setting over
    for (line, key) in [
        ("cm_SwitchDirSort", "ansicht.sortieren_von_verzeichnissen"),
        ("cm_SwitchColorsByFileType", "farben.nach_typ"),
        ("cm_SwitchFileTipWindows", "ansicht.zeige_vollen_dateinamen"),
    ] {
        let was = r.app.set.on(key);
        cmd(&mut r, line);
        assert_eq!(r.app.set.on(key), !was, "{line}");
        cmd(&mut r, line);
        assert_eq!(r.app.set.on(key), was, "{line}");
    }

    // watching the folders pauses and goes on
    fn until(r: &mut Rig, want: impl Fn(&Rig) -> bool) {
        let t = Instant::now();
        while !want(r) {
            assert!(t.elapsed() < Duration::from_secs(20), "it never came: {:?}", r.names(1));
            std::thread::sleep(Duration::from_millis(20));
            r.run(vec![], NONE);
        }
    }
    r.app.set.set("refresh.refresh_beim_erzeugen", "1");
    until(&mut r, |r| r.app.x.watch.ready(false));
    cmd(&mut r, "cm_SwitchWatchDirs");
    assert!(r.app.x.watch_off);
    std::fs::write(r.p("new1.txt"), "1").unwrap();
    for _ in 0..25 {
        std::thread::sleep(Duration::from_millis(20));
        r.run(vec![], NONE);
    }
    assert!(!r.names(1).contains(&"new1.txt"));
    cmd(&mut r, "cm_SwitchWatchDirs");
    until(&mut r, |r| r.app.x.watch.ready(false));
    std::fs::write(r.p("new2.txt"), "2").unwrap();
    until(&mut r, |r| r.names(1).contains(&"new2.txt") && r.names(1).contains(&"new1.txt"));
}

/// The FTP commands beyond connecting and copying, against a server of our own on this computer.
#[test]
fn ftps_vault_settings_and_fallback_prompt() {
    let mut r = Rig::plain("ftps-vault", &[]);
    r.key(Key::F, CTRL);
    r.click(Role::Button, "Neue Verbindung...", 0);
    r.fill(0, "Sicher");
    r.fill(1, "files.example.org");
    r.fill(2, "example");
    r.click(Role::CheckBox, "FTPS (TLS)", 0);
    r.click(Role::CheckBox, "Bei jeder Verbindung fragen", 0);
    if cfg!(windows) {
        r.click(Role::CheckBox, "Eigenes Hauptpasswort verwenden", 0);
    }
    r.settle();
    r.fill(3, "synthetic-secret");
    r.fill(4, "synthetic unlock phrase");
    r.fill(5, "synthetic unlock phrase");
    r.click(Role::Button, "OK", 0);
    let cfg = r.app.conf_extra();
    assert!(cfg.contains("vault1:") && !cfg.contains("synthetic"));
    let mut fresh = Rig::plain("ftps-prompt", &[]);
    for line in cfg.lines().filter(|l| l.starts_with("ftp=")) {
        fresh.app.conf_line("ftp", &line[4..]);
    }
    assert!(fresh.app.ftps[0].ssl);
    fresh.app.ftp_with_pass(fresh.app.ftps[0].clone());
    fresh.settle();
    fresh.fill(0, "wrong passphrase");
    fresh.click(Role::Button, "OK", 0);
    assert!(fresh.app.busy.is_none());
    fresh.click(Role::Link, "Einmalig Serverpasswort eingeben", 0);
    fresh.click(Role::Button, "Abbrechen", 0);
    assert!(fresh.calm());
    assert_eq!(fresh.app.ftps, r.app.ftps);
}

#[test]
fn ftp_further_commands() {
    let big: Vec<u8> = (0..60_000u32).map(|n| (n % 251) as u8).collect();
    let (port, fs) = ftp::fake_server(&[
        ("/pub/readme.txt", "from the server".as_bytes()),
        ("/pub/.secret", "s".as_bytes()),
        ("/pub/big.bin", &big),
        ("/pub/docs/a.txt", "A".as_bytes()),
    ]);
    let mut r = Rig::plain("ftpmore", &[("down/", "")]);
    r.go(1, "down");
    fn cmd(r: &mut Rig, line: &str) {
        r.app.command(line);
        r.settle();
    }
    let log = r.p("ftp.log");
    let talk = || std::fs::read_to_string(&log).unwrap_or_default();
    let recs = |r: &Rig| r.app.set.recs("ftplist");
    let len = |r: &Rig, rel: &str| std::fs::metadata(r.p(rel)).map_or(0, |m| m.len());
    r.app.set.set("ftp.erzeuge_eine_logdatei", "1");
    r.app.set.set("ftp.logdatei", log.display().to_string());
    r.app.set.set("ftp.autom_wiederaufnahme_des", "0");

    // without a server each of them says what it needs
    cmd(&mut r, "cm_FtpAbort");
    assert_eq!(r.said(), pair("FTP", "Es läuft kein FTP-Befehl."));
    cmd(&mut r, "cm_FtpDownloadList");
    r.click(Role::Button, "Alle herunterladen", 0);
    assert!(r.labels(Role::Label).contains(&"Die Download-Liste ist leer."));
    r.click(Role::Button, "Abbrechen", 0);
    cmd(&mut r, "cm_FtpAddToList");
    assert_eq!(r.said(), pair("FTP", "Bitte zuerst im Fenster des Servers Dateien markieren."));
    cmd(&mut r, "cm_FtpResumeDownload");
    assert_eq!(r.said(), pair("FTP", "Bitte den Cursor auf eine Datei des Servers stellen."));

    // the quick connection with a URL: anonymous, not kept in the list
    r.key(Key::N, CTRL);
    r.fill(0, &format!("ftp://127.0.0.1:{port}"));
    r.click(Role::Button, "OK", 0);
    r.wait();
    assert!(r.calm(), "{}", talk());
    r.on("pub");
    r.key(Key::Enter, NONE);
    r.wait();
    assert_eq!(r.names(0), ["..", "docs", "big.bin", "readme.txt"]);

    // names with a leading dot, on and off
    cmd(&mut r, "cm_FtpHiddenFiles");
    r.wait();
    assert!(
        r.names(0).contains(&".secret") && talk().contains("> LIST -a"),
        "{:?} {:?} {}",
        r.names(0),
        r.app.set.free("ftp_hidden"),
        talk()
    );
    cmd(&mut r, "cm_FtpHiddenFiles");
    r.wait();
    assert_eq!(r.names(0), ["..", "docs", "big.bin", "readme.txt"]);

    // the transfer mode, for the open connection too; text cannot go on in the middle of a file
    cmd(&mut r, "cm_FtpSelectTransferMode");
    assert!(
        matches!(&r.app.dlg, Dlg::Choice { options, .. } if options[1].ends_with("(aktiv)") && !options[2].ends_with("(aktiv)"))
    );
    r.click(Role::Button, "Text (reiner Text, HTML)", 0);
    assert!(
        r.calm() && r.app.set.get("ftp.modus") == "2" && r.app.link().unwrap().login.lock().unwrap().conf.mode == 2
    );
    std::fs::write(r.p("down/readme.txt.part"), "from").unwrap();
    r.on("readme.txt");
    cmd(&mut r, "cm_FtpResumeDownload");
    r.asked();
    assert!(r.greyed("Fortsetzen"));
    r.click(Role::Button, "Abbrechen", 0);
    r.wait();
    assert_eq!(r.read("down/readme.txt.part"), "from");
    cmd(&mut r, "cm_FtpSelectTransferMode");
    r.click(Role::Button, "Binär (Archive, Programme, Bilder)", 0);
    assert_eq!(r.app.link().unwrap().login.lock().unwrap().conf.mode, 1);

    // a started download goes on behind what is there
    cmd(&mut r, "cm_FtpResumeDownload");
    r.wait();
    assert!(r.calm() && talk().contains("> REST 4"), "{}", talk());
    assert_eq!(r.read("down/readme.txt"), "from the server");
    assert!(!r.has("down/readme.txt.part"));
    cmd(&mut r, "cm_FtpResumeDownload");
    assert_eq!(r.said(), pair("FTP", "Im Zielfenster liegt kein angefangener Download dieser Datei."));
    r.on("big.bin");
    cmd(&mut r, "cm_FtpResumeDownload");
    assert_eq!(r.said(), pair("FTP", "Im Zielfenster liegt kein angefangener Download dieser Datei."));

    // a download that hangs is stopped by command; what came of it stays and is taken up again
    fs.lock().unwrap().insert("/.stall".into(), None);
    r.key(Key::F5, NONE);
    r.key(Key::Enter, NONE);
    assert!(r.app.busy.is_some());
    let t = Instant::now();
    while len(&r, "down/big.bin.part") == 0 {
        assert!(t.elapsed() < Duration::from_secs(10), "nothing came");
        std::thread::sleep(Duration::from_millis(5));
        r.run(vec![], NONE);
    }
    cmd(&mut r, "cm_FtpAbort");
    r.wait();
    assert!(r.calm() && !r.has("down/big.bin") && r.app.link().is_some());
    let have = len(&r, "down/big.bin.part");
    assert!(have > 0 && have <= 30_000, "{have}");
    cmd(&mut r, "cm_FtpResumeDownload");
    r.wait();
    assert!(r.calm() && talk().contains(&format!("> REST {have}")), "{}", talk());
    assert!(std::fs::read(r.p("down/big.bin")).unwrap() == big && !r.has("down/big.bin.part"));

    // the list of downloads for later: collected, shown, fetched
    std::fs::remove_file(r.p("down/readme.txt")).unwrap();
    r.mark(&["readme.txt", "docs"]);
    cmd(&mut r, "cm_FtpAddToList");
    assert_eq!(r.said(), pair("FTP", "2 neu, 2 insgesamt in der Download-Liste."));
    cmd(&mut r, "cm_FtpAddToList");
    assert_eq!(r.said(), pair("FTP", "0 neu, 2 insgesamt in der Download-Liste."));
    let docs = format!("ftp://127.0.0.1:{port}/pub/docs/ -> {}", r.p("down/docs").display());
    assert_eq!(recs(&r)[0], [docs]);
    cmd(&mut r, "cm_FtpDownloadList");
    r.click(Role::Button, "Alle herunterladen", 0);
    r.wait();
    assert!(r.calm() && recs(&r).is_empty() && r.app.link().is_some());
    assert_eq!(
        (r.read("down/readme.txt"), r.read("down/docs/a.txt")),
        ("from the server".to_string(), "A".to_string())
    );
    assert!(r.names(1).contains(&"docs"));

    // a list of an earlier version is read; what fails stays in it; the list can be emptied
    let to = r.p("down/x.txt").display().to_string();
    let old = [format!("127.0.0.1:{port}"), "/pub/gone.txt".into(), "f".into(), to];
    r.app.set.set_recs("ftplist", &[old.to_vec()]);
    cmd(&mut r, "cm_FtpDownloadList");
    r.click(Role::Button, "Alle herunterladen", 0);
    r.wait();
    assert!(r.said().1.contains("/pub/gone.txt: "));
    assert!(recs(&r).len() == 1 && r.app.link().is_some() && !r.has("down/x.txt"));
    cmd(&mut r, "cm_FtpDownloadList");
    r.click(Role::Button, "Leeren", 0);
    r.click(Role::Button, "OK", 0);
    assert!(r.calm() && recs(&r).is_empty());
}

#[test]
fn the_cross_in_the_title_closes_a_window() {
    let mut r = Rig::new("cross", &[("a.txt", "")]);
    for name in ["cm_ChangeStartMenu", "cm_DirectoryHotlist", "cm_ButtonConfig", "cm_SysInfo", "cm_Config"] {
        r.app.command(name);
        r.settle();
        assert!(!r.calm(), "{name}");
        r.click(Role::Button, "×", 0);
        r.settle();
        assert!(r.calm(), "{name}");
    }
}
