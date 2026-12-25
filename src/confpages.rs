//! The settings pages whose controls do more than hold a value: lists of the user's own (columns, view modes, rules for
//! them), buttons, and what a change sets off; and the small windows in front of the settings: a line of text, a choice, a
//! file, a set of columns.
use super::{
    address, arch, conf, conf_data, egui, fsops, history, jobsound, keys, modes, more, picks, text, thumbs, tools, tr,
    usermenu, vec2, viewer, Align2, App, Dlg, Key, Path, PathBuf, Rect,
};
use crate::more::Tip as _;
use crate::raw::{At, Raw};
use conf::Win;
use conf_data::{Ctl, PAGES};

pub enum Front {
    Text {
        title: String,
        text: String,
        then: fn(&mut Win, String),
    },
    Pick {
        title: String,
        items: Vec<String>,
        then: fn(&mut Win, usize),
    },
    /// file or folder for the setting `key`: the folder shown, the path as typed, the folder's rows (name, is a folder)
    File {
        key: String,
        dir: PathBuf,
        typed: String,
        rows: Vec<(String, bool)>,
    },
    /// a set of columns: its place in the list (none = a new one), its title, per column caption, width, right-aligned, field
    Cols {
        at: Option<usize>,
        title: String,
        cols: Vec<ColRow>,
    },
    /// font number `n` (list, main window, dialogs): the system's fonts (name, file), the picked one, the size as typed
    Font {
        n: usize,
        files: Vec<(String, String)>,
        pick: Option<usize>,
        pt: String,
    },
    /// the list `name` of the user's own as a table: per column caption and kind (see `more::table_ui`)
    Table {
        name: String,
        title: String,
        heads: Vec<(String, u8)>,
        rows: Vec<Vec<String>>,
    },
    /// the viewer's own settings
    View(viewer::Draft),
}

/// The controls that show fields 1 to 9 of the picked view mode's record.
const MODE_KEYS: [&str; 9] = [
    "modus.spalten",
    "modus.sortierung",
    "modus.absteigend",
    "modus.zusatz",
    "modus.tabfarbe",
    "modus.hinter",
    "modus.hinter2",
    "modus.befehle",
    "modus.prioritaet",
];
/// The list boxes whose picked row is kept in `Win::sel`.
const LISTS: [&str; 3] = ["spalten.liste", "modus.liste", "automodus.liste"];

fn folder(dir: &Path) -> Vec<(String, bool)> {
    let mut rows: Vec<(String, bool)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| (e.file_name().text(), e.path().is_dir()))
        .collect();
    rows.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.to_lowercase().cmp(&b.0.to_lowercase())));
    // ponytail: a folder shows its first 5000 entries; type the path for what lies beyond
    rows.truncate(5000);
    rows
}

impl Front {
    /// The chooser for the setting `key`: starts where its value points, or in `here`.
    pub fn file(key: &str, now: &str, here: &Path) -> Front {
        let p = Path::new(now);
        let dir = if p.is_dir() { p } else { p.parent().filter(|d| d.is_dir()).unwrap_or(here) }.to_path_buf();
        Front::File { key: key.into(), typed: dir.text(), rows: folder(&dir), dir }
    }
}

impl Win {
    /// The view modes' records, the default mode first, each with all its fields.
    fn modes(&self) -> Vec<Vec<String>> {
        let mut m = self.set.recs("modes");
        if m.is_empty() {
            m.push(vec!["-".into()]);
        }
        for r in &mut m {
            r.resize(11, String::new());
        }
        m
    }

    fn mode_names(&self, de: bool) -> Vec<String> {
        let name = |(n, r): (usize, &Vec<String>)| {
            if n == 0 && r[0] == "-" {
                tr(de, "<Standard>", "<Default>").to_string()
            } else {
                r[0].clone()
            }
        };
        self.modes().iter().enumerate().map(name).collect()
    }

    /// The entries of a list or drop-down list; some hold what the user made.
    pub fn items(&self, c: &Ctl, de: bool) -> Vec<String> {
        let titles = |name: &str| self.set.recs(name).into_iter().map(|mut r| r.swap_remove(0)).collect::<Vec<_>>();
        let fixed = || tr(de, c.items_de, c.items_en).split('|').map(String::from).collect::<Vec<_>>();
        match c.key {
            "spalten.liste" => titles("cols"),
            "automodus.liste" => titles("rules"),
            "modus.liste" | "automodus.modus" => self.mode_names(de),
            "modus.spalten" => fixed().into_iter().chain(titles("cols")).collect(),
            _ => fixed(),
        }
    }

