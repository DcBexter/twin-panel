//! Panels and commands played through the keys: Shift with the page keys marks a range, command chains,
//! and the panels' names in a line the command line runs.
use super::e2e::{Rig, ALT, CTRL, NONE, SHIFT};
use super::*;
use egui::{Event, Modifiers as M, PointerButton, Pos2, Role};

#[test]
fn shift_with_the_long_jumps_marks_the_rows_passed() {
    let mut r = Rig::new("panel-shift", &[("a.txt", "1"), ("b.txt", "1"), ("c.txt", "1"), ("d.txt", "1")]);
    r.key(Key::End, SHIFT);
    // the parent row never takes a mark; the cursor stands on the last file
    assert_eq!(r.marked(0), ["a.txt", "b.txt", "c.txt", "d.txt"]);
    assert_eq!(r.cur(0), "d.txt");
    r.key(Key::Home, NONE);
    assert_eq!((r.marked(0).len(), r.cur(0)), (4, ".."), "a plain jump only moves the cursor");
}

#[test]
fn command_chains_run_one_after_the_other() {
    let mut r = Rig::new("panel-chain", &[("a.txt", "1")]);
    r.app.command("cm_SrcSortByCol2");
    r.settle();
    let alone = r.app.panels[0].sort;
    r.app.command("cm_SrcSortByCol1,cm_SrcSortByCol2");
    r.settle();
    assert_eq!(r.app.panels[0].sort, alone, "the chain ends where the last command leaves it");
}

#[test]
fn names_of_the_panels_fill_a_typed_line() {
    let mut r = Rig::new("panel-fill", &[("a.txt", "1")]);
    r.key(Key::ArrowDown, NONE);
    assert_eq!(r.app.fill("x %N y").unwrap(), "x \"a.txt\" y");
}

#[test]
fn a_typed_folder_opens_with_or_without_cd() {
    let mut r = Rig::new("panel-cd", &[("sub/", ""), ("a.txt", "1")]);
    let sub = r.p("sub");
    r.app.run_line("cd sub");
    r.settle();
    assert_eq!(r.app.panels[0].dir, sub);
    r.app.run_line("cd..");
    r.settle();
    r.app.run_line(&sub.display().to_string());
    r.settle();
    assert_eq!(r.app.panels[0].dir, sub, "a typed absolute folder is opened");
}

#[test]
fn start_arguments_set_the_panels_folders() {
    let mut r = Rig::new("panel-args", &[("sub/", ""), ("a.txt", "1")]);
    let sub = r.p("sub");
    let start = |r: &mut Rig, v: &[&str]| {
        let v: Vec<String> = std::iter::once("x").chain(v.iter().copied()).map(String::from).collect();
        let s = startargs::parse(&v, &r.p(""));
        startargs::apply(&mut r.app, &s);
        r.settle();
    };
    start(&mut r, &["/R=sub", "/P=R"]);
    assert_eq!((&r.app.panels[1].dir, r.app.active), (&sub, 1));
    // the parent of the last part, for the source: the active panel
    start(&mut r, &["/P", "/S", "sub"]);
    assert_eq!((r.dir(1), r.cur(1)), (r.p(""), "sub"));
    start(&mut r, &["/B", "sub"]);
    assert_eq!((r.app.tabs[0].len(), r.app.tab[0], &r.app.tabs[0][1].dir), (2, 0, &sub), "a tab behind the open one");
    // a list of tabs, written by this program and read again
    r.app.run_typed("SAVETABSL t.tab");
    r.settle();
    start(&mut r, &["--R=t.tab"]);
    assert_eq!(r.app.tabs[1].len(), 2);
    start(&mut r, &["/S=L:T3", "a.txt"]);
    assert!(matches!(&r.app.dlg, Dlg::View(v) if v.mode == 3) && r.app.x.alone);
}

/// Presses `button` at `from`, moves to `to` in steps and lets go there.
fn drag(r: &mut Rig, button: PointerButton, from: Pos2, to: Pos2, m: M) {
    for _ in 0..24 {
        r.run(vec![], m);
    }
    let press = |pos, pressed| vec![Event::PointerButton { pos, button, pressed, modifiers: m }];
    r.run(vec![Event::PointerMoved(from)], m);
    r.run(press(from, true), m);
    for q in [from + vec2(12.0, 3.0), from + (to - from) / 2.0, to, to] {
        r.run(vec![Event::PointerMoved(q)], m);
    }
    r.run(press(to, false), m);
    r.settle();
    r.run(vec![Event::PointerGone], NONE);
}

/// The middle of what carries `label`.
fn at(r: &Rig, role: Role, label: &str, nth: usize) -> Pos2 {
    r.find(role, label, nth).unwrap_or_else(|| panic!("no {label:?} in {:?}", r.labels(role))).1.center()
}

/// The name of a row in the left list.
fn name_at(r: &Rig, name: &str) -> Pos2 {
    r.find(Role::ListBoxOption, name, 0).unwrap().1.left_center() + vec2(30.0, 0.0)
}

#[test]
fn files_leave_the_window_and_come_back() {
    let files = [("a.txt", "1"), ("b.txt", "2"), ("one/x.txt", "x"), ("two/", "")];
    let mut r = Rig::new("panel-out", &files);
    let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    r.app.x.osdrag = Some(osdrag::Sys::Fake(seen.clone()));
    r.set("diverses.drag_drop_kopieren", "0");
    let left = PointerButton::Primary;
    let outside = pos2(-40.0, 300.0);
    // one row, then two marked ones: the files are handed over once, and nothing happens to them here
    let from = name_at(&r, "a.txt");
    drag(&mut r, left, from, outside, NONE);
    r.app.panels[0].entries.iter_mut().filter(|e| !e.is_dir).for_each(|e| e.selected = true);
    drag(&mut r, left, from, outside, SHIFT);
    assert_eq!(*seen.borrow(), [vec![r.p("a.txt")], vec![r.p("a.txt"), r.p("b.txt")]]);
    assert!(r.app.x.drag.is_none() && r.calm() && r.has("a.txt") && r.has("b.txt"));

    // dropped on this window again: the folder under the mouse gets them once, as if they had not left
    let press = |pos, pressed| vec![Event::PointerButton { pos, button: left, pressed, modifiers: NONE }];
    let to = name_at(&r, "two");
    r.run(vec![Event::PointerMoved(from)], NONE);
    r.run(press(from, true), NONE);
    for q in [from + vec2(12.0, 3.0), outside, outside, to] {
        r.run(vec![Event::PointerMoved(q)], NONE);
    }
    let (gone, back) = (r.app.x.out.as_ref().unwrap().paths.clone(), r.p("two"));
    r.app.dropped(gone);
    assert!(r.app.x.clip.take_waiting().is_none());
    r.run(vec![], NONE);
    assert!(r.calm(), "nothing is copied while the button is down");
    r.run(press(to, false), NONE);
    r.settle();
    assert!(back.join("a.txt").is_file() && back.join("b.txt").is_file() && r.has("a.txt"));
    // a program that says it moved them deletes nothing here
    r.app.x.out.as_ref().unwrap().flight.done.store(true, std::sync::atomic::Ordering::Relaxed);
    r.settle();
    assert!(r.has("a.txt") && r.has("b.txt"));
    // other files are another program's
    r.app.dropped(vec![r.p("one/x.txt")]);
    assert_eq!(r.app.x.clip.take_waiting(), Some(vec![r.p("one/x.txt")]));

    // Escape ends a drag for good: neither outside nor over the other panel anything happens
    let n = seen.borrow().len();
    let from = name_at(&r, "a.txt");
    let other = name_at(&r, "one");
    for _ in 0..24 {
        r.run(vec![], NONE);
    }
    r.run(vec![Event::PointerMoved(from)], NONE);
    r.run(press(from, true), NONE);
    r.run(vec![Event::PointerMoved(from + vec2(12.0, 3.0))], NONE);
    assert!(matches!(r.app.x.drag, Some(dnd::Drag::Files { .. })));
    r.key(Key::Escape, NONE);
    for q in [outside, outside, other] {
        r.run(vec![Event::PointerMoved(q)], NONE);
    }
    r.run(press(other, false), NONE);
    r.settle();
    assert!(r.calm() && r.app.x.drag.is_none() && !r.has("one/a.txt"));
    // files in an archive stay inside
    r.app.panels[0].zip = Some((r.p("x.zip"), String::new()));
    let from = name_at(&r, "b.txt");
    drag(&mut r, left, from, outside, NONE);
    assert_eq!(seen.borrow().len(), n);
}

