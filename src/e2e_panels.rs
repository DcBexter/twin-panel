//! Panels and commands played through the keys: Shift with the page keys marks a range, command chains,
//! and the panels' names in a line the command line runs.
use super::e2e::{Rig, NONE, SHIFT};
use super::*;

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
    let s = startargs::Start { right: Some(sub.clone()), ..Default::default() };
    startargs::apply(&mut r.app, &s);
    r.settle();
    assert_eq!(r.app.panels[1].dir, sub);
}