    /// The value of a control that shows part of a list of the user's own.
    pub fn own_val(&self, key: &str) -> Option<String> {
        if let Some(n) = LISTS.iter().position(|k| *k == key) {
            return Some(self.sel[n].to_string());
        }
        if let Some(f) = MODE_KEYS.iter().position(|k| *k == key) {
            let v = self.modes().get(self.sel[1]).map(|r| r[f + 1].clone()).unwrap_or_default();
            // lists and tick boxes start at their first entry; the two text fields start empty
            return Some(if v.is_empty() && !matches!(f, 3 | 7) { "0".into() } else { v });
        }
        let rule_mode = || self.set.recs("rules").get(self.sel[2]).and_then(|r| r.get(1).cloned());
        (key == "automodus.modus").then(|| rule_mode().filter(|v| !v.is_empty()).unwrap_or_else(|| "0".into()))
    }

    pub fn own_put(&mut self, key: &str, v: &str) -> bool {
        if let Some(n) = LISTS.iter().position(|k| *k == key) {
            self.sel[n] = v.parse().unwrap_or(0);
        } else if let Some(f) = MODE_KEYS.iter().position(|k| *k == key) {
            let mut m = self.modes();
            if let Some(r) = m.get_mut(self.sel[1]) {
                r[f + 1] = v.into();
            }
            self.set.set_recs("modes", &m);
        } else if key == "automodus.modus" {
            let mut rules = self.set.recs("rules");
            if let Some(r) = rules.get_mut(self.sel[2]) {
                r.resize(r.len().max(2), String::new());
                r[1] = v.into();
                self.set.set_recs("rules", &rules);
            }
        } else {
            return false;
        }
        true
    }

    /// Usable or greyed, for the controls that depend on the picked row of a list.
    pub fn live(&self, c: &Ctl) -> Option<bool> {
        let own_mode = || self.sel[1] > 0 && self.sel[1] < self.modes().len();
        let rule = || self.sel[2] < self.set.recs("rules").len();
        match c.key {
            // the default mode has neither colours nor commands of its own
            "modus.loeschen"
            | "modus.tabfarbe"
            | "modus.pick_tabfarbe"
            | "modus.hinter"
            | "modus.pick_hinter"
            | "modus.hinter2"
            | "modus.pick_hinter2"
            | "modus.befehle"
            | "modus.befehle_plus" => Some(own_mode()),
            "automodus.loeschen"
            | "automodus.rahmen"
            | "automodus.mehr_unterregeln"
            | "automodus.weniger_unterregeln"
            | "automodus.modus" => Some(rule()),
            "" if !c.on && self.page == 8 => Some(own_mode()),
            "" if !c.on && self.page == 9 => Some(rule()),
            "spalten.bearbeiten" | "spalten.kopieren" | "spalten.loeschen" => {
                Some(self.sel[0] < self.set.recs("cols").len())
            }
            _ => self.form_live(c),
        }
    }

    /// How many sub-rules the picked rule shows.
    fn subs(&self) -> usize {
        match self.set.recs("rules").get(self.sel[2]) {
            Some(r) => r.len().saturating_sub(2).div_ceil(2).clamp(1, 6),
            None => 0,
        }
    }

    /// The picture of the picked view mode's tab: 0 = none, else the picture's number plus one.
    pub fn tab_icon(&self) -> u8 {
        self.modes().get(self.sel[1]).and_then(|r| r[10].parse().ok()).unwrap_or(0)
    }

    /// How high the frame around the conditions of the picked rule is.
    pub fn rules_height(&self) -> f32 {
        12.0 + 28.0 * self.subs().max(1) as f32
    }

    /// The conditions of the picked rule, inside the frame `r`: a folder and file types each.
    pub fn rule_rows(&mut self, ui: &mut egui::Ui, r: Rect, de: bool) {
        let (n, subs) = (self.sel[2], self.subs());
        let mut rules = self.set.recs("rules");
        let Some(rule) = rules.get_mut(n) else {
            let hint = tr(de, "Zuerst eine Regel anlegen.", "Make a rule first.");
            text(
                ui.painter(),
                r.left() + 10.0,
                r.center().y,
                Align2::LEFT_CENTER,
                hint,
                ui.visuals().weak_text_color(),
            );
            return;
        };
        rule.resize(2 + 2 * subs, String::new());
        let hints = [
            tr(de, "Ordner, etwa *Fotos*", "Folder, such as *photos*"),
            tr(de, "Dateien, etwa *.jpg oder >Suche", "Files, such as *.jpg or >search"),
        ];
        let w = (r.width() - 40.0) / 2.0;
        let mut changed = false;
        for (k, f) in rule[2..].iter_mut().enumerate() {
            let (row, right) = (k / 2, k % 2);
            let at = r.min + vec2(28.0 + right as f32 * (w + 6.0), 8.0 + 28.0 * row as f32);
            let spot = Rect::from_min_size(at, vec2(w, 24.0));
            if right == 0 {
                let no = (row + 1).to_string();
                text(ui.painter(), r.left() + 12.0, spot.center().y, Align2::LEFT_CENTER, &no, more::pal().ink);
            }
            let field =
                egui::TextEdit::singleline(f).char_limit(500).align(egui::Align2::LEFT_CENTER).hint_text(hints[right]);
            changed |= conf::cell(ui, spot, (PAGES.len(), k), true).add_sized(spot.size(), field).changed();
        }
        if changed {
            self.set.set_recs("rules", &rules);
        }
    }