#[test]
fn files_drop_on_folder_rows_path_parts_tabs_and_buttons() {
    use PointerButton::{Primary, Secondary};
    let mut r = Rig::new("panel-drop", &[("a.txt", "1"), ("b.txt", "2"), ("c.txt", "3"), ("sub/", ""), ("to/x/", "")]);
    r.set("diverses.drag_drop_kopieren", "0");
    r.go(1, "to");
    // a folder row of the same list, and with Shift a move into a folder of the other one
    let (from, to) = (name_at(&r, "a.txt"), name_at(&r, "sub"));
    drag(&mut r, Primary, from, to, NONE);
    r.wait();
    assert!(r.has("a.txt") && r.has("sub/a.txt") && !r.has("to/a.txt"));
    let (from, to) = (name_at(&r, "b.txt"), at(&r, Role::ListBoxOption, "x", 0));
    drag(&mut r, Primary, from, to, SHIFT);
    r.wait();
    assert!(!r.has("b.txt") && r.has("to/x/b.txt"));
    assert_eq!(r.dir(1), r.p("to"), "the other panel keeps its folder");
    // the first part of the path line of `sub` that is not the root: the folder above
    r.go(0, "sub");
    let line = format!("{}{}*.*", r.app.panels[0].shown(), std::path::MAIN_SEPARATOR);
    let path = r.find(Role::Label, &line, 0).unwrap_or_else(|| panic!("{line} in {:?}", r.labels(Role::Label))).1;
    std::fs::write(r.p("sub/up.txt"), "9").unwrap();
    r.app.reload();
    r.settle();
    let part = more_width(&r, &r.p(".").parent().unwrap().display().to_string());
    let (from, to) = (name_at(&r, "up.txt"), path.left_center() + vec2(14.0 + part + 8.0, 0.0));
    drag(&mut r, Primary, from, to, NONE);
    r.wait();
    assert!(r.has("up.txt"), "dropped on the part of the parent folder");
    // the right button asks first
    r.go(0, "");
    r.set("operation.markieren_mit_der", "1");
    let (from, to) = (name_at(&r, "c.txt"), name_at(&r, "sub"));
    drag(&mut r, Secondary, from, to, NONE);
    assert!(matches!(&r.app.dlg, Dlg::Choice { options, .. } if options.len() == 3));
    r.click(Role::Button, "Hierher verschieben", 0);
    r.wait();
    assert!(!r.has("c.txt") && r.has("sub/c.txt"));
    // a button that goes to a folder takes the files; the free room of the bar makes a new button
    r.app.bars[0].insert(0, bars::Btn::for_path(&r.p("to")));
    r.settle();
    let (from, to) = (name_at(&r, "a.txt"), at(&r, Role::Button, "to", 0));
    drag(&mut r, Primary, from, to, NONE);
    r.wait();
    assert!(r.has("to/a.txt"));
}

fn more_width(r: &Rig, s: &str) -> f32 {
    // look: a test
    r.ctx.fonts_mut(|f| f.layout_no_wrap(s.to_string(), more::font(), Color32::BLACK).size().x)
}

#[test]
fn the_right_button_marks_the_rows_it_passes() {
    let mut r = Rig::new("panel-mark", &[("a", "1"), ("b", "1"), ("c", "1"), ("d", "1")]);
    r.set("operation.markieren_mit_der", "0");
    let (from, to) = (name_at(&r, "b"), name_at(&r, "d"));
    drag(&mut r, PointerButton::Secondary, from, to, NONE);
    assert_eq!((r.marked(0), r.cur(0)), (vec!["b", "c", "d"], "d"));
    let (from, to) = (name_at(&r, "d"), name_at(&r, "c"));
    drag(&mut r, PointerButton::Secondary, from, to, NONE);
    assert_eq!(r.marked(0), ["b"], "from a marked row on it takes the marks away");
}

