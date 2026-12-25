//! Lists of the user's own entries: the folder favourites and the start menu, both with submenus.
//!
//! An entry is `[title, command, folder]`. The title alone says what it is: `-` a line, `-Name` opens a
//! submenu, `--` closes it. A `&` marks the letter that picks the entry.
use super::{address, egui, marks, more, runas, tr, usermenu, App, Dlg, Path};
use crate::more::Tip as _;
use crate::raw::{self, Raw};
use rust_bausteine::look::step;
use usermenu::MenuItem;

pub type Fav = [String; 3];

/// how many entries a list takes, lines and submenus included
pub const MAX: usize = 1000;

pub fn fav(title: &str, cmd: &str, dir: &str) -> Fav {
    [title, cmd, dir].map(|s| s.replace(['\t', '\r', '\n'], " ").trim().to_string())
}

pub fn opens(f: &Fav) -> bool {
    f[0].len() > 1 && f[0].starts_with('-') && !closes(f)
}

pub fn closes(f: &Fav) -> bool {
    f[0] == "--"
}

/// The entry that closes the submenu opened at `n`; a list cut short closes it at its end.
fn end_of(list: &[Fav], n: usize) -> usize {
    let mut deep = 0;
    for (k, f) in list.iter().enumerate().skip(n) {
        if opens(f) {
            deep += 1;
        } else if closes(f) {
            deep -= 1;
            if deep == 0 {
                return k;
            }
        }
    }
    list.len()
}

/// The entries of the submenu opened at `at` (None = the top), without those of deeper ones.
fn level(list: &[Fav], at: Option<usize>) -> Vec<usize> {
    let (mut n, end) = at.map_or((0, list.len()), |a| (a + 1, end_of(list, a)));
    let mut out = vec![];
    while n < end {
        if !closes(&list[n]) {
            out.push(n);
        }
        n = if opens(&list[n]) { end_of(list, n) + 1 } else { n + 1 };
    }
    out
}

/// The submenu that `n` lies in.
fn parent(list: &[Fav], n: usize) -> Option<usize> {
    (0..n).rev().find(|k| opens(&list[*k]) && end_of(list, *k) > n)
}

/// The list as menu entries; the command of each is its place in the list.
pub fn menu(list: &[Fav], at: Option<usize>) -> Vec<MenuItem> {
    let item = |n: usize| match &list[n] {
        f if opens(f) => MenuItem::Sub(plain(&f[0][1..]), menu(list, Some(n))),
        f if f[0] == "-" => MenuItem::Sep,
        f => MenuItem::Cmd(plain(&f[0]), String::new(), n.to_string()),
    };
    level(list, at).into_iter().map(item).collect()
}

/// A title as it is shown: without the mark of its letter.
fn plain(title: &str) -> String {
    title.replace("&&", "\u{1}").replace('&', "").replace('\u{1}', "&")
}

/// The letter that picks an entry: the marked one, else the first.
fn letter(title: &str) -> Option<char> {
    let t = title.trim_start_matches('-').replace("&&", "");
    let c = t.split_once('&').map_or(t.as_str(), |x| x.1).chars().next()?;
    c.to_lowercase().next()
}

/// The entry of a level a typed letter picks: a marked letter goes before a first one.
fn hit(list: &[Fav], rows: &[usize], typed: &str) -> Option<usize> {
    let c = typed.chars().next()?.to_lowercase().next();
    let fits = |n: &&usize| list[**n][0] != "-" && letter(&list[**n][0]) == c;
    let marked = rows.iter().filter(|n| list[**n][0].replace("&&", "").contains('&')).find(fits);
    marked.or_else(|| rows.iter().find(fits)).copied()
}

fn is_cd(cmd: &str) -> bool {
    cmd.get(..3).is_some_and(|c| c.eq_ignore_ascii_case("cd "))
}

/// The folder a command goes to: a plain path, or what follows `cd`.
pub fn folder(cmd: &str) -> Option<&str> {
    let cd = is_cd(cmd);
    let path = if cd { &cmd[3..] } else { cmd }.trim().trim_matches('"');
    (cd || Path::new(path).is_absolute() || address::is_address(path)).then_some(path)
}