    fn mode_add(&mut self, title: String) {
        let mut m = self.modes();
        if !title.is_empty() {
            m.push(vec![title]);
            self.sel[1] = m.len() - 1;
            self.set.set_recs("modes", &m);
        }
    }

    fn mode_title(&mut self, title: String) {
        let mut m = self.modes();
        if let Some(r) = m.get_mut(self.sel[1]) {
            r[0] = title;
            self.set.set_recs("modes", &m);
        }
    }

    fn mode_field(&mut self, f: usize, v: String) {
        let mut m = self.modes();
        if let Some(r) = m.get_mut(self.sel[1]) {
            r[f] = v;
            self.set.set_recs("modes", &m);
        }
    }

    fn order_add(&mut self, n: usize) {
        let now = self.own_val("modus.zusatz").unwrap_or_default();
        let one = format!("{}{}", if n % 2 == 1 { "-" } else { "" }, modes::ORDERS[n / 2 % 4]);
        self.mode_field(4, if now.trim().is_empty() { one } else { format!("{}, {one}", now.trim()) });
    }

    /// Adds a command to the start list of the mode, picked in the command chooser.
    pub fn cmd_add(&mut self, one: &str) {
        let now = self.own_val("modus.befehle").unwrap_or_default();
        self.mode_field(8, if now.trim().is_empty() { one.to_string() } else { format!("{}, {one}", now.trim()) });
    }

    fn icon_set(&mut self, n: usize) {
        if let Some(i) = modes::tab_icons(true).get(n) {
            self.mode_field(10, i.0.to_string());
        }
    }

    fn rule_add(&mut self, title: String) {
        let mut rules = self.set.recs("rules");
        if !title.is_empty() {
            rules.push(vec![title, "0".into(), String::new(), String::new()]);
            self.sel[2] = rules.len() - 1;
            self.set.set_recs("rules", &rules);
        }
    }