#[test]
fn tabs_and_buttons_move_with_the_mouse() {
    let mut r = Rig::new("panel-tabs", &[("one/", ""), ("two/", ""), ("three/", "")]);
    r.go(0, "one");
    for d in ["two", "three"] {
        let copy = r.app.panels[0].clone();
        r.app.tab_add(0, copy, true);
        r.go(0, d);
    }
    let tabs = |r: &Rig, i: usize| {
        (0..r.app.tabs[i].len().max(1))
            .map(|k| r.app.tab_panel(i, k).dir.file_name().unwrap().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
    };
    let middle = |r: &Rig, n: usize| at(r, Role::Tab, &tab_title(r.app.tab_panel(0, n), &r.app.opts), 0);
    assert_eq!((tabs(&r, 0), r.app.tab[0]), (vec!["one".into(), "two".into(), "three".into()], 2));
    let (from, to) = (middle(&r, 2), middle(&r, 0));
    drag(&mut r, PointerButton::Primary, from, to, NONE);
    assert_eq!((tabs(&r, 0), r.app.tab[0]), (vec!["three".into(), "one".into(), "two".into()], 0));
    // a tab that is not open moves on, the open one stays open
    let (from, to) = (middle(&r, 1), middle(&r, 2));
    drag(&mut r, PointerButton::Primary, from, to, NONE);
    assert_eq!((tabs(&r, 0), r.app.tab[0]), (vec!["three".into(), "two".into(), "one".into()], 0));
    // to the other panel
    let right = r.app.x.rects[1].unwrap().center();
    let from = middle(&r, 1);
    drag(&mut r, PointerButton::Primary, from, right, NONE);
    assert_eq!((tabs(&r, 0), tabs(&r, 1)[1].as_str(), r.app.tab[1]), (vec!["three".into(), "one".into()], "two", 1));
    assert_eq!(r.dir(1), r.p("two"));

    let first = r.app.bars[0][0].clone();
    let (from, to) = (at(&r, Role::Button, &first.tip(true), 0), at(&r, Role::Button, &r.app.bars[0][2].tip(true), 0));
    drag(&mut r, PointerButton::Primary, from, to, NONE);
    assert!(r.app.bars[0][2] == first, "the button took the place of the one it was dropped on");
}

/// A click with the right button.
fn right_click(r: &mut Rig, pos: Pos2) {
    r.mouse(pos, PointerButton::Secondary, 1);
}

#[test]
fn buttons_have_a_menu_and_symbols_by_number() {
    let mut r = Rig::new("panel-bar", &[("a.txt", "1"), ("other.bar", "[Buttonbar]\nButtoncount=1\ncmd1=cm_MkDir\n")]);
    let list = |r: &Rig| r.app.bars[0].iter().map(|b| b.tip(true)).collect::<Vec<_>>();
    let (before, first) = (list(&r), r.app.bars[0][0].tip(true));
    let pos = at(&r, Role::Button, &first, 0);
    right_click(&mut r, pos);
    r.click(Role::Button, "Ausschneiden", 0);
    assert_eq!(list(&r), before[1..]);
    let pos = at(&r, Role::Toolbar, "Symbolleiste", 0);
    // the free room of the bar takes the button at the end
    let room = r.find(Role::Toolbar, "Symbolleiste", 0).unwrap().1;
    right_click(&mut r, pos2(room.right() - 200.0, pos.y));
    r.click(Role::Button, "Einfügen", 0);
    assert_eq!(list(&r).last(), Some(&first));
    // a button for another bar shows it as a list, or in its place with a way back
    let mut b = bars::Btn { cmd: r.p("other.bar").display().to_string(), show: 1, ..Default::default() };
    r.app.bar_run(0, &b);
    assert!(matches!(&r.app.dlg, Dlg::Choice { options, .. } if options.len() == 1));
    r.settle();
    r.key(Key::Escape, NONE);
    b.show = 0;
    let before = list(&r);
    r.app.bar_run(0, &b);
    r.settle();
    assert_eq!(list(&r).len(), 1);
    let only = r.app.bars[0][0].tip(true);
    let pos = at(&r, Role::Button, &only, 0);
    right_click(&mut r, pos);
    r.click(Role::Button, "Vorige Symbolleiste", 0);
    assert_eq!(list(&r), before);
    #[cfg(windows)]
    {
        let dll = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32/shell32.dll");
        let (w, h, px) = sys::icon_at(&dll, 3, 32).unwrap();
        assert_eq!((w, h, px.len()), (32, 32, 32 * 32 * 4));
        assert!(px != sys::icon_at(&dll, 22, 32).unwrap().2 && sys::icon_at(&dll, 90_000, 32).is_none());
    }
}

#[test]
fn numbers_and_switches_behind_commands() {
    let mut r = Rig::new(
        "panel-params",
        &[("in/a.txt", "1"), ("in/b.txt", "22"), ("in/c.md", "3"), ("in/sub/", ""), ("out/a.txt", "1")],
    );
    r.go(0, "in");
    r.go(1, "out");
    let run = |r: &mut Rig, line: &str| {
        r.app.run_typed(line);
        r.settle();
    };
    // 1 on, 2 off, whatever it was
    for (line, on) in [("cm_SrcBySize 1", false), ("cm_SrcBySize 2", true), ("cm_SrcBySize 2", true)] {
        run(&mut r, line);
        assert_eq!(r.app.panels[0].sort, (2, on), "{line}");
    }
    run(&mut r, "cm_SrcByExt 1,cm_SrcByName 6");
    assert_eq!((r.app.panels[0].sort, &r.app.panels[0].x.more[..]), ((1, false), &[(0, true)][..]));
    let names = |r: &Rig| r.app.panels[0].entries.iter().map(|e| e.name.clone()).collect::<Vec<_>>();
    assert_eq!(names(&r), ["..", "sub", "c.md", "b.txt", "a.txt"], "by ending, then by name from the back");
    run(&mut r, "cm_SrcByName 1");
    assert!(r.app.panels[0].x.more.is_empty());
    let hidden = r.app.hidden;
    run(&mut r, "cm_SwitchHidSys 1,cm_SwitchHidSys 1");
    assert!(r.app.hidden);
    run(&mut r, if hidden { "cm_SwitchHidSys 1" } else { "cm_SwitchHidSys 2" });
    run(&mut r, "cm_100Percent 70,cm_50Percent -10");
    assert_eq!(r.app.split(), 0.6);
    run(&mut r, "cm_GoToFirstFile 1");
    assert_eq!(r.cur(0), "b.txt");
    run(&mut r, "SELECTFILESB s* *.md");
    assert_eq!(r.marked(0), ["sub", "c.md"]);
    run(&mut r, "SELECTFILESBU *");
    run(&mut r, "cm_CompareDirs 1");
    assert_eq!(r.marked(0), ["b.txt", "c.md"]);
    // folders without a window, and files copied as the switches say
    run(&mut r, "cm_MkDir /N=\"x y|z\"GL2");
    assert!(r.p("in/x y").is_dir() && r.dir(0) == r.p("in/z"));
    r.go(0, "in");
    r.mark(&["b.txt", "c.md"]);
    let to = r.p("in/z").display().to_string();
    run(&mut r, &format!("cm_Copy /T=\"{to}{}\"W=\"*.md\"G", std::path::MAIN_SEPARATOR));
    r.wait();
    assert!(r.p("in/z/c.md").is_file() && !r.p("in/z/b.txt").exists());
    // a name that is typed behind a command that needs one is asked for
    r.mark(&["b.txt", "c.md"]);
    run(&mut r, "SAVESELECTIONW");
    r.fill(0, "names.txt");
    r.key(Key::Enter, NONE);
    let saved = cmds::list_text(&std::fs::read(r.p("in/names.txt")).unwrap());
    assert_eq!(saved.lines().collect::<Vec<_>>(), ["b.txt", "c.md"]);
    // the same name again asks before it replaces
    run(&mut r, "SAVESELECTION names.txt");
    assert!(matches!(r.app.dlg, Dlg::Confirm { .. }));
    r.key(Key::Escape, NONE);
    r.app.run_typed("ZIPFROMLIST -9 l.zip names.txt");
    r.wait();
    assert_eq!(fsops::list_zip(&r.p("in/l.zip"), "").unwrap().len(), 2);
}

#[test]
fn chains_wait_and_do_not_run_forever() {
    let mut r = Rig::new("panel-wait", &[("sub/", ""), ("a.txt", "1")]);
    let sub = r.p("sub");
    r.app.run_typed("cm_Wait 60000,cd sub");
    r.run(vec![], NONE);
    r.run(vec![], NONE);
    assert_ne!(r.app.panels[0].dir, sub, "the pause holds the next command, not the window");
    r.app.x.wake = Some(Instant::now());
    r.settle();
    assert_eq!(r.app.panels[0].dir, sub);
    r.app.bars[2] = vec![bars::Btn { name: "em_a".into(), cmd: "em_a,cm_SrcByName".into(), ..Default::default() }];
    r.app.command("em_a");
    for _ in 0..90 {
        r.run(vec![], NONE);
    }
    assert!(r.said().1.contains("ruft sich selbst auf"));
    assert!(r.app.x.chain.is_empty());
}

#[test]
fn marks_for_parts_of_names_and_marked_files() {
    let mut r = Rig::new("panel-marks", &[("in/ab.txt", "1"), ("in/cd.md", "1"), ("in/ef", "1"), ("out/ab.txt", "2")]);
    r.go(0, "in");
    r.go(1, "out");
    r.on("ab.txt");
    let sep = std::path::MAIN_SEPARATOR;
    let (i, o) = (r.p("in").display().to_string(), r.p("out").display().to_string());
    let f = |r: &Rig, l: &str| r.app.fill(l).unwrap();
    assert_eq!(f(&r, "%N:~1,3 %N:~-0 %N:~-0,-9 %B"), "\"b.t\" \"ab\" \"txt\" \"in\"");
    assert_eq!(f(&r, "%C1 %C2"), format!("\"{i}{sep}ab.txt\" \"{o}{sep}ab.txt\""));
    assert_eq!(f(&r, "%Q%N %P%N"), format!("ab.txt {}{sep}ab.txt", i.replace(' ', "\\ ")).replace("\\\\ ", "\\ "));
    r.mark(&["ab.txt", "cd.md", "ef"]);
    assert_eq!(f(&r, "%S2 | %S+2 | %S-1 | %S+2-"), "\"ab.txt\" \"cd.md\" | \"cd.md\" | \"ef\" | \"cd.md\" \"ef\"");
    assert_eq!(f(&r, "\"x-%S-old%E.bak\""), "\"x-ab-old.txt.bak\" \"x-cd-old.md.bak\" \"x-ef-old.bak\"");
    r.app.active = 1;
    r.on("ab.txt");
    assert_eq!(f(&r, "%P %X%P %x%P"), format!("\"{o}\" \"{i}\" \"{o}\""));
    r.app.active = 0;
    // an alias takes the words behind it where its line says
    r.app.x.alias = vec![("geh".into(), "cd %A2".into())];
    r.app.run_typed(&r.app.alias("geh x in").unwrap());
}

#[test]
fn typed_places_and_names_completed_by_the_keyboard() {
    let mut r = Rig::plain("panel-places", &[("sub dir/in/a.txt", "1"), ("sum.txt", "b.jpg"), ("b.jpg", "2")]);
    // a pattern shows only what fits, and the name of a file puts the cursor on it
    r.app.run_typed("cd *.jpg");
    r.settle();
    assert_eq!(r.names(0), ["..", "sub dir", "b.jpg"]);
    r.app.run_typed("cd *.*");
    r.app.run_typed("cd sum.txt");
    r.settle();
    assert_eq!(r.cur(0), "sum.txt");
    // an archive, a folder in it, and up from there by a relative path
    r.app.run_typed("ZIPFROMLIST z.zip sum.txt");
    r.wait();
    r.app.run_typed("cd z.zip");
    r.wait();
    assert_eq!(r.app.panels[0].zip.as_ref().map(|z| z.1.as_str()), Some(""));
    r.app.run_typed("cd ..");
    r.settle();
    assert!(r.app.panels[0].zip.is_none());
    // the history knows the archive
    r.app.run_typed("cm_GotoPreviousDir");
    r.wait();
    assert_eq!(r.app.panels[0].spot(), r.p("z.zip"));
    r.app.run_typed("cm_GotoNextDir");
    r.settle();
    assert_eq!(r.app.panels[0].spot(), r.p(""));
    // the arrows walk through the list of names, Tab takes one, and the quote comes by itself
    r.set("operation.namen_automatisch_anhaengen", "0");
    r.text("view ./su");
    r.key(Key::ArrowDown, NONE);
    r.key(Key::ArrowDown, NONE);
    r.key(Key::ArrowUp, NONE);
    r.key(Key::Tab, NONE);
    assert_eq!(r.app.cmdline, format!("view \"./sub dir{}", std::path::MAIN_SEPARATOR));
    r.text("i");
    r.key(Key::Tab, NONE);
    assert_eq!(r.app.cmdline, format!("view \"./sub dir{0}in{0}", std::path::MAIN_SEPARATOR));
    assert_eq!(r.app.active, 0, "Tab went to the list, not to the other panel");
    r.key(Key::Escape, NONE);
    // the arrow keys and + may do something else
    r.app.set.set_recs(
        "keys",
        &[
            vec!["CTRL+LEFT".into(), "cm_SelectAll".into(), "".into()],
            vec!["+".into(), "cm_ClearAll".into(), "".into()],
        ],
    );
    r.app.settings_changed();
    r.key(Key::ArrowLeft, CTRL);
    assert!(!r.marked(0).is_empty());
    r.text("+");
    assert!(r.calm() && r.marked(0).is_empty());
    // Ctrl+*: a sign the main keyboard types with Shift, on 8 or on the key right of Ü
    let rec = |key: &str, cmd: &str| vec![key.to_string(), cmd.to_string(), String::new()];
    r.app.set.set_recs("keys", &[rec("CTRL+*", "cm_SelectAll"), rec("ALT+*", "cm_ClearAll")]);
    r.app.settings_changed();
    let ctrl_shift = CTRL | SHIFT;
    for key in [Key::Num8, Key::CloseBracket] {
        r.key(key, ctrl_shift);
        assert!(!r.marked(0).is_empty(), "{key:?}");
        r.run(vec![egui::Event::Text("*".into())], ALT);
        r.settle();
        assert!(r.marked(0).is_empty());
    }
    // a command for the key itself comes first
    r.app.set.set_recs("keys", &[rec("CTRL+*", "cm_SelectAll"), rec("CTRL+SHIFT+8", "cm_ClearAll")]);
    r.app.settings_changed();
    r.key(Key::CloseBracket, ctrl_shift);
    assert!(!r.marked(0).is_empty());
    r.key(Key::Num8, ctrl_shift);
    assert!(r.marked(0).is_empty());
    // keys that type a sign are called by their place on a US keyboard
    r.app.set.set_recs("keys", &[rec("CTRL+;", "cm_SelectAll"), rec("ALT+,", "cm_ClearAll")]);
    r.app.settings_changed();
    r.key(Key::Semicolon, CTRL);
    assert!(!r.marked(0).is_empty());
    r.key(Key::Comma, ALT);
    assert!(r.marked(0).is_empty());
}

#[test]
fn tab_files_and_the_lists_in_a_menu_of_ones_own() {
    let mut r = Rig::plain("panel-menus", &[("one/", ""), ("two/", ""), ("a.txt", "1")]);
    // saved from the menu, by a name without an ending
    r.go(0, "one");
    r.app.run_typed(&format!("cm_OpenNewTab,cd {}", r.p("two").display()));
    r.settle();
    r.menu("Tabs", "Tabs speichern...");
    r.fill(0, &r.p("work").display().to_string());
    r.key(Key::Enter, NONE);
    r.menu("Tabs", "Tab schließen");
    r.settle();
    assert!(r.p("work.tab").is_file(), "{:?}", r.info());
    assert!(r.app.tabs[0].len() < 2);
    // the same name again asks first
    r.app.run_typed(&format!("SAVETABS {}", r.p("work.tab").display()));
    r.settle();
    assert!(matches!(r.app.dlg, Dlg::Confirm { .. }));
    r.key(Key::Escape, NONE);
    r.menu("Tabs", "Tabs laden...");
    r.fill(0, &r.p("work").display().to_string());
    r.key(Key::Enter, NONE);
    assert_eq!((r.app.tabs[0].len(), r.dir(0)), (2, r.p("two")));
    // a file as Total Commander writes it, with a lock and a name
    let text = format!(
        "[activetabs]\r\n0_path={0}\r\n0_caption=Eins\r\n0_options=1|0|0|0|0|1|0\r\n1_path={0}\r\nactivetab=1\r\n",
        r.p("one").display()
    );
    std::fs::write(r.p("tc.tab"), text).unwrap();
    r.app.run_typed(&format!("OPENTABS {}", r.p("tc.tab").display()));
    r.settle();
    assert_eq!(
        (r.app.tabs[0].len(), r.app.tab[0], r.app.tabs[0][0].x.title.as_str(), r.app.tabs[0][0].x.lock),
        (2, 1, "Eins", 1)
    );
    // the start menu and the favourites have a place in a menu file
    r.app.starts = vec![favs::fav("Nach oben", "cd ..", "")];
    r.app.hot = vec![favs::fav("Zwei", &format!("cd {}", r.p("two").display()), "")];
    std::fs::write(r.p("my.mnu"), "STARTMENU \"Meins\"\nPOPUP \"Orte\"\n FAVOURITES\nEND_POPUP\n").unwrap();
    r.set("sprache.menuedatei", &r.p("my.mnu").display().to_string());
    r.menu("Orte", "Zwei");
    assert_eq!(r.dir(0), r.p("two"));
    r.menu("Meins", "Nach oben");
    assert_eq!(r.dir(0), r.p(""));
}

#[test]
fn columns_and_trees_get_wider_with_the_mouse() {
    let mut r = Rig::plain("panel-wide", &[("a.txt", "1234"), ("sub/", "")]);
    let edge = |r: &Rig, label: &str, n: usize| at(r, Role::Splitter, label, n);
    let pull = |r: &mut Rig, label: &str, n: usize, dx: f32| {
        let from = edge(r, label, n);
        drag(r, PointerButton::Primary, from, from + vec2(dx, 0.0), NONE);
        r.settle();
    };
    // the full list: the first edge is the one before the ending
    let was = r.app.set.num("format.tab_erw", 0, 5000);
    let x = edge(&r, "Spaltenbreite", 0).x;
    pull(&mut r, "Spaltenbreite", 0, -40.0);
    assert!((edge(&r, "Spaltenbreite", 0).x - (x - 40.0)).abs() < 3.0);
    assert!(r.app.set.num("format.tab_erw", 0, 5000) < was);
    // columns of ones own: the room comes from the neighbour, and a text can hold fields
    let set = ["Meine", "Bytes", "80", "1", "4", "Text", "120", "0", "[Größe] / [Erweiterung]"].map(String::from);
    r.app.set.set_recs("cols", &[set.to_vec()]);
    r.app.opts_changed();
    r.app.cols_set(0, 0);
    r.settle();
    pull(&mut r, "Spaltenbreite", 1, 30.0);
    let cols = &r.app.panels[0].list.views.sets[0].1;
    assert_eq!((cols[0].width, cols[1].width, cols[1].field), (110.0, 90.0, modes::TEXT));
    // the tree beside the lists
    r.app.sep_cmd(1);
    r.settle();
    let x = edge(&r, "Breite des Baums", 0).x;
    pull(&mut r, "Breite des Baums", 0, 50.0);
    assert!((edge(&r, "Breite des Baums", 0).x - (x + 50.0)).abs() < 3.0);
}

#[test]
fn the_main_window_follows_the_font() {
    let mut r = Rig::plain("panel-font", &[("a.txt", "1")]);
    r.size = egui::vec2(1500.0, 761.0);
    let wide = |r: &Rig, col: &str| r.find(Role::ColumnHeader, col, 0).unwrap().1.width();
    // how many times the text goes into its column; what the font of this test needs is no matter of the program
    let room = |r: &Rig, col: &str, s: &str| {
        let font = more::font_n(0);
        wide(r, col) / r.ctx.fonts_mut(|f| f.layout_no_wrap(s.into(), font, more::pal().ink).size().x)
    };
    let all = |r: &Rig| [room(r, "Datum", "24.12.2026 05:42"), room(r, "Attr.", "-a--"), room(r, "Größe", "<DIR>")];
    r.font("9");
    let (date, normal) = (wide(&r, "Datum"), all(&r));
    for pt in ["12", "15", "20"] {
        r.font(pt);
        let line = r.ctx.fonts_mut(|f| f.row_height(&more::font_n(1)));
        let bar = r.nodes.iter().find(|n| n.1.role() == Role::MenuBar).unwrap().1.bounds().unwrap();
        assert!((bar.y1 - bar.y0) as f32 >= line, "{pt} pt: a menu of {bar:?} for lines of {line}");
        for name in ["F5 Kopieren", ".."] {
            let b = r.find(Role::Button, name, 0).unwrap().1;
            assert!(b.height() >= line, "{pt} pt: {name} has {b:?} for lines of {line}");
        }
        let now = all(&r);
        assert!(now.iter().zip(normal).all(|(a, b)| *a > 0.95 * b), "{pt} pt: {now:?} instead of {normal:?}");
    }
    // the mouse moves a column: the others stay where the font had put them
    let big = wide(&r, "Datum");
    let from = at(&r, Role::Splitter, "Spaltenbreite", 0);
    drag(&mut r, PointerButton::Primary, from, from - vec2(30.0, 0.0), NONE);
    r.settle();
    assert!((wide(&r, "Datum") - big).abs() < 3.0, "{} instead of {big}", wide(&r, "Datum"));
    // a width of the user's own is none of the font's business
    for (k, v) in more::STOPS.iter().zip(["171", "222", "224", "277"]) {
        r.set(k, v);
    }
    let own = wide(&r, "Datum");
    assert!(own < big && (own - date).abs() < 4.0, "{own} instead of {date}");
}

#[test]
fn a_big_branch_shows_its_first_files_and_then_all() {
    let mut r = Rig::plain("panel-branch", &[("a/1.txt", "1"), ("a/b/2.txt", "1"), ("c/3.txt", "1"), ("4.txt", "1")]);
    #[cfg(unix)]
    std::os::unix::fs::symlink(r.p(""), r.p("a/b/up")).unwrap();
    let some = fsops::list_branch(&r.p(""), false, 2, |_| true).unwrap();
    assert!((2..4).contains(&some.len()));
    assert!(fsops::list_branch(&r.p(""), false, 9, |_| false).is_err(), "it can be stopped");
    r.app.run_typed("cm_DirBranch");
    r.settle();
    r.on("4.txt");
    r.mark(&["4.txt"]);
    // as after a scan that ended early
    r.app.panels[0].x.cut = true;
    std::fs::write(r.p("c/5.txt"), "new").unwrap();
    r.wait();
    assert_eq!((r.names(0).len(), r.cur(0), r.marked(0)), (6, "4.txt", vec!["4.txt"]));
    assert!(r.calm());
    // a slow drive: the window goes on with what came in time
    let dir = r.p("");
    assert!(matches!(first_files(&dir, false, Duration::ZERO), Ok((v, true)) if v.is_empty()));
    assert!(matches!(first_files(&dir, false, Duration::from_secs(60)), Ok((v, false)) if v.len() == 5));
    // too many files for the window: it shows the first ones; read again it keeps its rows until all are there
    for n in 0..60 {
        std::fs::create_dir(r.p(&format!("d{n:02}"))).unwrap();
        std::fs::write(r.p(&format!("d{n:02}/x.txt")), "x").unwrap();
    }
    let part = |r: &Rig| r.labels(Role::Label).iter().any(|l| l.starts_with("Liste unvollständig – "));
    r.app.reload();
    // the rest is not read, as after "Abbrechen"
    r.app.panels[0].x.cut = false;
    r.settle();
    assert!(part(&r), "{:?}", r.labels(Role::Label));
    r.app.reload();
    r.wait();
    assert_eq!(r.names(0).len(), 66);
    assert!(!part(&r));
    let first = format!("d00{}x.txt", std::path::MAIN_SEPARATOR);
    r.on(&first);
    r.mark(&["4.txt", &first]);
    r.app.reread(0, false);
    assert_eq!((r.names(0).len(), r.cur(0), r.marked(0).len()), (66, first.as_str(), 2));
    r.wait();
    assert_eq!((r.names(0).len(), r.cur(0), r.marked(0).len()), (66, first.as_str(), 2));
}

#[test]
fn lists_can_be_searched_and_tidied() {
    let mut r = Rig::plain("panel-lists", &[("one/", ""), ("two/", ""), ("three/", "")]);
    for d in ["one", "two", "three", ""] {
        r.go(0, d);
    }
    let rows = |r: &mut Rig| crate::form::state::<lists::ListWin>(&mut r.app.dlg).map(|w| w.rows.len());
    // a folder goes off the list for good, another opens in a new tab
    r.app.run_typed("cm_DirectoryHistoryNoThinning");
    r.settle();
    let n = rows(&mut r).unwrap();
    r.key(Key::ArrowDown, NONE);
    r.key(Key::Delete, NONE);
    assert!(rows(&mut r).unwrap() < n && !r.app.panels[0].hist.contains(&r.p("three")));
    assert_eq!(r.app.panels[0].hist[r.app.panels[0].hist_pos], r.app.panels[0].dir);
    r.text("wo lists");
    r.key(Key::Enter, CTRL);
    assert!(r.calm());
    assert_eq!((r.app.tabs[0].len(), r.dir(0)), (2, r.p("two")));
    // the tabs: one is closed, the other shown
    r.app.run_typed("cm_SrcTabsList");
    r.settle();
    r.click(Role::Button, "Tab schließen", 0);
    assert_eq!((r.app.tabs[0].len(), rows(&mut r)), (0, Some(1)));
    r.key(Key::Enter, NONE);
    // command lines
    r.app.cmd_hist = vec!["new".into(), "middle".into(), "old".into()];
    r.app.run_typed("cm_ShowCmdLineHistory");
    r.settle();
    r.click(Role::Button, "Entfernen", 0);
    r.key(Key::ArrowDown, NONE);
    r.key(Key::Enter, NONE);
    assert_eq!((r.app.cmdline.as_str(), r.app.cmd_hist.len()), ("old", 2));
}

#[test]
fn the_quick_filter_works_while_typing() {
    let files = [("apple.txt", "1"), ("pear.txt", "1"), ("pineapple.png", "1"), ("sub/apple.x", "1"), ("z.zip/", "")];
    let mut r = Rig::plain("panel-quick", &files);
    r.on("pear.txt");
    r.key(Key::S, CTRL);
    r.text("app");
    assert_eq!(r.names(0), ["..", "apple.txt", "pineapple.png"]);
    assert_eq!(r.app.panels[0].cursor, 1, "the cursor's file is gone");
    // the cursor moves in the short list, marks stay when the list grows again
    r.on("apple.txt");
    r.key(Key::Insert, NONE);
    r.key(Key::ArrowUp, NONE);
    r.text("*.p");
    assert_eq!(r.names(0), ["..", "pineapple.png"]);
    r.app.reload_keep(); // as the watcher does
    r.settle();
    r.key(Key::Backspace, NONE);
    r.key(Key::Backspace, NONE);
    assert_eq!((r.names(0).len(), r.app.panels[0].find.as_deref()), (3, Some("app*")));
    // a click elsewhere ends the typing, not the filter; the box takes it up again, the cross ends it
    r.app.panels[0].find = None;
    r.settle();
    r.click(Role::Button, "Filter: app*", 0);
    assert_eq!(r.app.panels[0].find.as_deref(), Some("app*"));
    r.click(Role::Button, "Filter aus", 0);
    assert_eq!((r.names(0).len(), r.app.panels[0].find.as_deref()), (6, None));
    r.key(Key::S, CTRL);
    r.text("zip");
    assert_eq!(r.names(0), ["..", "z.zip"], "folders too");
    r.key(Key::Escape, NONE);
    assert_eq!((r.names(0).len(), r.calm()), (6, true));
    // the quick search knows the wildcards too
    r.set("schnellsuche.schnelle_suche_im", "2");
    r.on("..");
    r.text("p*.png");
    assert_eq!(r.cur(0), "pineapple.png");
}

#[test]
fn saved_searches_filter_and_colour() {
    let mut r = Rig::plain("panel-saved", &[("big.txt", "123456789"), ("small.txt", "1"), ("sub/", "")]);
    let big = crate::find::Query { size_on: true, size_op: 1, size: 5, size_unit: 0, ..Default::default() };
    let text = crate::find::Query { text_on: true, text: "1".into(), ..Default::default() };
    r.app.set.set_recs("searches", &[big.rec("Big"), text.rec("Text")]);
    r.app.set.set_recs("types", &[vec![">Big".into(), "#ff0000".into()]]);
    r.set("farben.nach_typ", "1");
    let red = |r: &Rig, n: &str| {
        let e = r.app.panels[0].entries.iter().find(|e| e.name == n).unwrap();
        // look: a test
        more::row_colors(&r.app.opts, 0, e, false).1 == egui::Color32::RED
    };
    assert!(red(&r, "big.txt") && !red(&r, "small.txt") && !red(&r, "sub"));
    // the window for the filter offers the saved searches
    r.key(Key::F12, CTRL);
    r.click(Role::Button, "Big", 0);
    r.click(Role::Button, "OK", 0);
    assert_eq!((r.names(0), r.app.panels[0].x.filter.as_str()), (vec!["..", "sub", "big.txt"], ">Big"));
    r.app.filter_set(0, "<^sm.*t$");
    assert_eq!(r.names(0), ["..", "sub", "small.txt"]);
    // text in files: the files come in once they were read
    r.app.filter_set(0, ">Text");
    until(&mut r, |r| r.names(0) == ["..", "sub", "big.txt", "small.txt"]);
    r.key(Key::F10, CTRL);
    assert_eq!(r.names(0).len(), 4);
}

#[test]
fn drives_show_their_size_and_have_a_menu() {
    let mut r = Rig::plain("panel-drives", &[("sub/", "")]);
    r.app.last_dir.clear();
    let drive = r.app.drives[drive_index(&r.p(""), &r.app.drives).unwrap()].clone();
    let head = format!("[-{}-]", drive_name(&drive));
    r.key(Key::F1, egui::Modifiers::ALT);
    // the drives answer from threads of their own
    let end = Instant::now() + Duration::from_secs(20);
    let row = loop {
        r.settle();
        let row = r.labels(Role::Button).into_iter().find(|l| l.starts_with(&head)).unwrap().to_string();
        if row.contains("frei von") {
            break row;
        }
        assert!(Instant::now() < end, "{row}");
        std::thread::sleep(Duration::from_millis(20));
    };
    let pos = at(&r, Role::Button, &row, 0);
    right_click(&mut r, pos);
    assert!(!r.popup());
    r.click(Role::Button, "Im anderen Fenster öffnen", 0);
    r.settle();
    assert_eq!((r.dir(1), r.dir(0)), (drive.clone(), r.p("")));
    // a text of one's own in place of the volume's name; an empty one brings that back
    for text in ["Ablage", ""] {
        r.key(Key::F1, egui::Modifiers::ALT);
        let row = r.labels(Role::Button).into_iter().find(|l| l.starts_with(&head)).unwrap().to_string();
        let pos = at(&r, Role::Button, &row, 0);
        right_click(&mut r, pos);
        r.click(Role::Button, "Text in der Laufwerksliste...", 0);
        r.settle();
        r.key(Key::A, CTRL);
        r.key(Key::Delete, NONE);
        r.text(text);
        r.key(Key::Enter, NONE);
        r.key(Key::F1, egui::Modifiers::ALT);
        let named = |l: &&str| l.starts_with(&format!("{head}  Ablage"));
        assert_eq!(r.labels(Role::Button).into_iter().any(|l| named(&l)), !text.is_empty());
        r.key(Key::Escape, NONE);
    }
}

/// What the settings file would hold for the switch `k` now.
fn kept(r: &Rig, k: &str) -> bool {
    r.app.conf_extra().lines().any(|l| l == format!("set.{k}=1"))
}

#[test]
fn a_switch_with_four_on_top_is_not_kept() {
    let mut r = Rig::new("panel-unsaved", &[("a.txt", "1")]);
    let run = |r: &mut Rig, line: &str| {
        r.app.run_typed(line);
        r.settle();
    };
    let k = modes::AUTO;
    let on = |r: &Rig| (r.app.set.on(k), kept(r, k));
    let line = |n: u8| format!("cm_SwitchAutoViewModeSwitch {n}").replace("cm_Switch", "cm_Toggle");
    assert_eq!(on(&r), (false, false));
    run(&mut r, &line(5));
    assert_eq!(on(&r), (true, false), "on, but only for this run");
    run(&mut r, &line(4));
    assert_eq!(on(&r), (false, false));
    run(&mut r, &line(5));
    run(&mut r, &line(1));
    assert_eq!(on(&r), (true, false), "it was on already");
    run(&mut r, &line(2));
    run(&mut r, &line(1));
    assert_eq!(on(&r), (true, true), "switched without the 4 it is kept");
    run(&mut r, &line(6));
    assert_eq!(on(&r), (false, true));
}

#[test]
fn numbers_behind_more_commands() {
    let files = [("in/a.md", "1"), ("in/b.txt", "22"), ("tpl/x.txt", "Hello"), ("out/b.txt", "1"), ("out/a.md", "1")];
    let mut r = Rig::new("panel-more", &files);
    let run = |r: &mut Rig, line: &str| {
        r.app.run_typed(line);
        r.settle();
        r.wait();
    };
    r.go(0, "in");
    r.go(1, "out");
    // columns of a list: the name is 1, the size 2
    r.mark(&["b.txt"]);
    run(&mut r, "cm_CopyFpFileDetailsToClip 3");
    assert_eq!(r.copied.last().unwrap(), &format!("{}b.txt\t2", cmds::with_sep(r.app.panels[0].shown())));
    run(&mut r, "cm_CopyFileDetailsToClip 1");
    assert!(r.copied.last().unwrap().starts_with("Name\tGröße\tDatum\tAttribute\r\nb.txt\t2\t"));
    // another size is a difference on both sides; what is there on both is none for 1
    for (n, left) in [("", vec!["b.txt"]), (" 1", vec![]), (" 2", vec!["b.txt"])] {
        for p in ["in/b.txt", "out/b.txt", "in/a.md", "out/a.md"] {
            fsops::set_mtime(&r.p(p), std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_600_000_000)).unwrap();
        }
        r.app.reload();
        run(&mut r, &format!("cm_CompareDirsWithSubdirs{n}"));
        assert_eq!((r.marked(0), r.marked(1)), (left.clone(), left), "{n:?}");
        r.app.dlg = Dlg::None;
    }
    // names with placeholders, made from a template of the same ending; one that is there stays as it is
    let tpl = r.p("tpl").display().to_string();
    run(&mut r, &format!("cm_Edit /N=<<1-2>n[C].txt>L0T=\"{tpl}\""));
    assert_eq!((r.read("in/n1.txt"), r.read("in/n2.txt")), ("Hello".into(), "Hello".into()));
    run(&mut r, &format!("cm_Edit /N=\"b.txt|c.log\"L0T=\"{tpl}\""));
    assert_eq!((r.read("in/b.txt"), r.read("in/c.log")), ("22".into(), "".into()));
}

