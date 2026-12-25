//! The menu of the user's own: a file in the format of Total Commander's menus, or one started from the built-in menu.
use super::{address, cmds, conf_path, egui, fsops, tr, App, Arc, Cmd, Path, PathBuf, MENUS};
use crate::conf::Win;
use crate::raw::Raw;
use rust_bausteine::look;

#[derive(Debug, PartialEq, Clone)]
pub enum MenuItem {
    Sep,
    /// title, key text, command line
    Cmd(String, String, String),
    Sub(String, Vec<MenuItem>),
    /// the start menu (0) or the folder favourites (1) as a submenu; without a title their entries stand here
    List(String, usize),
}

/// The start menu and the folder favourites as menu entries.
pub type Lists = [Vec<MenuItem>; 2];

/// What the menu files call them.
const LISTS: [&str; 3] = ["STARTMENU", "FAVOURITES", "FAVORITES"];

/// Takes a MENUITEM line (`l`, and its upper case form `up`) into `top`: a separator or a command.
fn push_menu_item(top: &mut Vec<MenuItem>, l: &str, up: &str) {
    if up[8..].trim().starts_with("SEPARATOR") {
        top.push(MenuItem::Sep);
    } else if let Some((t, after)) = quoted(&l[8..]) {
        let (title, key) = parse_menu_title(t);
        let cmd = after.trim().trim_start_matches(',').trim();
        if !title.is_empty() && !cmd.is_empty() {
            top.push(MenuItem::Cmd(title, key, cmd.to_string()));
        }
    }
}

/// The title and the key of a menu entry: `&` marks the key, a tab after the title introduces it.
fn parse_menu_title(t: &str) -> (String, String) {
    let t = t.replace("\\t", "\t").replace('&', "");
    let (title, key) = t.split_once('\t').unwrap_or((&t, ""));
    (title.trim().to_string(), key.trim().to_string())
}

/// The text between the first pair of quotes, and what follows the closing quote.
fn quoted(s: &str) -> Option<(&str, &str)> {
    let s = s.trim().strip_prefix('"')?;
    s.split_once('"')
}

/// Reads a menu file: `POPUP "title"` … `END_POPUP` around `MENUITEM "title", command` and `MENUITEM SEPARATOR`.
/// `STARTMENU "title"` and `FAVOURITES "title"` stand for the user's own lists.
/// A title can carry "\t" and the text of a key; "&" marks are dropped, lines of other kinds are skipped.
pub fn parse_menu(text: &str) -> Vec<MenuItem> {
    fn fold(stack: &mut Vec<(String, Vec<MenuItem>)>) {
        if stack.len() > 1 {
            let (t, items) = stack.pop().unwrap();
            stack.last_mut().unwrap().1.push(MenuItem::Sub(t, items));
        }
    }
    let mut stack: Vec<(String, Vec<MenuItem>)> = vec![(String::new(), vec![])];
    // the file is the user's own: its first 2000 lines count
    for l in text.lines().take(2000).map(str::trim) {
        let up = l.to_ascii_uppercase();
        if up.starts_with("END_POPUP") || up == "END" {
            fold(&mut stack);
        } else if up.starts_with("POPUP") {
            if let Some((t, _)) = quoted(&l[5..]) {
                stack.push((parse_menu_title(t).0, vec![]));
            }
        } else if up.starts_with("MENUITEM") {
            push_menu_item(&mut stack.last_mut().unwrap().1, l, &up);
        } else if let Some(k) = LISTS.iter().position(|n| up.starts_with(n)) {
            let title = quoted(&l[LISTS[k].len()..]).map_or(String::new(), |q| parse_menu_title(q.0).0);
            stack.last_mut().unwrap().1.push(MenuItem::List(title, k.min(1)));
        }
    }
    while stack.len() > 1 {
        fold(&mut stack);
    }
    stack.pop().unwrap().1
}

