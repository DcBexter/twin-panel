//! The trash of the desktop (Linux): what is in it, putting it back, deleting it for good.
//! The trash can lie on slow drives, so all work with it runs in a thread.
#![cfg(all(unix, not(target_os = "macos")))]

use super::{egui, form, fsops, more, tr, App};
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::time::{Duration, UNIX_EPOCH};
use trash::os_limited::{list, purge_all, restore_all};
use trash::TrashItem;

/// What the window does with the ticked items.
#[derive(Clone, Copy, PartialEq)]
enum Act {
    List,
    Restore,
    Purge,
}

/// The items of the trash, and what went wrong.
type Found = (Vec<TrashItem>, String);

pub struct Win {
    items: Vec<TrashItem>,
    sel: Vec<bool>,
    /// a delete for good waits for a second click: of the ticked ones, or (true) of all
    ask: Option<bool>,
    note: String,
    work: Option<Receiver<Found>>,
}

pub fn open(app: &mut App) {
    let mut w = Win { items: vec![], sel: vec![], ask: None, note: String::new(), work: None };
    w.start(Act::List, vec![]);
    app.tool(w);
}

/// Does the work and reads the trash again.
fn work(act: Act, items: Vec<TrashItem>) -> Found {
    let mut bad = Vec::new();
    match act {
        Act::List => {}
        // one by one: a place that is taken again keeps none of the others back, and nothing is replaced
        Act::Restore => {
            for i in items {
                let to = i.original_path();
                bad.extend(restore_all([i]).err().map(|e| match e {
                    trash::Error::RestoreCollision { .. } => {
                        format!("Gibt es schon / exists already: {}", to.display())
                    }
                    e => format!("{}: {e}", to.display()),
                }));
            }
        }
        Act::Purge => bad.extend(purge_all(items).err().map(|e| e.to_string())),
    }
    let mut found = list().unwrap_or_else(|e| {
        bad.push(e.to_string());
        vec![]
    });
    // the newest first
    found.sort_by_key(|i| std::cmp::Reverse(i.time_deleted));
    (found, bad.join("\n"))
}

impl Win {
    fn start(&mut self, act: Act, items: Vec<TrashItem>) {
        let (tx, rx) = channel();
        std::thread::spawn(move || tx.send(work(act, items)));
        (self.work, self.ask) = (Some(rx), None);
    }

    /// The ticked items, or all.
    fn chosen(&self, all: bool) -> Vec<TrashItem> {
        self.items.iter().zip(&self.sel).filter(|(_, on)| all || **on).map(|(i, _)| i.clone()).collect()
    }

    /// Takes in what the thread found. True = work was finished.
    fn poll(&mut self, ctx: &egui::Context) -> bool {
        let Some(rx) = &self.work else { return false };
        let found = match rx.try_recv() {
            Ok(f) => f,
            Err(TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(100));
                return false;
            }
            Err(TryRecvError::Disconnected) => (vec![], "?".into()),
        };
        self.work = None;
        self.sel = vec![false; found.0.len()];
        (self.items, self.note) = found;
        true
    }

    fn rows(&mut self, ui: &mut egui::Ui) {
        more::sheet(ui, |ui| {
            let high = ui.spacing().interact_size.y;
            egui::ScrollArea::vertical().max_height(340.0).auto_shrink([false, true]).show_rows(
                ui,
                high,
                self.items.len(),
                |ui, seen| {
                    for n in seen {
                        let i = &self.items[n];
                        let when = UNIX_EPOCH + Duration::from_secs(i.time_deleted.max(0) as u64);
                        let (name, date) = (i.name.to_string_lossy(), fsops::stamp(when).1);
                        ui.horizontal(|ui| {
                            ui.checkbox(&mut self.sel[n], name);
                            ui.weak(format!("{date}   {}", i.original_parent.display()));
                        });
                    }
                },
            )
        });
    }

    /// The question before something is gone for ever.
    fn sure(&mut self, ui: &mut egui::Ui, all: bool, de: bool) {
        let n = self.chosen(all).len();
        let text =
            tr(de, "Endgültig löschen? Das lässt sich nicht rückgängig machen.", "Delete for good? No way back.");
        ui.colored_label(ui.visuals().error_fg_color, format!("{text}  ({n})"));
        ui.horizontal(|ui| {
            if more::push(ui, tr(de, "Endgültig löschen", "Delete for good")) {
                self.start(Act::Purge, self.chosen(all));
            }
            if more::push(ui, tr(de, "Nein", "No")) {
                self.ask = None;
            }
        });
    }
}

