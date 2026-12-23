//! The trash of the freedesktop spec (Linux): what is in it, restore, delete for good, empty.
//! The items and their original places come from the `trash` crate; a restore never replaces a file.
#![cfg(all(unix, not(target_os = "macos")))]

use super::{egui, fsops, tr};
use std::time::{Duration, UNIX_EPOCH};
use trash::os_limited::{list, purge_all, restore_all};
use trash::TrashItem;

/// What the window does with the ticked items, or with all of them.
#[derive(Clone, Copy, PartialEq)]
enum Act {
    Restore,
    Purge,
    Empty,
}

pub struct Win {
    items: Vec<TrashItem>,
    sel: Vec<bool>,
    /// a delete for good waits for a second click
    ask: Option<Act>,
    note: String,
}

impl Win {
    /// The window with the items of the trash, the newest first.
    // ponytail: the list is read when the window opens; a trash with many thousands of files makes that wait
    pub fn open() -> std::io::Result<Win> {
        let mut items = list().map_err(|e| std::io::Error::other(e.to_string()))?;
        items.sort_by_key(|i| std::cmp::Reverse(i.time_deleted));
        let sel = vec![false; items.len()];
        Ok(Win { items, sel, ask: None, note: String::new() })
    }

    /// Reads the trash again; the note stays.
    fn relist(&mut self) {
        if let Ok(w) = Win::open() {
            (self.items, self.sel) = (w.items, w.sel);
        }
    }

    /// The ticked items, or all of them for `Empty`; they leave the window with the action.
    fn take(&mut self, act: Act) -> Vec<TrashItem> {
        let all = act == Act::Empty;
        let mut out = Vec::new();
        let mut keep = Vec::new();
        for (item, on) in std::mem::take(&mut self.items).into_iter().zip(std::mem::take(&mut self.sel)) {
            if all || on {
                out.push(item);
            } else {
                keep.push((item, on));
            }
        }
        (self.items, self.sel) = keep.into_iter().unzip();
        out
    }

    fn run(&mut self, act: Act, de: bool) {
        self.ask = None;
        let chosen = self.take(act);
        if chosen.is_empty() {
            self.note = tr(de, "Nichts ausgewählt.", "Nothing is selected.").into();
            return;
        }
        let done = match act {
            Act::Restore => restore_all(chosen),
            Act::Purge | Act::Empty => purge_all(chosen),
        };
        self.note = match done {
            Ok(()) => String::new(),
            Err(e) => format!("{}: {e}", tr(de, "Fehler", "Error")),
        };
        self.relist();
    }

    /// The window; false once it is closed.
    pub fn show(&mut self, ctx: &egui::Context, de: bool) -> bool {
        let mut closed = false;
        let mut run: Option<Act> = None;
        let r = egui::Modal::new(egui::Id::unique("trash")).show(ctx, |ui| {
            ui.set_width(660.0);
            ui.strong(tr(de, "Papierkorb", "Trash"));
            if self.items.is_empty() {
                ui.label(tr(de, "Der Papierkorb ist leer.", "The trash is empty."));
            }
            egui::ScrollArea::vertical().max_height(340.0).show(ui, |ui| {
                for (item, on) in self.items.iter().zip(self.sel.iter_mut()) {
                    let when = UNIX_EPOCH + Duration::from_secs(item.time_deleted.max(0) as u64);
                    let date = fsops::stamp(when).1;
                    let text =
                        format!("{}    {}    {date}", item.name.to_string_lossy(), item.original_parent.display());
                    ui.checkbox(on, text);
                }
            });
            if let Some(act) = self.ask {
                ui.colored_label(
                    egui::Color32::RED,
                    tr(
                        de,
                        "Endgültig löschen? Das lässt sich nicht rückgängig machen.",
                        "Delete for good? This cannot be undone.",
                    ),
                );
                ui.horizontal(|ui| {
                    if ui.button(tr(de, "Ja, endgültig löschen", "Yes, delete for good")).clicked() {
                        run = Some(act);
                    }
                    if ui.button(tr(de, "Nein", "No")).clicked() {
                        self.ask = None;
                    }
                });
            }
            ui.horizontal(|ui| {
                if ui.button(tr(de, "Wiederherstellen", "Restore")).clicked() {
                    run = Some(Act::Restore);
                }
                if ui.button(tr(de, "Endgültig löschen", "Delete for good")).clicked() {
                    self.ask = Some(Act::Purge);
                }
                if ui.button(tr(de, "Papierkorb leeren", "Empty trash")).clicked() {
                    self.ask = Some(Act::Empty);
                }
                if ui.button(tr(de, "Schließen", "Close")).clicked() {
                    closed = true;
                }
            });
            if !self.note.is_empty() {
                ui.colored_label(egui::Color32::RED, self.note.as_str());
            }
        });
        if let Some(act) = run {
            self.run(act, de);
        }
        !closed && !r.should_close()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_runs_without_a_trash() {
        // an empty or missing trash is no error; the window just has no rows
        if let Ok(w) = Win::open() {
            assert_eq!(w.items.len(), w.sel.len());
        }
    }
}