    /// A button of the three pages. False = not one of them.
    pub fn push(&mut self, key: &str, de: bool) -> bool {
        let [s0, s1, s2] = self.sel;
        let mut sets = self.set.recs("cols");
        let mut modes = self.modes();
        let mut rules = self.set.recs("rules");
        let ask = |title: &str, text: &str, then: fn(&mut Win, String)| {
            Some(Front::Text { title: title.into(), text: text.into(), then })
        };
        let pick = |title: &str, items: Vec<String>, then: fn(&mut Win, usize)| {
            Some(Front::Pick { title: title.into(), items, then })
        };
        self.note.clear();
        match key {
            "spalten.neu" => {
                let first = (tr(de, "Größe", "Size").to_string(), "80".to_string(), true, "0".to_string());
                self.front = Some(Front::Cols { at: None, title: String::new(), cols: vec![first] });
            }
            "spalten.bearbeiten" | "spalten.kopieren" | "spalten.loeschen" if s0 >= sets.len() => {
                self.note = tr(de, "Erst einen Eintrag der Liste wählen.", "Pick an entry of the list first.").into();
            }
            "spalten.bearbeiten" => {
                let col = |c: &[String]| (c[0].clone(), c[1].clone(), c[2] == "1", c[3].clone());
                let cols = sets[s0][1..].as_chunks::<4>().0.iter().map(|c| col(c)).collect();
                self.front = Some(Front::Cols { at: Some(s0), title: sets[s0][0].clone(), cols });
            }
            "spalten.kopieren" => {
                let mut r = sets[s0].clone();
                r[0] += tr(de, " (Kopie)", " (copy)");
                sets.push(r);
                self.sel[0] = sets.len() - 1;
                self.set.set_recs("cols", &sets);
            }
            "spalten.loeschen" => {
                sets.remove(s0);
                self.drop_column_set(&mut modes, s0, &sets);
            }
            "modus.hinzu" => {
                self.front = ask(tr(de, "Name der neuen Ansicht:", "Name of the new view mode:"), "", Win::mode_add)
            }
            "modus.titel" => {
                let now = modes.get(s1).map_or("", |r| r[0].as_str()).trim_start_matches('-');
                self.front = ask(tr(de, "Name der Ansicht:", "Title of the view mode:"), now, Win::mode_title);
            }
            "modus.loeschen" if s1 > 0 && s1 < modes.len() => {
                modes.remove(s1);
                drop_mode_rules(&mut rules, s1);
                self.set.set_recs("modes", &modes);
                self.set.set_recs("rules", &rules);
                self.sel[1] = s1 - 1;
            }
            "modus.zusatz_plus" => {
                let names = [("Name", "Name"), ("Erweiterung", "Extension"), ("Größe", "Size"), ("Datum", "Date")];
                let (up, down) = (tr(de, "aufsteigend", "ascending"), tr(de, "absteigend", "descending"));
                let items = names
                    .iter()
                    .flat_map(|n| [format!("{}, {up}", tr(de, n.0, n.1)), format!("{}, {down}", tr(de, n.0, n.1))])
                    .collect();
                self.front = pick(tr(de, "Weitere Sortierung", "Further order"), items, Win::order_add);
            }
            "modus.symbol_waehlen" => {
                let items = modes::tab_icons(de).into_iter().map(|i| i.1).collect();
                self.front = pick(tr(de, "Symbol für den Tab", "Symbol for the tab"), items, Win::icon_set);
            }
            // the command chooser opens from the settings window itself (push_in_program)
            "modus.befehle_plus" => return false,
            "automodus.hinzu" => {
                self.front = ask(tr(de, "Name der neuen Regel:", "Name of the new rule:"), "", Win::rule_add)
            }
            "automodus.loeschen" if s2 < rules.len() => {
                rules.remove(s2);
                self.set.set_recs("rules", &rules);
                self.sel[2] = s2.min(rules.len().saturating_sub(1));
            }
            "automodus.mehr_unterregeln" | "automodus.weniger_unterregeln" if s2 < rules.len() => {
                let subs = self.subs();
                let more = key.ends_with("mehr_unterregeln");
                let want = if more { (subs + 1).min(6) } else { subs.saturating_sub(1).max(1) };
                rules[s2].resize(2 + 2 * want, String::new());
                self.set.set_recs("rules", &rules);
            }
            _ => return self.push_more(key, de),
        }
        true
    }

    /// Takes the view modes' columns of the removed set along: the modes that showed it fall back to none,
    /// the sets behind it move up. The list of sets is already written without it.
    fn drop_column_set(&mut self, modes: &mut [Vec<String>], s0: usize, sets: &[Vec<String>]) {
        // a view mode that showed these columns leaves the list as it is; the sets behind move up
        for m in modes.iter_mut() {
            match m[1].parse::<usize>() {
                Ok(v) if v == 6 + s0 => m[1] = "0".into(),
                Ok(v) if v > 6 + s0 => m[1] = (v - 1).to_string(),
                _ => {}
            }
        }
        self.set.set_recs("cols", sets);
        if !self.set.recs("modes").is_empty() {
            self.set.set_recs("modes", modes);
        }
        self.sel[0] = s0.min(sets.len().saturating_sub(1));
    }

    /// The small window in front of the settings, when one is open.
    pub fn front_ui(&mut self, ctx: &egui::Context, de: bool) {
        let Some(mut f) = self.front.take() else { return };
        let mut rep = Reply::default();
        let cancel_text = tr(de, "Abbrechen", "Cancel");
        let r = more::modal(ctx, "front").show(ctx, |ui| match &mut f {
            Front::Text { title, text, .. } => text_ui(ui, cancel_text, title, text, &mut rep),
            Front::Pick { title, items, .. } => pick_ui(ui, cancel_text, title, items, &mut rep),
            Front::File { dir, typed, rows, .. } => file_ui(ui, de, cancel_text, dir, typed, rows, &mut rep),
            Front::Cols { title, cols, .. } => cols_ui(ui, de, cancel_text, title, cols, &mut rep),
            Front::Font { files, pick, pt, .. } => {
                (rep.done, rep.reset, rep.cancel) = more::font_ui(ui, de, files, pick, pt)
            }
            Front::Table { title, heads, rows, .. } => {
                (rep.done, rep.cancel) = more::table_ui(ui, de, title, heads, rows)
            }
            Front::View(d) => {
                ui.set_width(560.0);
                if let Some(ok) = viewer::conf_ui(ui, de, d) {
                    (rep.done, rep.cancel) = (ok, !ok);
                }
            }
        });
        if rep.cancel || r.should_close() {
            return;
        }
        if let (Front::File { dir, typed, rows, .. }, Some(d)) = (&mut f, rep.go.take()) {
            (*typed, *rows, *dir) = (d.text(), folder(&d), d);
        }
        self.front_result(f, rep, de);
    }