/// The menu file of the settings; none, or one without entries, leaves the built-in menu.
pub fn load_menu(path: &str) -> Option<Arc<Vec<MenuItem>>> {
    let p = address::expand(path.trim());
    if p.is_empty() {
        return None;
    }
    let m = parse_menu(&fsops::read_small(&p)?);
    (!m.is_empty()).then(|| Arc::new(m))
}

/// The built-in menu as a menu file, to start one's own from.
pub fn menu_text(de: bool) -> String {
    let mut out = String::new();
    for (d, e, items) in MENUS {
        out += &format!("POPUP \"{}\"\n", tr(de, d, e));
        if items.iter().any(|i| i.3 == Some(Cmd::EditStart)) {
            out += "  STARTMENU\n  MENUITEM SEPARATOR\n";
        }
        for (d, e, key, cmd) in items.iter() {
            if *d == "-" {
                out += "  MENUITEM SEPARATOR\n";
            } else if let Some(name) = cmd.and_then(cmds::name_of) {
                let key = if key.is_empty() { String::new() } else { format!("\\t{key}") };
                out += &format!("  MENUITEM \"{}{key}\", {name}\n", tr(de, d, e).replace('"', "'"));
            }
        }
        out += "END_POPUP\n";
    }
    out
}

pub fn menu_rows(ui: &mut egui::Ui, items: &[MenuItem], lists: &Lists, run: &mut Option<String>) {
    for it in items {
        match it {
            MenuItem::Sep => drop(ui.separator()),
            MenuItem::Cmd(t, key, line) => {
                if ui.add(egui::Button::new(t.as_str()).shortcut_text(key.as_str())).clicked() {
                    *run = Some(line.clone());
                    ui.close();
                }
            }
            MenuItem::Sub(t, sub) => drop(look::menu_button(ui, t.as_str(), |ui| menu_rows(ui, sub, lists, run))),
            MenuItem::List(t, k) if t.is_empty() => list_rows(ui, lists, *k, run),
            MenuItem::List(t, k) => drop(look::menu_button(ui, t.as_str(), |ui| list_rows(ui, lists, *k, run))),
        }
    }
}

/// The entries of a list of the user's own; what was picked is told as NUL, the list and the place in it.
fn list_rows(ui: &mut egui::Ui, lists: &Lists, k: usize, run: &mut Option<String>) {
    let mut place = None;
    menu_rows(ui, &lists[k], &Default::default(), &mut place);
    if let Some(n) = place {
        *run = Some(format!("\0{k}{n}"));
    }
}

/// The menu bar from a menu file. Returns its first button; `run` gets the command line of a picked entry.
pub fn menu_bar(
    ui: &mut egui::Ui,
    items: &[MenuItem],
    lists: &Lists,
    de: bool,
    run: &mut Option<String>,
) -> Option<egui::Id> {
    let mut first = None;
    for it in items {
        let resp = match it {
            MenuItem::Sep => continue,
            MenuItem::Cmd(t, _, line) => {
                let resp = ui.button(t.as_str());
                if resp.clicked() {
                    *run = Some(line.clone());
                }
                resp
            }
            MenuItem::Sub(t, sub) => look::menu_button(ui, t.as_str(), |ui| menu_rows(ui, sub, lists, run)).response,
            MenuItem::List(t, k) => {
                let own = [tr(de, "Starter", "Start"), tr(de, "Favoriten", "Favourites")][*k];
                let title = if t.is_empty() { own } else { t };
                look::menu_button(ui, title, |ui| list_rows(ui, lists, *k, run)).response
            }
        };
        first = first.or(Some(resp.id));
        ui.ctx().accesskit_node_builder(resp.id, |n| n.set_role(egui::Role::MenuItem));
    }
    first
}

impl App {
    /// A picked entry of the user's own menu: a line, or an entry of the start menu or the favourites.
    pub fn menu_run(&mut self, line: &str) {
        let Some(place) = line.strip_prefix('\0') else { return self.run_typed(line) };
        let hot = place.starts_with('1');
        let list = if hot { &self.hot } else { &self.starts };
        if let Some(f) = place.get(1..).and_then(|n| list.get(n.parse::<usize>().ok()?)).cloned() {
            self.fav_run(&f, hot);
        }
    }

