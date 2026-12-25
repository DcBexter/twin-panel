//! What the tool windows share: the window type every tool implements, input fields that
//! remember what was typed, three-state boxes, tabs and a folder chooser on top of a window.
use super::more;
use super::{conf, egui, App, Dlg, Path, PathBuf, Tree};
use rust_bausteine::look;

/// How many entries an input field keeps (the drop-down list of the field).
pub const HISTORY: usize = 20;

/// One tool window. `show` draws it for a frame and says whether it stays open.
/// A window the tool opens through the program (a message, the settings) comes to the front;
/// the tool is back once that window closes.
pub trait Tool: std::any::Any {
    fn show(&mut self, app: &mut App, ctx: &egui::Context, enter: bool) -> bool;
}

impl App {
    pub fn tool(&mut self, t: impl Tool) {
        self.dlg = Dlg::Tool(Box::new(t));
    }
}

/// The state of the tool window in front, when it is of type `T`.
pub fn state<T: Tool>(dlg: &mut Dlg) -> Option<&mut T> {
    match dlg {
        Dlg::Tool(t) => (t.as_mut() as &mut dyn std::any::Any).downcast_mut(),
        _ => None,
    }
}

/// The remembered entries of the field `name`, the newest first.
pub fn history(set: &conf::Settings, name: &str) -> Vec<String> {
    set.free(&format!("hist.{name}")).split('\t').filter(|s| !s.is_empty()).map(str::to_string).collect()
}

/// Puts `v` at the front of the entries of the field `name`.
pub fn remember(set: &mut conf::Settings, name: &str, v: &str) {
    let v = v.replace(['\t', '\n', '\r'], " ");
    if v.trim().is_empty() {
        return;
    }
    let mut list = history(set, name);
    list.retain(|x| *x != v);
    list.insert(0, v);
    list.truncate(HISTORY);
    // the settings take 8000 characters a value: the oldest entries go first
    while list.iter().map(|s| s.chars().count() + 1).sum::<usize>() > 8000 {
        list.pop();
    }
    set.set_free(&format!("hist.{name}"), &list.join("\t"));
}

/// A window in front of everything with its title; true = the person closed it (Esc, click beside it).
pub fn window(ctx: &egui::Context, id: &str, title: &str, width: f32, body: impl FnOnce(&mut egui::Ui)) -> bool {
    more::modal(ctx, id)
        .show(ctx, |ui| {
            ui.set_width(width);
            more::title(ui, title);
            body(ui);
        })
        .should_close()
}

/// A text field with the list of its earlier entries behind the arrow. `name` is what a screen reader calls it.
pub fn field(
    ui: &mut egui::Ui,
    id: &str,
    name: &str,
    text: &mut String,
    hist: &[String],
    width: f32,
) -> egui::Response {
    ui.horizontal(|ui| {
        // look: the arrow belongs to the field
        ui.spacing_mut().item_spacing.x = 2.0;
        let te = ui.add(egui::TextEdit::singleline(text).id_salt(id).desired_width(width - 22.0));
        more::describe(&te, name);
        ui.add_enabled_ui(!hist.is_empty(), |ui| {
            look::menu_button(ui, "▼", |ui| {
                ui.set_max_width(width.max(240.0));
                for h in hist {
                    if ui.button(h).clicked() {
                        *text = h.clone();
                        ui.close();
                    }
                }
            })
        });
        te
    })
    .inner
}

/// A fixed list to choose one entry from.
pub fn combo(ui: &mut egui::Ui, id: &str, cur: &mut usize, items: &[&str], width: f32) -> bool {
    let before = *cur;
    egui::ComboBox::from_id_salt(id).width(width).selected_text(items.get(*cur).copied().unwrap_or("")).show_ui(
        ui,
        |ui| {
            for (i, it) in items.iter().enumerate() {
                ui.selectable_value(cur, i, *it);
            }
        },
    );
    *cur != before
}

/// A box with three states: grey = leave as it is, ticked = yes, empty = no.
pub fn tri(ui: &mut egui::Ui, v: &mut Option<bool>, label: &str) -> egui::Response {
    let mut on = *v == Some(true);
    let r = ui.add(egui::Checkbox::new(&mut on, label).indeterminate(v.is_none()));
    if r.clicked() {
        *v = match *v {
            None => Some(true),
            Some(true) => Some(false),
            Some(false) => None,
        };
    }
    r
}

/// The row of tabs of a window.
pub fn tabs(ui: &mut egui::Ui, cur: &mut usize, names: &[&str]) {
    ui.horizontal(|ui| {
        for (i, n) in names.iter().enumerate() {
            ui.selectable_value(cur, i, *n);
        }
    });
    ui.separator();
}

/// A whole number in a text field, kept between `lo` and `hi`.
pub fn number(ui: &mut egui::Ui, v: &mut u64, lo: u64, hi: u64, width: f32) -> egui::Response {
    // look: no distance, a range
    ui.add_sized([width, ui.spacing().interact_size.y], egui::DragValue::new(v).range(lo..=hi).speed(0.1))
}

/// The folder tree on top of a tool window ("Verzeichnisbaum", ">>").
#[derive(Default)]
pub struct Pick(Option<Tree>);

impl Pick {
    pub fn open(&mut self, app: &App, at: &Path) {
        let at = if at.is_dir() { at.to_path_buf() } else { app.panels[app.active].dir.clone() };
        self.0 = Some(Tree::new(&at, app.hidden));
    }

    pub fn is_open(&self) -> bool {
        self.0.is_some()
    }

    /// Draws the tree while it is open; the folder once one is chosen.
    pub fn show(&mut self, app: &App, ctx: &egui::Context, enter: bool) -> Option<PathBuf> {
        let got = app.tree_pick(ctx, self.0.as_mut()?, enter)?;
        self.0 = None;
        got
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fields_remember_their_last_entries() {
        let mut set = conf::Settings::default();
        for i in 0..25 {
            remember(&mut set, "t", &format!("e{i}"));
        }
        remember(&mut set, "t", "e20");
        remember(&mut set, "t", "  ");
        let h = history(&set, "t");
        assert_eq!(h.len(), HISTORY);
        assert_eq!(&h[..3], ["e20", "e24", "e23"]);
        assert_eq!(h.iter().filter(|x| *x == "e20").count(), 1);
        assert!(history(&set, "other").is_empty());
    }
}
