//! Paths completed in the command line while they are typed.
use super::{address, cmd_id, egui, fsops, more, pos2, Align2, App, Dlg, Key, Path, Rect};
use crate::raw::{At, Raw};

/// What the command line was last completed for.
#[derive(Default)]
pub struct Comp {
    /// the line as it was last looked at
    seen: String,
    /// bytes at the line's end that were appended, not typed
    tail: usize,
    /// where the last name of the path begins, and the names that would fit
    pub list: (usize, Vec<String>),
    /// the list is on screen, so the arrow keys and Tab are its own
    pub shown: bool,
    /// the name the arrow keys stand on
    pick: Option<usize>,
}

/// Whether the line changes the folder, and where its path begins.
fn word_start(line: &str) -> (bool, usize) {
    let cd = line.get(..3).is_some_and(|c| c.eq_ignore_ascii_case("cd "));
    let open = line.matches('"').count() % 2 == 1;
    let space = if cd { 3 } else { line.rfind(' ').map_or(0, |i| i + 1) };
    // behind an open quote a path may hold spaces
    (cd, line.rfind('"').filter(|_| open).map_or(space, |i| i + 1))
}

/// Where the name being typed begins in `line`, and what in the folders fits it (folders only after "cd").
/// ponytail: the folder is read in one go while typing; one on the network that does not answer at once offers nothing
pub fn completions(line: &str, dir: &Path) -> (usize, Vec<String>) {
    let (cd, start) = word_start(line);
    let word = &line[start..];
    let cut = word.rfind(['\\', '/']).map_or(0, |i| i + 1);
    let (base, leaf) = word.split_at(cut);
    // a plain word is a program or a command, not a path
    if (!cd && base.is_empty()) || matches!(leaf, "." | "..") || (base.is_empty() && leaf.is_empty()) {
        return (0, Vec::new());
    }
    let low = leaf.to_lowercase();
    let from = address::typed_path(dir, base);
    let mut v: Vec<String> = Some(&from)
        .filter(|d| fsops::there(d))
        .and_then(|d| std::fs::read_dir(d).ok())
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| !cd || e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| e.file_name().text())
        .filter(|n| n.to_lowercase().starts_with(&low))
        .collect();
    v.sort_by_key(|n| n.to_lowercase());
    v.truncate(12);
    (start + cut, v)
}

/// The names of the folder that fit what is typed are looked up again; the first fitting one is appended
/// when the name is not there yet, and the caret goes behind the typed part.
fn retype(
    cmdline: &mut String,
    c: &mut Comp,
    dir: &Path,
    set: &super::conf::Settings,
    ui: &egui::Ui,
    te: &egui::Response,
) {
    // the line without what was appended last time is what the person typed
    let typed = c.seen.len() - c.tail;
    let grown = cmdline.len() > typed && cmdline.get(..typed) == c.seen.get(..typed);
    (c.tail, c.pick) = (0, None);
    c.list = completions(cmdline, dir);
    let leaf = &cmdline[c.list.0.min(cmdline.len())..];
    let exact = c.list.1.iter().any(|n| n.eq_ignore_ascii_case(leaf));
    let rest = c
        .list
        .1
        .first()
        .filter(|_| grown && !exact && !leaf.is_empty())
        .and_then(|n| n.get(leaf.len()..))
        .map(str::to_string);
    if let Some(rest) = rest.filter(|r| !r.is_empty() && set.on("operation.namen_automatisch_anhaengen")) {
        let from = cmdline.chars().count();
        cmdline.push_str(&rest);
        c.tail = rest.len();
        // typed into the field itself, the next letter replaces what is selected
        if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), cmd_id()).filter(|_| te.has_focus()) {
            let to = egui::text::CCursor::new(cmdline.chars().count());
            state.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(from), to)));
            state.store(ui.ctx(), cmd_id());
        }
    }
    c.seen.clone_from(cmdline);
}

/// What was appended is shown like a selection.
fn tail_band(ui: &egui::Ui, te: &egui::Response, cmdline: &str, tail: usize) {
    let p = ui.painter();
    let width = |s: &str| p.layout_no_wrap(s.to_string(), more::font(), more::pal().ink).rect.width();
    let x = te.rect.left() + width(&cmdline[..cmdline.len() - tail]);
    let band = Rect::from_min_max(
        pos2(x, te.rect.top()),
        pos2((x + width(&cmdline[cmdline.len() - tail..])).min(te.rect.right()), te.rect.bottom()),
    );
    p.rect_filled(band, 0.0, ui.visuals().selection.bg_fill.gamma_multiply(0.45));
}