#[test]
fn locked_tabs_close_after_a_question() {
    let mut r = Rig::new("panel-locked", &[("a/x", "1"), ("b/x", "1")]);
    let run = |r: &mut Rig, line: &str| {
        r.app.run_typed(line);
        r.settle();
    };
    for d in ["a", "b"] {
        run(&mut r, "cm_OpenNewTab");
        r.go(0, d);
        r.app.panels[0].x.title = format!("title {d}"); // without one the title is the folder too
    }
    run(&mut r, "cm_ToggleLockCurrentTab");
    r.app.tab_switch(0, 0);
    run(&mut r, "cm_SrcTabsList 1");
    // the list leaves out the middle of a long path
    let dir = r.p("a").display().to_string().to_lowercase();
    let is_dir = |l: &&str| match l.to_lowercase().split_once('…') {
        Some((head, tail)) => head.len() > 3 && tail.len() > 3 && dir.starts_with(head) && dir.ends_with(tail),
        None => l.to_lowercase() == dir,
    };
    let rows = r.labels(Role::Button);
    assert!(rows.iter().any(is_dir), "folders, not titles: {rows:?}");
    r.key(Key::Escape, NONE);
    run(&mut r, "cm_CloseAllTabs 3");
    assert_eq!(r.app.tabs[0].len(), 3);
    r.key(Key::Enter, NONE);
    assert!(r.app.tabs[0].len() < 2);
}