    /// Acts on what the small window was closed with: stores the value, or keeps the window open.
    fn front_result(&mut self, f: Front, rep: Reply, de: bool) {
        let Reply { done, picked, chosen, reset, .. } = rep;
        match f {
            Front::Text { text, then, .. } if done => then(self, text.trim().to_string()),
            Front::Pick { then, .. } if picked.is_some() => then(self, picked.unwrap_or(0)),
            Front::File { key, .. } if chosen.is_some() => self.put(&key, chosen.unwrap_or_default().text()),
            Front::Cols { ref title, .. } if done && title.trim().is_empty() => {
                self.note = tr(de, "Die Spalten brauchen einen Namen.", "The columns need a name.").into();
                self.front = Some(f);
            }
            Front::Cols { at, title, cols } if done => self.store_cols(at, &title, &cols),
            Front::Font { n, ref files, pick, ref pt }
                if (done || reset) && !self.font_close(n, files, pick, pt, reset, de) =>
            {
                self.front = Some(f)
            }
            Front::Font { .. } if done || reset => {}
            Front::Table { name, rows, .. } if done => {
                let rows: Vec<_> =
                    rows.into_iter().filter(|r| r.first().is_some_and(|c| !c.trim().is_empty())).collect();
                self.set.set_recs(&name, &rows);
            }
            Front::View(d) if done => d.store(&mut self.set),
            f => self.front = Some(f),
        }
    }

    /// Writes the set of columns the window built: as the entry `at`, or as a new one at the end.
    fn store_cols(&mut self, at: Option<usize>, title: &str, cols: &[ColRow]) {
        let mut rec = vec![title.trim().to_string()];
        for (cap, width, right, field) in cols {
            let w = width.trim().parse::<f32>().unwrap_or(80.0).clamp(10.0, 1000.0);
            rec.extend([cap.clone(), format!("{w:.0}"), (*right as u8).to_string(), field.clone()]);
        }
        let mut sets = self.set.recs("cols");
        match at.filter(|n| *n < sets.len()) {
            Some(n) => sets[n] = rec,
            None => sets.push(rec),
        }
        self.sel[0] = at.unwrap_or(sets.len() - 1);
        self.set.set_recs("cols", &sets);
    }
}

/// Rules for the removed view mode fall back to the default mode; the modes behind it move up.
fn drop_mode_rules(rules: &mut [Vec<String>], s1: usize) {
    for r in rules.iter_mut().filter(|r| r.len() > 1) {
        match r[1].parse::<usize>() {
            Ok(v) if v == s1 => r[1] = "0".into(),
            Ok(v) if v > s1 => r[1] = (v - 1).to_string(),
            _ => {}
        }
    }
}

/// What the small window reported in the frame it was drawn.
#[derive(Default)]
struct Reply {
    done: bool,
    cancel: bool,
    picked: Option<usize>,
    go: Option<PathBuf>,
    chosen: Option<PathBuf>,
    reset: bool,
}

/// A line of text with OK and Cancel.
fn text_ui(ui: &mut egui::Ui, cancel_text: &str, title: &str, text: &mut String, rep: &mut Reply) {
    ui.label(title);
    let field = ui.add(egui::TextEdit::singleline(text).char_limit(200).desired_width(300.0));
    rep.done = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
    if ui.memory(|m| m.focused().is_none()) && !rep.done {
        field.request_focus();
    }
    more::buttons(ui, |ui| {
        rep.done |= more::push(ui, "OK");
        rep.cancel = ui.button(cancel_text).clicked();
    });
}

/// A list to pick one entry from.
fn pick_ui(ui: &mut egui::Ui, cancel_text: &str, title: &str, items: &[String], rep: &mut Reply) {
    ui.strong(title);
    egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
        for (n, it) in items.iter().enumerate() {
            if ui.selectable_label(false, it).clicked() {
                rep.picked = Some(n);
            }
        }
    });
    rep.cancel = ui.button(cancel_text).clicked();
}