/// The list of fitting names above the command line; the number of the name clicked is returned.
fn completion_popup(ui: &egui::Ui, cmd: Rect, names: &[String], on: Option<usize>) -> Option<usize> {
    let mut pick = None;
    egui::Area::new(egui::Id::unique("complete"))
        .order(egui::Order::Foreground)
        .pivot(Align2::LEFT_BOTTOM)
        .fixed_pos(cmd.left_top())
        .show(ui.ctx(), |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.set_min_width(cmd.width().min(320.0));
                for (k, n) in names.iter().enumerate() {
                    if ui.selectable_label(on == Some(k), n.as_str()).clicked() {
                        pick = Some(k);
                    }
                }
            });
        });
    pick
}

impl App {
    /// A key goes to the command line: what was only appended makes room first. True when there was such a tail.
    pub fn comp_cut(&mut self) -> bool {
        let c = &mut self.x.comp;
        let n = std::mem::take(&mut c.tail);
        if n == 0 || self.cmdline != c.seen {
            return false;
        }
        self.cmdline.truncate(self.cmdline.len() - n);
        c.seen.clone_from(&self.cmdline);
        true
    }

    /// The keys of the list of names: the arrows choose, Tab takes the chosen or first name, Enter a chosen one.
    pub fn comp_key(&mut self, key: Key) -> bool {
        let c = &mut self.x.comp;
        let n = c.list.1.len();
        if !c.shown || n == 0 {
            return false;
        }
        let take = match (key, c.pick) {
            (Key::ArrowDown, k) => {
                c.pick = Some(k.map_or(0, |k| (k + 1) % n));
                return true;
            }
            (Key::ArrowUp, k) => {
                c.pick = Some(k.unwrap_or(0).checked_sub(1).unwrap_or(n - 1));
                return true;
            }
            (Key::Tab, k) => k.unwrap_or(0),
            (Key::Enter, Some(k)) => k,
            _ => return false,
        };
        self.comp_take(take);
        true
    }

    /// The `k`-th name of the list goes into the line, a folder with a separator behind it.
    fn comp_take(&mut self, k: usize) {
        let c = &mut self.x.comp;
        let Some(name) = c.list.1.get(k).cloned() else { return };
        (c.tail, c.pick, c.shown) = (0, None, false);
        let (cd, word) = word_start(&self.cmdline);
        let from = address::typed_path(&self.panels[self.active].dir, &self.cmdline[word..c.list.0]);
        self.cmdline.truncate(c.list.0);
        self.cmdline.push_str(&name);
        // a program would take a name with a space for two; the quote stays open while the path can go on
        if !cd && name.contains(' ') && self.cmdline.matches('"').count().is_multiple_of(2) {
            self.cmdline.insert(word, '"');
        }
        if from.at(&name).is_dir() {
            self.cmdline.push(std::path::MAIN_SEPARATOR);
        }
    }

    /// After the command line was drawn: the list of fitting names above it, and the first one appended.
    pub fn complete(&mut self, ui: &egui::Ui, te: &egui::Response, cmd: Rect) {
        let pan = &self.panels[self.active];
        let local = pan.remote.is_none() && pan.zip.is_none();
        if !local || !self.set.on("operation.pfade_auto_vervollstaendigen") {
            self.x.comp = Comp::default();
            return;
        }
        if self.cmdline != self.x.comp.seen {
            retype(&mut self.cmdline, &mut self.x.comp, &pan.dir, &self.set, ui, te);
        }
        self.x.comp.shown = false;
        let c = &self.x.comp;
        if c.tail > 0 && !te.has_focus() {
            tail_band(ui, te, &self.cmdline, c.tail);
        }
        let leaf = self.cmdline.get(c.list.0..).unwrap_or("");
        let busy = !matches!(self.dlg, Dlg::None) || self.job.is_some();
        if busy
            || self.cmdline.is_empty()
            || c.list.1.is_empty()
            || (c.list.1.len() == 1 && c.list.1[0].eq_ignore_ascii_case(leaf))
        {
            return;
        }
        let clicked = completion_popup(ui, cmd, &c.list.1, c.pick);
        self.x.comp.shown = true;
        if let Some(n) = clicked {
            self.comp_take(n);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_are_completed() {
        let d = std::env::temp_dir().join(format!("tp-ops-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("Alpha/inner")).unwrap();
        std::fs::create_dir_all(d.join("alps")).unwrap();
        std::fs::write(d.join("all.txt"), "x").unwrap();
        // after "cd": folders only, whatever the case
        assert_eq!(completions("cd al", &d), (3, vec!["Alpha".to_string(), "alps".to_string()]));
        // a path in any other line: files too
        assert_eq!(completions("view ./al", &d).1.len(), 3);
        assert_eq!(completions("cd Alpha/i", &d), (9, vec!["inner".to_string()]));
        // a plain word is no path, and the dots mean folders that are always there
        assert!(
            completions("al", &d).1.is_empty()
                && completions("cd ..", &d).1.is_empty()
                && completions("cd ", &d).1.is_empty()
        );
        std::fs::remove_dir_all(&d).unwrap();
    }
}