/// Runs frames until `want` holds.
fn until(r: &mut Rig, mut want: impl FnMut(&mut Rig) -> bool) {
    let t = Instant::now();
    while !want(r) {
        assert!(t.elapsed() < Duration::from_secs(20), "it never came: {:?}", r.names(0));
        std::thread::sleep(Duration::from_millis(10));
        r.run(vec![], NONE);
    }
}

#[test]
fn text_in_files_filters_colours_and_picks_views() {
    let files = [("in/a.txt", "needle"), ("in/b.txt", "hay"), ("in/c.txt", "more needles"), ("other/x.txt", "hay")];
    let mut r = Rig::plain("panel-text", &files);
    let q = crate::find::Query { text_on: true, text: "needle".into(), ..Default::default() };
    r.app.set.set_recs("searches", &[q.rec("Needle")]);
    r.app.set.set_recs("types", &[vec![">Needle".into(), "#ff0000".into()]]);
    let rec = |f: &[&str]| f.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    r.app.set.set_recs("modes", &[rec(&["-"]), rec(&["Brief", "1"])]);
    r.app.set.set_recs("rules", &[rec(&["R", "1", "", ">Needle"])]);
    r.set("farben.nach_typ", "1");
    r.set(modes::AUTO, "1");
    let red = |r: &Rig| {
        let all = r.app.panels[0].entries.iter();
        // look: a test
        let red = all.filter(|e| more::row_colors(&r.app.opts, 0, e, false).1 == egui::Color32::RED);
        red.map(|e| e.name.clone()).collect::<Vec<_>>()
    };
    r.go(0, "other");
    r.app.went(0, Path::new(""));
    r.app.panels[0].dir = r.p("in");
    r.app.reload();
    r.app.went(0, &r.p("other"));
    until(&mut r, |r| red(r) == ["a.txt", "c.txt"] && r.app.panels[0].mode == 1);
    r.app.filter_set(0, ">Needle");
    assert_eq!(r.names(0), ["..", "a.txt", "c.txt"], "known by now");
    // a file that changes is read again, the others are not
    fsops::set_mtime(&r.p("in/a.txt"), std::time::UNIX_EPOCH + Duration::from_secs(1_600_000_000)).unwrap();
    std::fs::write(r.p("in/b.txt"), "a needle now").unwrap();
    r.app.reload();
    assert!(r.app.panels[0].x.looking);
    until(&mut r, |r| r.names(0) == ["..", "a.txt", "b.txt", "c.txt"] && !r.app.panels[0].x.looking);
    // a view mode may show the folder tree, and another one the list again
    r.app.set.set_recs("modes", &[rec(&["-"]), rec(&["Brief", "1"]), rec(&["Tree", "5"])]);
    r.app.opts_changed();
    r.app.mode_set(0, 2);
    r.settle();
    assert!(r.app.panels[0].tree.is_some());
    r.app.mode_set(0, 1);
    assert!(r.app.panels[0].tree.is_none());
}