impl form::Tool for Win {
    fn show(&mut self, app: &mut App, ctx: &egui::Context, _enter: bool) -> bool {
        let de = app.de;
        if self.poll(ctx) {
            app.reload_keep();
        }
        let mut close = false;
        let closed = form::window(ctx, "trash", tr(de, "Papierkorb", "Trash"), 660.0, |ui| {
            let ready = self.work.is_none();
            self.head(ui, ready, de);
            self.rows(ui);
            if !self.note.is_empty() {
                ui.colored_label(ui.visuals().error_fg_color, self.note.as_str());
            }
            if let Some(all) = self.ask {
                return self.sure(ui, all, de);
            }
            more::buttons(ui, |ui| close = self.buttons(ui, ready, de));
        });
        !(closed || close)
    }
}

impl Win {
    /// Above the list: what is going on, or the box that ticks all.
    fn head(&mut self, ui: &mut egui::Ui, ready: bool, de: bool) {
        if !ready {
            ui.label(tr(de, "Einen Moment …", "One moment …"));
        } else if self.items.is_empty() {
            ui.label(tr(de, "Der Papierkorb ist leer.", "The trash is empty."));
        } else {
            let mut all = self.sel.iter().all(|s| *s);
            if ui.checkbox(&mut all, tr(de, "Alle", "All")).changed() {
                self.sel.fill(all);
            }
        }
    }

    /// The buttons below the list; true when the window is to close.
    fn buttons(&mut self, ui: &mut egui::Ui, ready: bool, de: bool) -> bool {
        let some = ready && self.sel.contains(&true);
        if more::push_if(ui, some, tr(de, "Wiederherstellen", "Restore")) {
            self.start(Act::Restore, self.chosen(false));
        }
        if more::push_if(ui, some, tr(de, "Löschen …", "Delete …")) {
            self.ask = Some(false);
        }
        if more::push_if(ui, ready && !self.items.is_empty(), tr(de, "Papierkorb leeren …", "Empty trash …")) {
            self.ask = Some(true);
        }
        more::push(ui, tr(de, "Schließen", "Close"))
    }
}

/// Works with a real trash, so it is run by hand with a folder of its own:
/// `XDG_DATA_HOME=$(mktemp -d) HOME=$XDG_DATA_HOME cargo test trash_and_back -- --ignored`.
#[cfg(test)]
#[test]
#[ignore]
fn trash_and_back() {
    let home = std::path::PathBuf::from(std::env::var_os("XDG_DATA_HOME").expect("a folder of its own"));
    let mine = |v: &Found| v.0.iter().filter(|i| i.original_parent == home).cloned().collect::<Vec<_>>();
    for n in ["a", "b", "c"] {
        std::fs::write(home.join(n), n).unwrap();
        trash::delete(home.join(n)).unwrap();
    }
    std::fs::write(home.join("a"), "new").unwrap();
    let all = work(Act::List, vec![]);
    assert_eq!((mine(&all).len(), all.1.as_str()), (3, ""));
    let back = mine(&all).into_iter().filter(|i| i.name != "c").collect();
    let left = work(Act::Restore, back);
    // the place of "a" is taken: it stays in the trash and says so, "b" is back all the same
    assert!(left.1.contains("exists already") && mine(&left).len() == 2);
    let read = |n: &str| std::fs::read_to_string(home.join(n)).unwrap_or_default();
    assert_eq!((read("a").as_str(), read("b").as_str(), read("c").as_str()), ("new", "b", ""));
    let end = work(Act::Purge, mine(&left));
    assert_eq!((mine(&end).len(), end.1.as_str()), (0, ""));
}