    /// Opens the menu file of the settings; without one, a file with the built-in menu is started.
    pub fn edit_menu_file(&mut self, win: &mut Win, de: bool) {
        let mut file = address::expand(win.set.get("sprache.menuedatei").trim());
        if file.is_empty() {
            // a start: the built-in menu as a file next to the settings
            match self.menu_start_file(de) {
                Ok(p) => {
                    file = p.text();
                    win.set.set("sprache.menuedatei", file.clone());
                }
                Err(e) => {
                    win.note = e;
                    return;
                }
            }
        }
        win.note =
            tr(de, "Die Menüdatei gilt nach Anwenden oder OK.", "The menu file is used after Apply or OK.").into();
        if self.shot.is_none() {
            if let Err(e) = fsops::edit(Path::new(&file), &self.opts.editor) {
                win.note = e.to_string();
            }
        }
    }

    /// The file with the built-in menu next to the settings, written when it does not exist yet. Without settings, as in
    /// the tests, it is a file of this run alone.
    fn menu_start_file(&self, de: bool) -> Result<PathBuf, String> {
        let p = match conf_path().filter(|_| self.shot.is_none()) {
            Some(conf) => conf.with_file_name("twin-panel.mnu"),
            None => std::env::temp_dir().join(format!("twin-panel-{}.mnu", std::process::id())),
        };
        if !p.exists() {
            std::fs::create_dir_all(p.parent().unwrap_or(Path::new(".")))
                .and_then(|_| std::fs::write(&p, menu_text(de)))
                .map_err(|e| e.to_string())?;
        }
        Ok(p)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_files_are_read() {
        let m = parse_menu("POPUP \"&Datei\"\n  MENUITEM \"&Packen...\\tAlt+F5\", cm_PackFiles\n  MENUITEM SEPARATOR\n  POPUP \"Mehr\"\n    MENUITEM \"Notiz\", notepad.exe x.txt\n  END_POPUP\nSTARTMENU\nMENUITEM \"oben\", cd ..\n");
        let sub = MenuItem::Sub(
            "Mehr".into(),
            vec![MenuItem::Cmd("Notiz".into(), String::new(), "notepad.exe x.txt".into())],
        );
        let file = vec![
            MenuItem::Cmd("Packen...".into(), "Alt+F5".into(), "cm_PackFiles".into()),
            MenuItem::Sep,
            sub,
            MenuItem::List(String::new(), 0),
            MenuItem::Cmd("oben".into(), String::new(), "cd ..".into()),
        ];
        // the popup left open is closed at the end of the file
        assert_eq!(m, [MenuItem::Sub("Datei".into(), file)]);
        let own = parse_menu("STARTMENU \"&Start\"\nPOPUP \"x\"\nfavorites\n");
        assert_eq!(
            own,
            [MenuItem::List("Start".into(), 0), MenuItem::Sub("x".into(), vec![MenuItem::List("".into(), 1)])]
        );
        assert!(parse_menu("END_POPUP\nMENUITEM \"x\"\nPOPUP ohne\n").is_empty());
        // the built-in menu survives the way through a file
        let own = parse_menu(&menu_text(true));
        assert_eq!(own.len(), MENUS.len());
        let count = |m: &MenuItem| {
            if let MenuItem::Sub(_, v) = m {
                v.iter().filter(|i| matches!(i, MenuItem::Cmd(..))).count()
            } else {
                0
            }
        };
        let named: usize = own.iter().map(count).sum();
        let all: usize = MENUS.iter().map(|m| m.2.iter().filter(|i| i.3.is_some()).count()).sum();
        assert!(named * 10 >= all * 9, "{named} of {all} menu entries have a command name");
    }
}