/// The window that changes a list.
pub struct Edit {
    /// the folder favourites, not the start menu
    pub hot: bool,
    pub list: Vec<Fav>,
    pub pick: Option<usize>,
    pub f: Fav,
}

impl App {
    pub fn fav_edit(&mut self, hot: bool) {
        let list = if hot { &self.hot } else { &self.starts }.clone();
        self.dlg = Dlg::Favs(Box::new(Edit { hot, list, pick: None, f: Fav::default() }));
    }

    /// Runs an entry: its folder for the other panel first, then its own folder or command.
    pub fn fav_run(&mut self, f: &Fav, hot: bool) {
        let a = self.active;
        let line = match self.fill(&f[1]) {
            Ok(l) => l,
            Err(e) => return self.error(e),
        };
        let dir = address::expand(folder(&f[2]).unwrap_or(&f[2]));
        if hot && !dir.is_empty() {
            self.open_place(1 - a, &dir);
        }
        match folder(&line) {
            Some(to) => self.open_place(a, to),
            _ if line.is_empty() || self.command(&line) => {}
            _ => {
                let at = if hot || dir.is_empty() { self.panels[a].dir.clone() } else { raw::path(&dir) };
                if let Err(e) = runas::start(&at, &line, self.de) {
                    self.error(e);
                }
            }
        }
    }

    /// The favourites as a list to pick from. `at` is the submenu shown.
    pub fn hot_dlg(&mut self, ctx: &egui::Context, at: &mut Option<usize>, keep: &mut bool) {
        let de = self.de;
        let a = self.active;
        *at = at.filter(|n| self.hot.get(*n).is_some_and(opens));
        let here = self.fav_here(a);
        let known = self.hot.iter().any(|f| folder(&f[1]) == Some(here.as_str()));
        let rows = level(&self.hot, *at);
        let mut go = typed_text(ctx).and_then(|t| hit(&self.hot, &rows, &t));
        let (mut back, mut add, mut edit) = (false, false, false);
        let r = more::modal(ctx, "hot").show(ctx, |ui| {
            ui.set_width(540.0);
            more::title(ui, tr(de, "Ordnerfavoriten", "Folder favourites"));
            if let Some(n) = *at {
                back = ui.button(format!("‹  {}", plain(&self.hot[n][0][1..]))).clicked();
            }
            if self.hot.is_empty() {
                ui.label(tr(de, "Noch keine Favoriten.", "No favourites yet."));
            }
            egui::ScrollArea::vertical().max_height(420.0).show(ui, |ui| hot_rows(ui, &self.hot, &rows, &mut go));
            ui.separator();
            ui.horizontal(|ui| {
                let b = egui::Button::new(tr(de, "Aktuelles Verzeichnis hinzufügen", "Add current directory"));
                add = ui.add_enabled(!known && self.hot.len() < MAX, b).clicked();
                edit = ui.button(tr(de, "Bearbeiten...", "Edit...")).clicked();
                *keep &= !more::at_end(ui, |ui| more::push(ui, tr(de, "Schließen", "Close")));
            });
        });
        *keep &= !r.should_close();
        if back {
            *at = at.and_then(|n| parent(&self.hot, n));
        }
        if add {
            // into the submenu that is open
            let end = at.map_or(self.hot.len(), |n| end_of(&self.hot, n));
            self.hot.insert(end, fav(&here.replace('&', "&&"), &here, ""));
            self.save_conf();
        }
        if edit {
            *keep = false;
            self.fav_edit(true);
        }
        if let Some(n) = go {
            self.fav_take(n, at, keep);
        }
    }

    /// Where panel `a` is, as a favourite keeps it: an archive or a server by its whole path or address.
    fn fav_here(&self, a: usize) -> String {
        let p = &self.panels[a];
        let inside = p.zip.is_some() || p.remote.is_some();
        if inside {
            p.shown()
        } else {
            p.dir.text()
        }
    }