/// On the row [..] with nothing marked there is nothing to copy or delete: the window says so.
#[test]
fn a_command_without_files_says_what_is_missing() {
    let mut r = Rig::new("nothing-marked", &[("a.txt", "1")]);
    let hint = "Bitte zuerst Dateien markieren oder den Cursor auf eine Datei stellen.";
    for (key, with) in [(Key::F5, NONE), (Key::F6, NONE), (Key::F8, NONE), (Key::F5, ALT), (Key::M, CTRL)] {
        r.key(key, with);
        assert_eq!(r.said(), ("Nichts markiert".into(), hint.into()), "{key:?}");
    }
    r.key(Key::ArrowDown, NONE);
    r.key(Key::F5, NONE);
    assert!(crate::copydlg::copy_of(&r.app.dlg).is_some());
}

/// Cancelling is no error: no message comes up. The folders differ, so none would come at the end either.
#[test]
fn a_comparison_that_is_cancelled_says_nothing() {
    let names: Vec<String> = (0..300).map(|n| format!("in/{n}/a.txt")).collect();
    let files: Vec<(&str, &str)> = names.iter().map(|n| (n.as_str(), "x")).chain([("out/", "")]).collect();
    let mut r = Rig::new("compare-cancel", &files);
    r.go(0, "in");
    r.go(1, "out");
    r.app.cmp_sub(0);
    r.app.busy.as_ref().unwrap().stop.store(true, std::sync::atomic::Ordering::Relaxed);
    r.wait();
    assert!(r.calm(), "{:?}", r.said());
}
