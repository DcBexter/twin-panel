//! Plays the tool windows through: multi-rename, synchronise, compare by content and find.
use super::*;
use crate::e2e::*;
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
    assert!(r.has("neu/a1.txt") && r.has("neu/b2.txt") && r.has("c.txt") && !r.has("a.txt"));
    // the list follows the files: the next run starts from where they are now
    r.fill(0, "x[N]");
    r.click(Role::Button, "Start!", 0);
    assert!(r.has("neu/xa1.txt"));
    r.click(Role::Button, "Schließen", 0);
    // a new window takes back both runs, one after the other
    open(&mut r);
    r.click(Role::Button, "Rückgängig", 0);
    assert!(r.has("neu/a1.txt"));
    r.click(Role::Button, "Rückgängig", 0);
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
    r.act(id, egui::accesskit::Action::SetValue, Some(egui::accesskit::ActionData::Value(path.into())));
    r.click(Role::Button, "Laden", 0);
    r.click(Role::Button, "OK", 0);
    r.click(Role::Button, "Start!", 0);
    assert_eq!((r.read("eins.txt"), r.read("zwei.txt")), ("1".into(), "2".into()));
}