    /// Favourite `n` was picked: a submenu opens, anything else runs.
    fn fav_take(&mut self, n: usize, at: &mut Option<usize>, keep: &mut bool) {
        if opens(&self.hot[n]) {
            *at = Some(n);
        } else {
            *keep = false;
            let f = self.hot[n].clone();
            self.fav_run(&f, true);
        }
    }

    pub fn fav_dlg(&mut self, ctx: &egui::Context, ed: &mut Edit, keep: &mut bool) {
        let de = self.de;
        let mut ok = false;
        let r = more::modal(ctx, "start").show(ctx, |ui| {
            ui.set_width(580.0);
            more::title(
                ui,
                if ed.hot {
                    tr(de, "Ordnerfavoriten ändern", "Change folder favourites")
                } else {
                    tr(de, "Starter-Menü ändern", "Change Start menu")
                },
            );
            if ed.list.is_empty() {
                ui.label(tr(de, "Noch keine Einträge.", "No entries yet."));
            }
            edit_rows(ui, ed);
            ui.separator();
            edit_fields(ui, de, ed);
            ui.label(tr(
                de,
                "Das Zeichen hinter & wählt den Eintrag per Taste. %P = Verzeichnis, %N = Datei unter dem Cursor",
                "The letter after & picks the entry by key. %P = folder, %N = file under the cursor",
            ));
            edit_buttons(ui, de, ed);
            ui.separator();
            more::buttons(ui, |ui| {
                ok = more::push(ui, "OK");
                *keep &= !more::push(ui, tr(de, "Abbrechen", "Cancel"));
            });
        });
        *keep &= !r.should_close();
        if ok {
            *keep = false;
            let list = std::mem::take(&mut ed.list);
            *(if ed.hot { &mut self.hot } else { &mut self.starts }) = list;
            self.save_conf();
        }
    }

    /// An `em_` command of the user's own. False: there is none of this name.
    pub fn own_command(&mut self, word: &str, arg: &str) -> bool {
        let Some(mut b) = self.bars[2].iter().find(|b| b.name.eq_ignore_ascii_case(word)).cloned() else {
            return false;
        };
        // a command that calls itself, directly or over others, would never end
        if self.x.own_deep >= 8 {
            self.error(format!(
                "{word}\n{}",
                tr(self.de, "Der Befehl ruft sich selbst auf.", "The command calls itself.")
            ));
            return true;
        }
        // `%A` marks in the command take the text, else it goes behind the parameters
        b.par = marks::with_args(&b.par, arg).unwrap_or_else(|| format!("{} {arg}", b.par).trim().to_string());
        self.x.own_deep += 1;
        self.bar_run(2, &b);
        self.x.own_deep -= 1;
        true
    }
}

/// The first text typed in this frame.
fn typed_text(ctx: &egui::Context) -> Option<String> {
    ctx.input(|i| i.events.iter().find_map(|e| if let egui::Event::Text(t) = e { Some(t.clone()) } else { None }))
}

/// The favourites of one level; the one picked goes to `go`.
fn hot_rows(ui: &mut egui::Ui, hot: &[Fav], rows: &[usize], go: &mut Option<usize>) {
    ui.set_width(ui.available_width());
    for n in rows {
        if hot_row(ui, &hot[*n]) {
            *go = Some(*n);
        }
    }
}

/// One favourite; true when it was picked.
fn hot_row(ui: &mut egui::Ui, f: &Fav) -> bool {
    if f[0] == "-" {
        ui.separator();
        return false;
    }
    let sub = opens(f);
    let text = if sub { format!("{}  ›", plain(&f[0][1..])) } else { plain(&f[0]) };
    let resp = ui.add_sized([ui.available_width(), 22.0], egui::Button::selectable(false, text).right_text(""));
    let resp = if sub { resp } else { resp.tip(&f[1]) };
    resp.clicked()
}