/// A file or folder to pick: the typed path, the folder's rows and the drives.
fn file_ui(
    ui: &mut egui::Ui,
    de: bool,
    cancel_text: &str,
    dir: &Path,
    typed: &mut String,
    rows: &[(String, bool)],
    rep: &mut Reply,
) {
    ui.strong(tr(de, "Datei oder Ordner wählen", "Pick a file or folder"));
    file_typed(ui, de, typed, rep);
    ui.horizontal_wrapped(|ui| {
        for d in fsops::drives() {
            if ui.button(d.text()).clicked() {
                rep.go = Some(d);
            }
        }
    });
    file_rows(ui, dir, rows, rep);
    more::buttons(ui, |ui| {
        if ui.button(tr(de, "Diesen Ordner nehmen", "Take this folder")).clicked() {
            rep.chosen = Some(dir.to_path_buf());
        }
        rep.cancel = ui.button(cancel_text).clicked();
    });
}

/// The typed path: a folder is entered, a file is taken; Enter does the same as the Open button.
fn file_typed(ui: &mut egui::Ui, de: bool, typed: &mut String, rep: &mut Reply) {
    ui.horizontal(|ui| {
        let field = ui.add(egui::TextEdit::singleline(typed).char_limit(2000).desired_width(380.0));
        let enter = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        if ui.button(tr(de, "Öffnen", "Open")).clicked() || enter {
            let p = PathBuf::from(typed.trim());
            if p.is_dir() {
                rep.go = Some(p);
            } else if p.is_file() {
                rep.chosen = Some(p);
            }
        }
    });
}

/// The rows of the folder: the parent folder, then the folders (entered) and the files (taken).
fn file_rows(ui: &mut egui::Ui, dir: &Path, rows: &[(String, bool)], rep: &mut Reply) {
    egui::ScrollArea::vertical().max_height(280.0).auto_shrink([false, false]).show(ui, |ui| {
        if let Some(up) = dir.parent() {
            if ui.selectable_label(false, "[..]").clicked() {
                rep.go = Some(up.to_path_buf());
            }
        }
        for (name, is_dir) in rows.iter() {
            file_row(ui, dir, name, *is_dir, rep);
        }
    });
}

/// One row of the folder: a folder is entered when clicked, a file is taken.
fn file_row(ui: &mut egui::Ui, dir: &Path, name: &str, is_dir: bool, rep: &mut Reply) {
    let label = if is_dir { format!("[{name}]") } else { name.to_string() };
    if ui.selectable_label(false, label).clicked() {
        *(if is_dir { &mut rep.go } else { &mut rep.chosen }) = Some(dir.at(name));
    }
}

/// A column as it is changed: caption, width, right-aligned, and the number of its field or a text with fields in it.
type ColRow = (String, String, bool, String);

/// The columns of a set: name, then per column its caption, width, alignment and field.
fn cols_ui(
    ui: &mut egui::Ui,
    de: bool,
    cancel_text: &str,
    title: &mut String,
    cols: &mut Vec<ColRow>,
    rep: &mut Reply,
) {
    ui.strong(tr(de, "Benutzerdefinierte Spalten", "Custom columns"));
    ui.horizontal(|ui| {
        ui.label(tr(de, "Name:", "Name:"));
        ui.add(egui::TextEdit::singleline(title).char_limit(60).desired_width(240.0));
    });
    let mut gone = None;
    egui::Grid::new("cols").num_columns(5).show(ui, |ui| {
        for h in [("Titel", "Caption"), ("Breite", "Width"), ("Rechts", "Right"), ("Inhalt", "Content"), ("", "")] {
            ui.label(tr(de, h.0, h.1));
        }
        ui.end_row();
        for (n, c) in cols.iter_mut().enumerate() {
            column_row(ui, de, n, c, &mut gone);
            ui.end_row();
        }
    });
    if let Some(n) = gone {
        cols.remove(n);
    }
    ui.horizontal(|ui| {
        if ui.add_enabled(cols.len() < 20, egui::Button::new(tr(de, "Spalte hinzufügen", "Add column"))).clicked() {
            cols.push((tr(de, "Datum und Zeit", "Date and time").into(), "110".into(), false, "1".into()));
        }
        more::at_end(ui, |ui| {
            rep.done = more::push(ui, "OK");
            rep.cancel = more::push(ui, cancel_text);
        });
    });
}

/// One row of the columns window; `gone` takes the row's number when its Remove button is pressed.
fn column_row(ui: &mut egui::Ui, de: bool, n: usize, c: &mut ColRow, gone: &mut Option<usize>) {
    ui.add(egui::TextEdit::singleline(&mut c.0).char_limit(40).desired_width(130.0));
    ui.add(egui::TextEdit::singleline(&mut c.1).char_limit(4).desired_width(40.0));
    ui.checkbox(&mut c.2, "");
    ui.horizontal(|ui| column_content(ui, de, n, c));
    if ui.button(tr(de, "Entfernen", "Remove")).clicked() {
        *gone = Some(n);
    }
}