/// The entries, submenus indented; a click picks one and loads it into the fields.
fn edit_rows(ui: &mut egui::Ui, ed: &mut Edit) {
    more::sheet(ui, |ui| {
        egui::ScrollArea::vertical().max_height(200.0).auto_shrink(false).show(ui, |ui| edit_list(ui, ed))
    });
}

/// The rows of the list to edit.
fn edit_list(ui: &mut egui::Ui, ed: &mut Edit) {
    ui.set_width(ui.available_width());
    let mut deep = 0usize;
    for (n, f) in ed.list.iter().enumerate() {
        if closes(f) {
            deep = deep.saturating_sub(1);
        }
        let text = row_text(f);
        ui.horizontal(|ui| {
            ui.add_space(deep as f32 * step::L);
            if ui.selectable_label(ed.pick == Some(n), text).clicked() {
                ed.pick = Some(n);
                ed.f = f.clone();
            }
        });
        deep += usize::from(opens(f));
    }
}

/// An entry as the list to edit shows it.
fn row_text(f: &Fav) -> String {
    match f {
        f if f[0] == "-" => "────────".to_string(),
        f if closes(f) => "‹".to_string(),
        f if opens(f) => format!("{}  ›", &f[0][1..]),
        f => format!("{}   ({})", f[0], f[1]),
    }
}

fn edit_fields(ui: &mut egui::Ui, de: bool, ed: &mut Edit) {
    let last = if ed.hot {
        tr(de, "Zielverzeichnis:", "Target folder:")
    } else {
        tr(de, "Startverzeichnis:", "Start folder:")
    };
    egui::Grid::new("start_grid").num_columns(2).show(ui, |ui| {
        for (label, text) in [tr(de, "Titel:", "Title:"), tr(de, "Befehl:", "Command:"), last].iter().zip(&mut ed.f) {
            ui.label(*label);
            ui.add(egui::TextEdit::singleline(text).desired_width(440.0));
            ui.end_row();
        }
    });
}

/// Add, change, remove and move; the fields make the entry.
fn edit_buttons(ui: &mut egui::Ui, de: bool, ed: &mut Edit) {
    let entry = fav(&ed.f[0], &ed.f[1], &ed.f[2]);
    let titled = !entry[0].trim_matches('-').is_empty();
    let full = titled && !entry[0].starts_with('-') && !entry[1].is_empty();
    let at = ed.pick.filter(|n| *n < ed.list.len());
    ui.horizontal(|ui| insert_buttons(ui, de, ed, &entry, full, at));
    ui.horizontal(|ui| change_buttons(ui, de, ed, &entry, full, at));
}

/// A button of the editor, greyed while `on` is false; true when pressed.
fn edit_button(ui: &mut egui::Ui, on: bool, de: bool, d: &str, e: &str) -> bool {
    ui.add_enabled(on, egui::Button::new(tr(de, d, e))).clicked()
}

/// The buttons that put something new behind the picked entry `at`, or at the end.
fn insert_buttons(ui: &mut egui::Ui, de: bool, ed: &mut Edit, entry: &Fav, full: bool, at: Option<usize>) {
    let titled = !entry[0].trim_matches('-').is_empty();
    let next = at.map_or(ed.list.len(), |n| n + 1);
    let room = ed.list.len() + 1 < MAX;
    if edit_button(ui, full && room, de, "Hinzufügen", "Add") {
        ed.list.insert(next, entry.clone());
        ed.pick = Some(next);
    }
    if edit_button(ui, titled && room, de, "Untermenü", "Submenu") {
        let name = format!("-{}", entry[0].trim_start_matches('-'));
        ed.list.splice(next..next, [fav(&name, "", ""), fav("--", "", "")]);
        ed.pick = Some(next);
    }
    if edit_button(ui, room, de, "Trennlinie", "Line") {
        ed.list.insert(next, fav("-", "", ""));
        ed.pick = Some(next);
    }
}

/// The buttons that change, remove or move the picked entry `at`.
fn change_buttons(ui: &mut egui::Ui, de: bool, ed: &mut Edit, entry: &Fav, full: bool, at: Option<usize>) {
    let kind = |f: &Fav| (opens(f), closes(f), f[0] == "-");
    let same = at.is_some_and(|n| kind(&ed.list[n]) == kind(entry) && (full || opens(entry)));
    if let (true, Some(n)) = (edit_button(ui, same, de, "Ändern", "Change"), at) {
        ed.list[n] = entry.clone();
    }
    let removable = at.is_some_and(|n| !closes(&ed.list[n]));
    if let (true, Some(n)) = (edit_button(ui, removable, de, "Entfernen", "Remove"), at) {
        remove_entry(&mut ed.list, n);
        ed.pick = None;
    }
    for (d, e, up) in [("Nach oben", "Up", true), ("Nach unten", "Down", false)] {
        let to = at.and_then(|n| moved(&ed.list, n, up));
        if let (true, Some(n), Some(to)) = (edit_button(ui, to.is_some(), de, d, e), at, to) {
            ed.list.swap(n, to);
            ed.pick = Some(to);
        }
    }
}

/// Takes entry `n` out; a submenu goes, its entries move up.
fn remove_entry(list: &mut Vec<Fav>, n: usize) {
    let end = if opens(&list[n]) { end_of(list, n) } else { list.len() };
    if end < list.len() {
        list.remove(end);
    }
    list.remove(n);
}

/// Where an entry goes one step up or down; a step that would turn a submenu inside out is none.
fn moved(list: &[Fav], n: usize, up: bool) -> Option<usize> {
    let to = if up { n.checked_sub(1)? } else { n + 1 };
    let (a, b) = (list.get(n)?, list.get(to)?);
    let edge = |f: &Fav| opens(f) || closes(f);
    (!(edge(a) && edge(b))).then_some(to)
}

/// The names under which the user's own commands are saved: `em_` and what may follow it.
pub fn own_name(name: &str) -> String {
    let n: String =
        name.trim().chars().map(|c| if c.is_alphanumeric() || "_-".contains(c) { c } else { '_' }).collect();
    let n = n.get(..3).filter(|p| p.eq_ignore_ascii_case("em_")).map_or(n.as_str(), |_| &n[3..]).to_string();
    if n.is_empty() {
        n
    } else {
        format!("em_{n}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list() -> Vec<Fav> {
        ["&Home", "-&Work", "A&&B", "-Deep", "x", "--", "--", "-", "Wide"].map(|t| fav(t, "/x", "")).to_vec()
    }

    #[test]
    fn submenus_letters_and_moves() {
        let l = list();
        assert_eq!(level(&l, None), [0, 1, 7, 8]);
        assert_eq!((level(&l, Some(1)), level(&l, Some(3))), (vec![2, 3], vec![4]));
        assert_eq!((parent(&l, 4), parent(&l, 3), parent(&l, 8)), (Some(3), Some(1), None));
        assert_eq!((hit(&l, &level(&l, None), "W"), hit(&l, &level(&l, None), "q")), (Some(1), None));
        assert_eq!(hit(&l, &level(&l, Some(1)), "a"), Some(2));
        match &menu(&l, None)[..] {
            [MenuItem::Cmd(h, _, n), MenuItem::Sub(w, sub), MenuItem::Sep, _] => {
                assert_eq!((h.as_str(), n.as_str(), w.as_str(), sub.len()), ("Home", "0", "Work", 2));
                assert!(matches!(&sub[0], MenuItem::Cmd(t, ..) if t == "A&B"));
            }
            other => panic!("{other:?}"),
        }
        // a list cut short, or with one end too many, still makes a menu
        assert_eq!((menu(&l[..4], None).len(), level(&[fav("--", "", ""), fav("a", "b", "")], None)), (2, vec![1]));
        assert_eq!((moved(&l, 0, true), moved(&l, 0, false), moved(&l, 5, false)), (None, Some(1), None));
        assert_eq!((folder("cd  \"/a b\""), folder("cm_List"), folder("notepad")), (Some("/a b"), None, None));
        assert_eq!((own_name("em_a b"), own_name("x"), own_name(" ")), ("em_a_b".into(), "em_x".into(), String::new()));
    }
}