/// The name of the field with number `f`.
fn field_name(de: bool, f: usize) -> &'static str {
    tr(de, modes::FIELDS[f].0, modes::FIELDS[f].1)
}

/// What column `n` shows: a field chosen from the list, or a text of one's own.
fn column_content(ui: &mut egui::Ui, de: bool, n: usize, c: &mut ColRow) {
    let field = c.3.parse::<usize>().ok().map(|f| f.min(modes::FIELDS.len() - 1));
    let own = tr(de, "Eigener Text ...", "Text of your own ...");
    let shown = field.map_or(own, |f| field_name(de, f));
    let combo = egui::ComboBox::from_id_salt(("field", n))
        .width(170.0)
        .selected_text(shown)
        .show_ui(ui, |ui| field_choices(ui, de, c, field, own));
    combo.response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::ComboBox, true, shown));
    if field.is_none() {
        let hint = tr(
            de,
            "Angaben in eckigen Klammern, z. B. [Größe] vom [Datum]",
            "Fields in brackets, for example [Size] of [Date]",
        );
        ui.add(egui::TextEdit::singleline(&mut c.3).char_limit(200).desired_width(200.0)).tip(hint);
    }
}

/// The list of the fields that drops down, with the entry for a text of one's own.
fn field_choices(ui: &mut egui::Ui, de: bool, c: &mut ColRow, field: Option<usize>, own: &str) {
    for f in 0..modes::FIELDS.len() {
        if ui.selectable_label(Some(f) == field, field_name(de, f)).clicked() {
            // a caption nobody typed follows the content
            if c.0.is_empty() || modes::FIELDS.iter().any(|x| x.0 == c.0 || x.1 == c.0) {
                c.0 = field_name(de, f).into();
            }
            c.3 = f.to_string();
        }
    }
    if ui.selectable_label(field.is_none(), own).clicked() {
        // begins with the field that was chosen
        c.3 = field.map_or(c.3.clone(), |f| format!("[{}]", field_name(de, f)));
    }
}

/// Why a setting cannot work in this program or on this system; its control is greyed and says so.
pub fn limit(key: &str, de: bool) -> Option<&'static str> {
    match key {
        "kopieren.usb_speichersticks" if cfg!(target_os = "macos") => Some(tr(
            de,
            "Wechsellaufwerke erkennt Twin Panel nur unter Windows und Linux; ein * im Feld gilt für alle Laufwerke.",
            "Twin Panel recognises removable drives on Windows and Linux only; a * in the field stands for all drives.",
        )),
        #[cfg(all(unix, not(target_os = "macos")))]
        "operation.bewege_symbol_in" if std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty()) => Some(tr(
            de,
            "Unter Wayland kann kein Programm sein verkleinertes Fenster zurückholen; es bleibt in der Taskleiste.",
            "On Wayland no program can bring its minimised window back; it stays in the task bar.",
        )),
        _ => None,
    }
}

/// A setting that means something on other systems only; the settings window leaves it out.
pub fn elsewhere(key: &str) -> bool {
    match key {
        "kopieren.benutze_explorer_loeschmetho" => cfg!(not(windows)),
        "operation.bewege_symbol_in" => cfg!(target_os = "macos"),
        "viewer.terminal" => cfg!(any(windows, target_os = "macos")),
        // plocate knows no sizes
        "operation.everything" => cfg!(all(unix, not(target_os = "macos"))),
        _ => false,
    }
}

impl Win {
    /// After a control's value changed.
    pub fn value_changed(&mut self, key: &str, v: &str) {
        match key {
            "diverses.strg" | "diverses.alt" | "diverses.umschalt" | "diverses.win" | "diverses.taste"
            | "diverses.alias" => self.form_load(),
            "verlauf.schrift" if v == "2" => self.font_front(3),
            "verlauf.oft_ort" if v.starts_with("Benutzerdefiniert") => {
                let here = history::own_folder().unwrap_or_default();
                self.front = Some(Front::file("verlauf.oft_ort", "", &here));
            }
            // the list on the page is the content of this file
            "ignorier.datei" => {
                if let Some(t) = fsops::read_small(&address::expand(v.trim())) {
                    self.set.set("ignorier.liste", t);
                }
            }
            _ => {}
        }
    }

    /// The buttons of this file that need nothing but the window. False = not one of them.
    pub fn push_in_window(&mut self, key: &str, de: bool) -> bool {
        let pick = |title: &str, items: Vec<String>, then: fn(&mut Win, usize)| {
            Some(Front::Pick { title: title.into(), items, then })
        };
        match key {
            "diverses.tasten_liste" => {
                let items: Vec<String> = keys::lines_of(&self.set, self.form_id().0)
                    .into_iter()
                    .map(|l| format!("{}  →  {}", l.0, l.1))
                    .collect();
                if items.is_empty() {
                    self.note = tr(de, "Noch ist nichts umdefiniert.", "Nothing is redefined yet.").into();
                } else {
                    self.front = pick(tr(de, "Eigene Definitionen", "Definitions of your own"), items, Win::form_pick);
                }
            }
            // the command chooser opens from the settings window itself (push_in_program)
            "diverses.befehl_suchen" => return false,
            "diverses.befehl_setzen" => self.form_store(de),
            "diverses.klang" => {
                let name = |(n, k): (usize, &&str)| {
                    let f = self.set.free(k);
                    let what = tr(de, jobsound::SOUND_NAMES[n].0, jobsound::SOUND_NAMES[n].1);
                    if f.is_empty() {
                        format!("{what}: –")
                    } else {
                        format!("{what}: {f}  ({})", tr(de, "wählen entfernt", "pick to remove"))
                    }
                };
                let items = jobsound::SOUNDS.iter().enumerate().map(name).collect();
                self.front =
                    pick(tr(de, "Klang (Klangdatei) nach …", "Sound (sound file) after …"), items, Win::sound_pick);
            }
            "sprache.herunterladen" => {
                self.note = tr(
                    de,
                    "Deutsch und Englisch sind eingebaut; weitere Sprachen gibt es nicht.",
                    "German and English are built in; there are no other languages.",
                )
                .into();
            }
            _ => return false,
        }
        true
    }
}

impl App {
    /// The settings changed: the menu file, the key table and the aliases are read anew.
    pub fn settings_changed(&mut self) {
        self.x.own_menu = usermenu::load_menu(self.set.get("sprache.menuedatei"));
        self.x.keys = keys::lines_of(&self.set, "keys");
        self.x.alias = keys::lines_of(&self.set, "alias");
        let s = &self.set;
        tools::note_conf_set(tools::NoteConf {
            kind: s.num("operation.kommentar_typ", 0, 8) as u8,
            dos: s.on("operation.dos_zeichensatz"),
            both: s.on("operation.lese_aus_beiden"),
            carry: s.on("operation.kopiere_kommentare_mit"),
        });
        if self.shot.is_none() {
            super::tray::set(s.on("operation.bewege_symbol_in"), self.de);
        }
        // the page "FTP" counts for the connection that is open, too
        self.each_conf(|c| *c = self.ftp_conf(c.clone()));
        let max = self.set.num("verlauf.oft_max", 1, 10000);
        if self.x.often.len() > max {
            self.x.often.sort_by_key(|o| std::cmp::Reverse(o.1));
            self.x.often.truncate(max);
        }
    }

    /// OK or Apply: what the window holds besides settings goes where it belongs.
    pub fn settings_apply(&mut self, s: &mut conf::Settings) {
        keys::form_clear(s);
        // the ignore list lives in its file when one is named
        let file = address::expand(s.get("ignorier.datei").trim());
        if !file.is_empty() && fsops::read_small(&file).as_deref() != Some(s.get("ignorier.liste")) {
            if let Err(e) = std::fs::write(&file, s.get("ignorier.liste")) {
                self.error(format!("{file}: {e}"));
            }
        }
    }

    /// The buttons of this file that reach into the program. None = not one of them.
    pub fn push_in_program(&mut self, win: &mut Win, key: &str) -> Option<bool> {
        let de = self.de;
        let here = self.panels[self.active].dir.clone();
        match key {
            "viewer.internen_viewer_konfiguriere" => win.front = Some(Front::View(viewer::Draft::of(&win.set))),
            "sprache.menue_waehlen" => {
                win.front = Some(Front::file("sprache.menuedatei", win.set.get("sprache.menuedatei"), &here))
            }
            "sprache.menue_bearbeiten" => self.edit_menu_file(win, de),
            "verlauf.oft_speichern" => self.save_often(win, de),
            "verlauf.oft_loeschen" => self.clear_often(win, de),
            // the chooser writes into the settings window, which waits behind it
            "diverses.befehl_suchen" => {
                picks::pick_command(self, |app, name| {
                    if let Some(Dlg::Options(w)) = app.x.back.last_mut() {
                        w.form_cmd(name);
                    }
                });
            }
            "modus.befehle_plus" => {
                picks::pick_command(self, |app, name| {
                    if let Some(Dlg::Options(w)) = app.x.back.last_mut() {
                        w.cmd_add(name);
                    }
                });
            }
            _ if arch::conf_push(win, key, de) => {}
            _ if thumbs::conf_push(win, key, de, self.shot.is_some()) => {}
            _ => return None,
        }
        Some(false)
    }
}
