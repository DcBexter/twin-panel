//! Settings wired last: the user's own menu, redefined keys and aliases, sounds after file operations,
//! the history list with the often used folders, and dragging files with the mouse.
use super::{
    arch, cmds, conf, conf_data, conf_path, confx, copydlg, egui, fsops, icon_at, mech, more, picks, runas, text,
    thumbs, tr, vec2, viewer, views, wire, Align2, App, Arc, Ask, Cmd, Dlg, Key, Path, PathBuf, Rect, Stroke,
    StrokeKind, MENUS,
};
use conf::Win;
use conf_data::Ctl;

/// Why a setting cannot work in this program or on this system; its control is greyed and says so.
pub fn limit(key: &str, val: &str, de: bool) -> Option<&'static str> {
    let explorer = tr(de, "Den Explorer gibt es nur unter Windows.", "Explorer exists on Windows only.");
    match key {
        "kopieren.kopiermethode_nur_fuer" if val == "2" && cfg!(not(windows)) => Some(explorer),
        "kopieren.benutze_explorer_loeschmetho" if cfg!(not(windows)) => Some(explorer),
        "kopieren.usb_speichersticks" if cfg!(not(windows)) => Some(tr(
            de,
            "Wechsellaufwerke erkennt Twin Panel nur unter Windows; ein * im Feld gilt für alle Laufwerke.",
            "Twin Panel recognises removable drives on Windows only; a * in the field stands for all drives.",
        )),
        "operation.nach_updates_suchen" => {
            Some(tr(de, "Twin Panel hat keinen Update-Dienst im Netz.", "Twin Panel has no update service on the net."))
        }
        "operation.bewege_symbol_in" if cfg!(not(windows)) => Some(tr(
            de,
            "Ein Symbol neben der Uhr gibt es bei Twin Panel nur unter Windows.",
            "Twin Panel has an icon beside the clock on Windows only.",
        )),
        "diverses.win" if cfg!(all(unix, not(target_os = "macos"))) => Some(tr(
            de,
            "Die Super-Taste meldet dieses System dem Programm nicht.",
            "This system does not report the Super key to the program.",
        )),
        _ => None,
    }
}

pub fn read_small(path: &str) -> Option<String> {
    // a file the settings name: read whole, so never a big one
    std::fs::metadata(path).ok().filter(|m| m.is_file() && m.len() < 1 << 20)?;
    Some(String::from_utf8_lossy(&std::fs::read(path).ok()?).into_owned())
}

// ---- the menu of the user's own ----

#[derive(Debug, PartialEq, Clone)]
pub enum MenuItem {
    Sep,
    /// title, key text, command line
    Cmd(String, String, String),
    Sub(String, Vec<MenuItem>),
}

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
        }
    }
    while stack.len() > 1 {
        fold(&mut stack);
    }
    stack.pop().unwrap().1
}

/// The menu file of the settings; none, or one without entries, leaves the built-in menu.
pub fn load_menu(path: &str) -> Option<Arc<Vec<MenuItem>>> {
    let p = wire::expand(path.trim());
    if p.is_empty() {
        return None;
    }
    let m = parse_menu(&read_small(&p)?);
    (!m.is_empty()).then(|| Arc::new(m))
}

/// The built-in menu as a menu file, to start one's own from.
pub fn menu_text(de: bool) -> String {
    let mut out = String::new();
    for (d, e, items) in MENUS {
        out += &format!("POPUP \"{}\"\n", tr(de, d, e));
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

pub fn menu_rows(ui: &mut egui::Ui, items: &[MenuItem], run: &mut Option<String>) {
    for it in items {
        match it {
            MenuItem::Sep => drop(ui.separator()),
            MenuItem::Cmd(t, key, line) => {
                if ui.add(egui::Button::new(t.as_str()).shortcut_text(key.as_str())).clicked() {
                    *run = Some(line.clone());
                    ui.close();
                }
            }
            MenuItem::Sub(t, sub) => drop(ui.menu_button(t.as_str(), |ui| menu_rows(ui, sub, run))),
        }
    }
}

/// The menu bar from a menu file. Returns its first button; `run` gets the command line of a picked entry.
pub fn menu_bar(ui: &mut egui::Ui, items: &[MenuItem], run: &mut Option<String>) -> Option<egui::Id> {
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
            MenuItem::Sub(t, sub) => ui.menu_button(t.as_str(), |ui| menu_rows(ui, sub, run)).response,
        };
        first = first.or(Some(resp.id));
        ui.ctx().accesskit_node_builder(resp.id, |n| n.set_role(egui::Role::MenuItem));
    }
    first
}

// ---- redefined keys and aliases ----

/// The controls of the little form on the page "Tasten und Rückfragen"; what they hold never reaches the settings file.
const FORM: [&str; 8] = [
    "diverses.strg",
    "diverses.alt",
    "diverses.umschalt",
    "diverses.win",
    "diverses.taste",
    "diverses.alias",
    "diverses.befehl",
    "diverses.parameter",
];
const NO_CMD: (&str, &str) = ("Wie bisher (kein eigener Befehl)", "As before (no command of your own)");

/// The names of the keys that can be redefined, as the settings file and the key table write them.
fn key_names() -> Vec<&'static str> {
    let c = conf_data::PAGES.iter().flat_map(|p| p.ctls).find(|c| c.key == "diverses.taste");
    // "EINF (INS)" is INS
    c.map_or(vec![], |c| c.items_en.split('|').collect())
}

fn combo(ctrl: bool, alt: bool, shift: bool, win: bool, key: &str) -> String {
    let m = [(ctrl, "CTRL+"), (alt, "ALT+"), (shift, "SHIFT+"), (win, "WIN+")];
    m.iter().filter(|m| m.0).map(|m| m.1).collect::<String>() + key
}

fn key_name(k: Key) -> Option<&'static str> {
    let n = match k {
        Key::Insert => "INS",
        Key::Delete => "DEL",
        Key::Home => "HOME",
        Key::End => "END",
        Key::PageUp => "PGUP",
        Key::PageDown => "PGDN",
        Key::Space => "SPACE",
        Key::Backspace => "BACK",
        Key::Tab => "TAB",
        k => k.name(),
    };
    key_names().into_iter().find(|x| *x == n && !matches!(n, "+" | "-" | "*"))
}

/// Is a Windows (macOS: command) key held?
fn win_key(m: egui::Modifiers) -> bool {
    #[cfg(windows)]
    {
        #[link(name = "user32")]
        extern "system" {
            fn GetAsyncKeyState(key: i32) -> i16;
        }
        let _ = m;
        // SAFETY: a plain query of the keyboard state, no pointers
        unsafe { GetAsyncKeyState(0x5B) < 0 || GetAsyncKeyState(0x5C) < 0 }
    }
    #[cfg(not(windows))]
    {
        m.mac_cmd
    }
}

/// "command parameter" of the records `name`, by their first field.
fn lines_of(set: &conf::Settings, name: &str) -> Vec<(String, String)> {
    let line = |r: Vec<String>| {
        let par = r.get(2).map_or("", String::as_str);
        (r[0].clone(), format!("{} {par}", r.get(1).map_or("", String::as_str)).trim().to_string())
    };
    set.recs(name).into_iter().map(line).filter(|l| !l.1.is_empty()).collect()
}

impl Win {
    /// The key or alias the form shows, and the list it is kept in.
    fn form_id(&self) -> (&'static str, String) {
        if self.set.get("diverses.tastenkombinationen_umdefini") == "1" {
            return ("alias", self.set.get("diverses.alias").trim().to_string());
        }
        let on = |k: &str| self.set.on(k);
        let names = key_names();
        let key = self.set.get("diverses.taste").parse::<usize>().ok().and_then(|n| names.get(n).copied());
        (
            "keys",
            key.map_or(String::new(), |k| {
                combo(on("diverses.strg"), on("diverses.alt"), on("diverses.umschalt"), on("diverses.win"), k)
            }),
        )
    }

    /// The command and parameter fields show what is stored for the key or alias picked.
    fn form_load(&mut self) {
        let (list, id) = self.form_id();
        let rec = self.set.recs(list).into_iter().find(|r| r[0].eq_ignore_ascii_case(&id)).unwrap_or_default();
        self.set.set("diverses.befehl", rec.get(1).cloned().unwrap_or_default());
        self.set.set("diverses.parameter", rec.get(2).cloned().unwrap_or_default());
    }

    /// The form shows the stored definition number `n` of the list in use.
    fn form_pick(&mut self, n: usize) {
        let (list, _) = self.form_id();
        let Some(rec) = self.set.recs(list).into_iter().nth(n) else {
            return;
        };
        if list == "alias" {
            self.set.set("diverses.alias", rec[0].clone());
        } else {
            let mut parts: Vec<&str> = rec[0].split('+').collect();
            // "CTRL++" is Ctrl with the plus key
            let key = if rec[0].ends_with('+') { "+" } else { parts.pop().unwrap_or("") };
            let at = key_names().iter().position(|k| *k == key);
            self.set.set("diverses.taste", at.map_or(String::new(), |n| n.to_string()));
            for (k, name) in [
                ("diverses.strg", "CTRL"),
                ("diverses.alt", "ALT"),
                ("diverses.umschalt", "SHIFT"),
                ("diverses.win", "WIN"),
            ] {
                self.set.set(k, if parts.contains(&name) { "1" } else { "0" });
            }
        }
        self.form_load();
    }

    /// The command the key settings take ("diverses.befehl"), picked in the command chooser.
    pub fn form_cmd(&mut self, name: &str) {
        self.set.set("diverses.befehl", name);
    }

    /// The tick button: the command is stored for the key or alias; without a command the definition goes.
    fn form_store(&mut self, de: bool) {
        let (list, id) = self.form_id();
        let cmd = self.wired_val("diverses.befehl").unwrap_or_default().trim().to_string();
        let mut recs = self.set.recs(list);
        recs.retain(|r| !r[0].eq_ignore_ascii_case(&id));
        if id.is_empty() || id.contains(['\t', ' ']) && list == "alias" {
            self.note = tr(
                de,
                "Erst eine Taste oder einen Alias (ohne Leerzeichen) angeben.",
                "Give a key or an alias (without spaces) first.",
            )
            .into();
            return;
        }
        self.note = if cmd.is_empty() {
            tr(de, "Die Definition ist entfernt.", "The definition is removed.").into()
        } else if recs.len() >= 200 {
            tr(de, "Mehr als 200 Definitionen gehen nicht.", "No more than 200 definitions.").into()
        } else {
            recs.push(vec![id.clone(), cmd, self.set.get("diverses.parameter").trim().to_string()]);
            format!("{id}: {}", tr(de, "gespeichert, gilt nach Anwenden oder OK.", "stored, in use after Apply or OK."))
        };
        self.set.set_recs(list, &recs);
    }

    /// What a control shows when it is not simply its setting.
    pub fn wired_val(&self, key: &str) -> Option<String> {
        // the text of "no command" is a hint in the empty field, not a value
        (key == "diverses.befehl").then(|| Some(self.set.get(key)).filter(|v| *v != NO_CMD.0).unwrap_or("").to_string())
    }

    /// After a control's value changed.
    pub fn wired_put(&mut self, key: &str, v: &str) {
        match key {
            "diverses.strg" | "diverses.alt" | "diverses.umschalt" | "diverses.win" | "diverses.taste"
            | "diverses.alias" => self.form_load(),
            "verlauf.schrift" if v == "2" => self.font_front(3),
            "verlauf.oft_ort" if v.starts_with("Benutzerdefiniert") => {
                let here = local_data().unwrap_or_default();
                self.front = Some(confx::Front::file("verlauf.oft_ort", "", &here));
            }
            // the list on the page is the content of this file
            "ignorier.datei" => {
                if let Some(t) = read_small(&wire::expand(v.trim())) {
                    self.set.set("ignorier.liste", t);
                }
            }
            _ => {}
        }
    }

    /// Controls that are greyed by more than one other control.
    pub fn wired_live(&self, c: &Ctl) -> Option<bool> {
        let alias = self.set.get("diverses.tastenkombinationen_umdefini") == "1";
        match c.key {
            "diverses.strg" | "diverses.alt" | "diverses.umschalt" | "diverses.win" | "diverses.taste" => Some(!alias),
            "diverses.befehl" | "diverses.befehl_suchen" | "diverses.befehl_setzen" | "diverses.parameter" => {
                Some(!self.form_id().1.is_empty())
            }
            _ => None,
        }
    }

    /// The grey text in an empty field.
    pub fn wired_hint(key: &str, de: bool) -> &'static str {
        if key == "diverses.befehl" {
            tr(de, NO_CMD.0, NO_CMD.1)
        } else {
            ""
        }
    }

    /// The entries of a field's list when they are the user's own.
    pub fn wired_items(&self, key: &str) -> Option<Vec<String>> {
        (key == "diverses.alias").then(|| self.set.recs("alias").into_iter().map(|mut r| r.swap_remove(0)).collect())
    }

    fn sound_pick(&mut self, n: usize) {
        let Some(key) = SOUNDS.get(n) else { return };
        if self.set.free(key).is_empty() {
            let here = fsops::home().unwrap_or_default();
            self.front = Some(confx::Front::file(key, "", &here));
        } else {
            self.set.set_free(key, "");
        }
    }

    /// The buttons of this file that need nothing but the window. False = not one of them.
    pub fn wired_push(&mut self, key: &str, de: bool) -> bool {
        let pick = |title: &str, items: Vec<String>, then: fn(&mut Win, usize)| {
            Some(confx::Front::Pick { title: title.into(), items, then })
        };
        match key {
            "diverses.tasten_liste" => {
                let items: Vec<String> =
                    lines_of(&self.set, self.form_id().0).into_iter().map(|l| format!("{}  →  {}", l.0, l.1)).collect();
                if items.is_empty() {
                    self.note = tr(de, "Noch ist nichts umdefiniert.", "Nothing is redefined yet.").into();
                } else {
                    self.front = pick(tr(de, "Eigene Definitionen", "Definitions of your own"), items, Win::form_pick);
                }
            }
            // the command chooser opens from the settings window itself (wired_conf_push)
            "diverses.befehl_suchen" => return false,
            "diverses.befehl_setzen" => self.form_store(de),
            "diverses.klang" => {
                let name = |(n, k): (usize, &&str)| {
                    let f = self.set.free(k);
                    let what = tr(de, SOUND_NAMES[n].0, SOUND_NAMES[n].1);
                    if f.is_empty() {
                        format!("{what}: –")
                    } else {
                        format!("{what}: {f}  ({})", tr(de, "wählen entfernt", "pick to remove"))
                    }
                };
                let items = SOUNDS.iter().enumerate().map(name).collect();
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

/// The form's fields are the window's own.
pub fn form_clear(s: &mut conf::Settings) {
    for k in FORM {
        s.set(k, if k == "diverses.befehl" { NO_CMD.0 } else { "" });
    }
    for k in &FORM[..4] {
        s.set(k, "0");
    }
}

// ---- sounds ----

/// Settings (outside the pages) that hold the sound file per kind of operation.
const SOUNDS: [&str; 6] = ["sound.0", "sound.1", "sound.2", "sound.3", "sound.4", "sound.5"];
const SOUND_NAMES: [(&str, &str); 6] = [
    ("Kopieren", "Copying"),
    ("Verschieben", "Moving"),
    ("Löschen", "Deleting"),
    ("Packen", "Packing"),
    ("Entpacken", "Unpacking"),
    ("Fehler", "Errors"),
];

/// The sound for an operation of kind `what` (see `fsops::Job::what`) that took `secs`.
pub fn sound_for(set: &conf::Settings, what: u8, failed: bool, secs: f32) -> Option<PathBuf> {
    if set.on("diverses.nur_bei_langen") && secs < set.num("diverses.klang_sek", 0, 86400) as f32 {
        return None;
    }
    let f = set.free(SOUNDS[if failed { 5 } else { what.min(4) as usize }]);
    (!f.is_empty()).then(|| f.into())
}

/// Plays a sound file without waiting for it.
pub fn play(path: PathBuf) {
    #[cfg(windows)]
    {
        #[link(name = "winmm")]
        extern "system" {
            fn PlaySoundW(name: *const u16, module: *const core::ffi::c_void, flags: u32) -> i32;
        }
        use std::os::windows::ffi::OsStrExt;
        let w: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        // SAFETY: `w` ends with 0 and lives through the call; SND_FILENAME | SND_NODEFAULT | SND_ASYNC copies nothing after it returns
        unsafe { PlaySoundW(w.as_ptr(), std::ptr::null(), 0x20000 | 0x2 | 0x1) };
    }
    #[cfg(not(windows))]
    std::thread::spawn(move || {
        let players: &[&str] = if cfg!(target_os = "macos") { &["afplay"] } else { &["paplay", "aplay"] };
        for p in players {
            if std::process::Command::new(p).arg(&path).status().is_ok_and(|s| s.success()) {
                break;
            }
        }
    });
}

// ---- the history list and the often used folders ----

fn local_data() -> Option<PathBuf> {
    match std::env::var_os("LOCALAPPDATA") {
        Some(a) => Some(PathBuf::from(a).join("TwinPanel")),
        None => fsops::home().map(|h| h.join(".local").join("share").join("twin-panel")),
    }
}

/// Where the often used folders are kept; none when the settings turn that off.
pub fn often_file(set: &conf::Settings) -> Option<PathBuf> {
    let v = set.get("verlauf.oft_ort").trim();
    let dir = if v == "Aus" || v.starts_with("Deaktiviert") {
        return None;
    } else if v.starts_with("Neben ") || v.starts_with("Gleicher Ordner") {
        conf_path()?.parent()?.to_path_buf()
    } else if v.is_empty()
        || v.starts_with("Standard")
        || v.starts_with("Vorgabe")
        || v.starts_with("Benutzerdefiniert")
    {
        local_data()?
    } else {
        PathBuf::from(wire::expand(v))
    };
    Some(dir.join("twin-panel.often"))
}

pub fn often_read(file: &Path) -> Vec<(PathBuf, u32)> {
    let text = read_small(&file.to_string_lossy()).unwrap_or_default();
    let row = |l: &str| l.split_once('\t').and_then(|(n, p)| Some((PathBuf::from(p), n.parse().ok()?)));
    text.lines().filter_map(row).filter(|r: &(PathBuf, u32)| r.0.is_absolute()).take(10000).collect()
}

pub fn often_write(file: &Path, often: &[(PathBuf, u32)]) -> std::io::Result<()> {
    std::fs::create_dir_all(file.parent().unwrap_or(Path::new(".")))?;
    let lines: Vec<String> = often.iter().map(|o| format!("{}\t{}", o.1, o.0.display())).collect();
    std::fs::write(file, lines.join("\n"))
}

/// One more visit of `dir`; of more than `max` folders the least visited ones go.
pub fn often_count(often: &mut Vec<(PathBuf, u32)>, dir: &Path, max: usize) {
    match often.iter_mut().find(|o| o.0 == dir) {
        Some(o) => o.1 = o.1.saturating_add(1),
        None => often.push((dir.to_path_buf(), 1)),
    }
    if often.len() > max.max(1) {
        // the new one stays even among many: it is the last of its count
        let at = often.iter().enumerate().rev().skip(1).min_by_key(|o| o.1 .1).map_or(0, |o| o.0);
        often.remove(at);
    }
}

/// `s` in at most `max` characters, the middle left out.
fn shorten(s: &str, max: usize) -> String {
    let n = s.chars().count();
    if n <= max.max(8) {
        return s.to_string();
    }
    let keep = max.max(8) - 1;
    let (head, tail) = (keep / 2, keep - keep / 2);
    s.chars().take(head).chain(['…']).chain(s.chars().skip(n - tail)).collect()
}

/// `v` with its first entry in the middle and the others in turn below and above it.
fn around<T>(v: Vec<T>) -> Vec<T> {
    let mut out = std::collections::VecDeque::new();
    for (n, x) in v.into_iter().enumerate() {
        if n % 2 == 1 {
            out.push_back(x);
        } else {
            out.push_front(x);
        }
    }
    out.into()
}

pub struct HistRows {
    /// what the row shows and where it leads
    pub rows: Vec<(String, PathBuf)>,
    /// that many rows are the history; the often used folders follow
    pub split: usize,
    /// the row the list scrolls to
    pub focus: usize,
}

/// The list behind the history button: the folders visited (`hist`, oldest first, `pos` the one shown now),
/// then the often used ones, as the page "Verlauf" asks.
pub fn hist_rows(hist: &[PathBuf], pos: usize, often: &[(PathBuf, u32)], set: &conf::Settings, thin: bool) -> HistRows {
    let cur = hist.get(pos);
    let mut seen = std::collections::HashSet::new();
    // thinned out: a folder only passed on the way down into the next one is left out
    let passed =
        |i: usize, h: &PathBuf| thin && i != pos && hist.get(i + 1).is_some_and(|n| n.parent() == Some(h.as_path()));
    let mut list: Vec<&PathBuf> =
        hist.iter().enumerate().rev().filter(|(i, h)| !passed(*i, h) && seen.insert(*h)).map(|h| h.1).collect();
    let show = set.num("verlauf.verlauf_zeigen", 0, usize::MAX).min(mech::HISTORY_MAX);
    let mid = set.on("verlauf.das_zuletzt_benutzte");
    if mid {
        // the folder shown now in the middle, newer ones above it
        let at = cur.and_then(|c| list.iter().position(|h| *h == c)).unwrap_or(0);
        let from = at.saturating_sub(show / 2).min(list.len().saturating_sub(show));
        list = list.into_iter().skip(from).collect();
    }
    list.truncate(show);
    let mut top: Vec<&(PathBuf, u32)> = often.iter().collect();
    top.sort_by_key(|o| std::cmp::Reverse(o.1));
    top.truncate(set.num("verlauf.oft_zeigen", 0, 999));
    let best = top.first().map(|o| &o.0);
    if set.on("verlauf.das_meistbenutzte_verzeichni") {
        top = around(top);
    }
    let split = list.len();
    let width = set.num("verlauf.breite", 8, 2000);
    let rows: Vec<(String, PathBuf)> = list
        .into_iter()
        .chain(top.into_iter().map(|o| &o.0))
        .map(|h| (shorten(&h.display().to_string(), width), h.clone()))
        .collect();
    let at = |d: Option<&PathBuf>, from: usize, to: usize| {
        d.and_then(|d| rows[from..to].iter().position(|r| r.1 == *d)).map(|n| n + from)
    };
    let focus = match set.num("verlauf.scrollen", 0, 5) {
        0 => at(cur, 0, split).unwrap_or(0),
        1 => at(best, split, rows.len()).unwrap_or(0),
        2 => 0,
        3 => rows.len().saturating_sub(1),
        4 => split / 2,
        _ => split + (rows.len() - split) / 2,
    };
    HistRows { focus: focus.min(rows.len().saturating_sub(1)), rows, split }
}

/// Draws the list into a menu; `scroll` is set while it has to find its place. Returns the folder picked.
pub fn hist_menu(ui: &mut egui::Ui, h: &HistRows, set: &conf::Settings, scroll: &mut bool) -> Option<PathBuf> {
    let font = more::font_n(match set.num("verlauf.schrift", 0, 2) {
        0 => 0,
        1 => 1,
        _ => 3,
    });
    let icons = set.on("verlauf.symbole");
    let mut out = None;
    let salt = egui::IdSalt::new("pic");
    egui::ScrollArea::vertical().max_height(420.0).show(ui, |ui| {
        for (n, (label, dir)) in h.rows.iter().enumerate() {
            if n == h.split && n > 0 {
                ui.separator();
            }
            if hist_row(ui, label, &font, icons, salt, *scroll && n == h.focus) {
                out = Some(dir.clone());
                ui.close();
            }
        }
    });
    *scroll = false;
    out
}

/// One folder of the history menu, with its icon. True when it is clicked; `to_focus` brings it into view.
fn hist_row(
    ui: &mut egui::Ui,
    label: &str,
    font: &egui::FontId,
    icons: bool,
    salt: egui::IdSalt,
    to_focus: bool,
) -> bool {
    let label = egui::RichText::new(label).font(font.clone());
    let button = if icons {
        egui::Button::new((egui::Atom::custom(salt, vec2(16.0, 16.0)), label))
    } else {
        egui::Button::new(label)
    };
    let r = button.atom_ui(ui);
    if let Some(b) = r.rect(salt) {
        icon_at(ui.painter(), b, 23, 1.0);
    }
    if to_focus {
        r.response.scroll_to_me(Some(egui::Align::Center));
    }
    r.response.clicked()
}

/// A typed folder: variables and a leading ~ (the home folder) are expanded; a relative one is taken from `dir`.
fn typed_path(dir: &Path, text: &str) -> PathBuf {
    let t = wire::expand(text.trim().trim_matches('"'));
    let p = match t.strip_prefix('~') {
        Some(rest) => fsops::home().unwrap_or_default().join(rest.trim_start_matches(['/', '\\'])),
        None => PathBuf::from(t),
    };
    dir.join(p)
}

impl App {
    /// A line as the command line runs it: a command of the program, "cd", or a program to start.
    pub fn run_line(&mut self, line: &str) {
        let a = self.active;
        let dir = self.panels[a].dir.clone();
        if self.command(line) {
            return;
        }
        if line == "cd.." || line == "cd .." {
            return self.parent();
        }
        if let Some(arg) = line.strip_prefix("cd ") {
            return self.goto(a, typed_path(&dir, arg), None, None);
        }
        // a typed absolute folder (or one with ~ or %VAR%) is opened, as if "cd" stood before it
        let typed = typed_path(&dir, line);
        if (line.starts_with(['~', '%']) || Path::new(line.trim_matches('"')).is_absolute()) && typed.is_dir() {
            return self.goto(a, typed, None, None);
        }
        if let Err(e) = runas::start(&dir, line, self.de) {
            self.error(e);
        }
    }

    /// A line from the command line, a key, an alias or the menu file: its %-marks take the panels' names first.
    pub fn run_typed(&mut self, line: &str) {
        match self.fill(line) {
            Ok(l) => self.run_line(&l),
            Err(e) => self.error(e),
        }
    }

    /// A typed line whose first word is an alias, with the alias's command in its place.
    pub fn alias(&self, line: &str) -> Option<String> {
        let (first, rest) = line.split_once(' ').unwrap_or((line, ""));
        let a = self.x.alias.iter().find(|a| a.0.eq_ignore_ascii_case(first))?;
        Some(format!("{} {rest}", a.1).trim().to_string())
    }

    /// A key the settings give another command. False = not one of them.
    pub fn own_key(&mut self, name: Option<&str>, key: Key, m: egui::Modifiers) -> bool {
        if self.x.keys.is_empty() {
            return false;
        }
        let Some(name) = name.or_else(|| key_name(key)) else {
            return false;
        };
        let combo = combo(m.ctrl, m.alt, m.shift, win_key(m), name);
        let Some(line) = self.x.keys.iter().find(|k| k.0 == combo).map(|k| k.1.clone()) else {
            return false;
        };
        self.run_typed(&line);
        true
    }

    /// The settings changed: the menu file, the key table and the aliases are read anew.
    pub fn wired_changed(&mut self) {
        self.x.own_menu = load_menu(self.set.get("sprache.menuedatei"));
        self.x.keys = lines_of(&self.set, "keys");
        self.x.alias = lines_of(&self.set, "alias");
        self.ops_changed();
        // the page "FTP" counts for the connection that is open, too
        if let Some(passive) = self.ftp.as_ref().map(|c| c.conf.passive) {
            let conf = self.ftp_conf(passive);
            if let Some(c) = &mut self.ftp {
                c.conf = conf;
            }
        }
        let max = self.set.num("verlauf.oft_max", 1, 10000);
        if self.x.often.len() > max {
            self.x.often.sort_by_key(|o| std::cmp::Reverse(o.1));
            self.x.often.truncate(max);
        }
    }

    /// OK or Apply: what the window holds besides settings goes where it belongs.
    pub fn wired_apply(&mut self, s: &mut conf::Settings) {
        form_clear(s);
        // the ignore list lives in its file when one is named
        let file = wire::expand(s.get("ignorier.datei").trim());
        if !file.is_empty() && read_small(&file).as_deref() != Some(s.get("ignorier.liste")) {
            if let Err(e) = std::fs::write(&file, s.get("ignorier.liste")) {
                self.error(format!("{file}: {e}"));
            }
        }
    }

    /// The often used folders are read at the start and written with the settings.
    pub fn often_load(&mut self) {
        if let Some(f) = often_file(&self.set).filter(|_| self.shot.is_none()) {
            self.x.often = often_read(&f);
        }
    }

    pub fn often_save(&self) {
        if let Some(f) =
            often_file(&self.set).filter(|_| self.shot.is_none() && self.set.on("verlauf.haeufig_verwendete_ordner"))
        {
            let _ = often_write(&f, &self.x.often);
        }
    }

    /// Side `i` shows another folder: one more visit for the list of often used ones.
    pub fn often_went(&mut self, i: usize) {
        let p = &self.panels[i];
        if p.zip.is_none() && p.dir.is_absolute() && !self.x.pass {
            let max = self.set.num("verlauf.oft_max", 1, 10000);
            often_count(&mut self.x.often, &p.dir, max);
        }
    }

    /// The buttons of this file that reach into the program. None = not one of them.
    pub fn wired_conf_push(&mut self, win: &mut Win, key: &str) -> Option<bool> {
        let de = self.de;
        let here = self.panels[self.active].dir.clone();
        match key {
            "viewer.internen_viewer_konfiguriere" => win.front = Some(confx::Front::View(viewer::Draft::of(&win.set))),
            "sprache.menue_waehlen" => {
                win.front = Some(confx::Front::file("sprache.menuedatei", win.set.get("sprache.menuedatei"), &here))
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

    /// Opens the menu file of the settings; without one, a file with the built-in menu is started.
    fn edit_menu_file(&mut self, win: &mut Win, de: bool) {
        let mut file = wire::expand(win.set.get("sprache.menuedatei").trim());
        if file.is_empty() {
            // a start: the built-in menu as a file next to the settings
            match self.menu_start_file(de) {
                Ok(p) => {
                    file = p.display().to_string();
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

    /// The file with the built-in menu next to the settings, written when it does not exist yet.
    fn menu_start_file(&self, de: bool) -> Result<PathBuf, String> {
        let dir = conf_path().filter(|_| self.shot.is_none()).and_then(|p| p.parent().map(Path::to_path_buf));
        let p = dir.unwrap_or_else(std::env::temp_dir).join("twin-panel.mnu");
        if !p.exists() {
            std::fs::create_dir_all(p.parent().unwrap_or(Path::new(".")))
                .and_then(|_| std::fs::write(&p, menu_text(de)))
                .map_err(|e| e.to_string())?;
        }
        Ok(p)
    }

    /// Writes the often used folders into their file.
    fn save_often(&self, win: &mut Win, de: bool) {
        let done = often_file(&win.set).map(|f| often_write(&f, &self.x.often));
        win.note = match done {
            Some(Ok(())) => tr(de, "Gespeichert.", "Saved.").into(),
            Some(Err(e)) => e.to_string(),
            None => tr(de, "Das Speichern ist oben abgeschaltet.", "Saving is turned off above.").into(),
        };
    }

    /// Forgets the often used folders, in memory and in their file.
    fn clear_often(&mut self, win: &mut Win, de: bool) {
        self.x.often.clear();
        if let Some(f) = often_file(&win.set).filter(|f| f.exists()) {
            let _ = often_write(&f, &[]);
        }
        win.note =
            tr(de, "Die häufig verwendeten Ordner sind vergessen.", "The often used folders are forgotten.").into();
    }
}

/// The names the lists leave out: the lines of the file the settings name, else of the list kept in the settings.
pub fn ignore_lines(s: &conf::Settings) -> Vec<String> {
    let file = read_small(&wire::expand(s.get("ignorier.datei").trim()))
        .filter(|_| !s.get("ignorier.datei").trim().is_empty());
    file.as_deref().unwrap_or(s.get("ignorier.liste")).lines().map(str::to_string).collect()
}

impl App {
    /// A file operation is over: its sound, when the settings name one.
    pub fn job_sound(&self, job: &fsops::Job) {
        let secs = job.t0.map_or(0.0, |t| t.elapsed().as_secs_f32());
        if let Some(f) = sound_for(&self.set, job.what, !job.errors.is_empty(), secs).filter(|_| self.shot.is_none()) {
            play(f);
        }
    }
}

// ---- dragging with the mouse ----

pub enum Drag {
    /// the marked files of this side hang on the mouse
    Files(usize),
    /// a rubber band over this side's list: where it began, and what was marked before
    Band(usize, egui::Pos2, Vec<bool>),
}

impl App {
    /// Once a frame: files dragged to the other panel or onto the F8 button, and the rubber band that marks.
    /// ponytail: a drop lands in the folder the other panel shows, never in a folder row under the mouse; the band does not scroll the list
    pub fn drag_frame(&mut self, ui: &egui::Ui) {
        let ctx = ui.ctx().clone();
        let read = |i: &egui::InputState| {
            (
                i.pointer.press_origin(),
                i.pointer.latest_pos(),
                i.pointer.primary_down(),
                i.pointer.is_decidedly_dragging(),
                i.modifiers.shift,
                i.key_pressed(Key::Escape),
            )
        };
        let (origin, pos, down, moving, shift, esc) = ctx.input(read);
        let bar = views::bar_held();
        let free = self.idle(&ctx) && self.rename.is_none();
        let Some(drag) = self.x.drag.take() else {
            self.drag_start(origin, down && moving && free && !bar);
            return;
        };
        if esc || !free {
            return;
        }
        let over = |r: Option<Rect>| pos.zip(r).is_some_and(|(q, r)| r.contains(q));
        match drag {
            Drag::Files(side) => {
                let (to_panel, to_f8) = (over(self.x.rects[1 - side]), over(self.x.f8));
                if down {
                    self.drag_hover(side, (to_panel, to_f8), shift, pos, &ctx);
                    return;
                }
                self.active = side;
                self.drop_files(to_panel, to_f8, shift, &ctx);
            }
            Drag::Band(side, from, base) => {
                let (true, Some(q)) = (down, pos) else { return };
                self.drag_band(side, from, base, q, &ctx);
            }
        }
    }

    /// Starts a drag where the mouse was pressed: the files of a row, or the rubber band beside them.
    fn drag_start(&mut self, origin: Option<egui::Pos2>, armed: bool) {
        let side =
            origin.filter(|_| armed).and_then(|o| (0..2).find(|i| self.x.rects[*i].is_some_and(|r| r.contains(o))));
        let (Some(o), Some(side)) = (origin, side) else { return };
        if self.panels[side].tree.is_some() || self.quick == Some(side) {
            return;
        }
        let (top, rows) = &self.x.rows[side];
        let at = rows.iter().position(|r| r.0.contains(o));
        // with the right button marking, a row is taken anywhere; else by its icon or name, and the space beside it is the rubber band's
        let grab = at.is_some_and(|k| self.opts.rmb || o.x <= rows[k].1);
        let pan = &mut self.panels[side];
        let row = at.map(|k| top + k).filter(|n| grab && pan.entries.get(*n).is_some_and(|e| e.name != ".."));
        if let Some(n) = row {
            // a row that is not marked goes alone
            if !pan.entries[n].selected {
                pan.entries.iter_mut().for_each(|e| e.selected = false);
                pan.cursor = n;
            }
            self.x.drag = Some(Drag::Files(side));
        } else if !self.opts.rmb && !grab && self.set.on("operation.gummiband_markierung") {
            self.x.drag = Some(Drag::Band(side, o, pan.entries.iter().map(|e| e.selected).collect()));
        }
        if self.x.drag.is_some() {
            self.active = side;
        }
    }

    /// The files are carried: the cursor shows where a drop would land, and the count and the action are shown beside it.
    fn drag_hover(
        &mut self,
        side: usize,
        (to_panel, to_f8): (bool, bool),
        shift: bool,
        pos: Option<egui::Pos2>,
        ctx: &egui::Context,
    ) {
        let n = self.panels[side].entries.iter().filter(|e| e.selected).count().max(1);
        let de = self.de;
        let what = if to_f8 {
            ("löschen", "delete")
        } else if shift {
            ("verschieben", "move")
        } else {
            ("kopieren", "copy")
        };
        ctx.set_cursor_icon(if to_panel || to_f8 { egui::CursorIcon::Grabbing } else { egui::CursorIcon::NoDrop });
        Self::paint_drag_label(ctx, pos, &format!("{n} × {}", tr(de, what.0, what.1)));
        self.x.drag = Some(Drag::Files(side));
    }

    /// The label that follows the cursor while files are carried.
    fn paint_drag_label(ctx: &egui::Context, at: Option<egui::Pos2>, label: &str) {
        let Some(q) = at else { return };
        let p = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("drag")));
        let b = Rect::from_min_size(q + vec2(14.0, 16.0), vec2(label.chars().count() as f32 * 6.5 + 10.0, 18.0));
        p.rect(b, 2.0, more::pal().paper, Stroke::new(1.0, more::pal().edge), StrokeKind::Inside);
        text(&p, b.left() + 5.0, b.center().y - 1.0, Align2::LEFT_CENTER, label, more::pal().ink);
    }

    /// The files are dropped: onto the other panel they are copied or moved, onto F8 they are deleted.
    fn drop_files(&mut self, to_panel: bool, to_f8: bool, shift: bool, ctx: &egui::Context) {
        if to_panel {
            self.drop_run(if shift { Cmd::Move } else { Cmd::Copy }, self.set.on("diverses.drag_drop_kopieren"), ctx);
        } else if to_f8 {
            self.drop_run(Cmd::Delete, self.set.on("diverses.drag_drop_auf"), ctx);
        }
    }

    /// The rubber band from `from` to `q` marks the rows it touches; the rows marked before it stay marked.
    fn drag_band(&mut self, side: usize, from: egui::Pos2, base: Vec<bool>, q: egui::Pos2, ctx: &egui::Context) {
        let band = Rect::from_two_pos(from, q);
        let (top, rows) = &self.x.rows[side];
        for (k, r) in rows.iter().enumerate() {
            if let Some(e) = self.panels[side].entries.get_mut(top + k).filter(|e| e.name != "..") {
                e.selected = base.get(top + k).copied().unwrap_or(false) || band.intersects(r.0);
            }
        }
        let p = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("drag")));
        let clip = self.x.rects[side].unwrap_or(band);
        p.with_clip_rect(clip).rect_stroke(band, 0.0, Stroke::new(1.0, more::pal().ink), StrokeKind::Inside);
        self.x.drag = Some(Drag::Band(side, from, base));
    }

    /// A command the mouse asked for by dropping; without `ask` its question is answered at once.
    fn drop_run(&mut self, c: Cmd, ask: bool, ctx: &egui::Context) {
        self.run(c, ctx);
        if ask {
            return;
        }
        match std::mem::replace(&mut self.dlg, Dlg::None) {
            Dlg::Input { ask: a @ Ask::Copy, text, .. } => self.input_done(a, text),
            Dlg::Tool(t) => copydlg::quick(self, t),
            other => self.dlg = other,
        }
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
            MenuItem::Cmd("oben".into(), String::new(), "cd ..".into()),
        ];
        // the popup left open is closed at the end of the file
        assert_eq!(m, [MenuItem::Sub("Datei".into(), file)]);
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

    #[test]
    fn history_rows_follow_the_page() {
        let p = |s: &str| PathBuf::from(s);
        let hist = [p("/a"), p("/a/b"), p("/a/b/c"), p("/x"), p("/a/b/c"), p("/y")];
        let mut set = conf::Settings::default();
        let names = |h: &HistRows| h.rows.iter().map(|r| r.0.replace('\\', "/")).collect::<Vec<_>>().join(" ");
        // thinned out: /a and /a/b were only passed; the newest stands first, nothing twice
        let h = hist_rows(&hist, 5, &[], &set, true);
        assert_eq!((names(&h).as_str(), h.split, h.focus), ("/y /a/b/c /x", 3, 0));
        assert_eq!(names(&hist_rows(&hist, 5, &[], &set, false)), "/y /a/b/c /x /a/b /a");
        // the often used ones below, by visits; the most used one in the middle when asked for
        let often = [(p("/o1"), 1), (p("/o9"), 9), (p("/o5"), 5)];
        set.set("verlauf.scrollen", "1");
        let h = hist_rows(&hist, 5, &often, &set, true);
        assert_eq!((names(&h).as_str(), h.split, h.focus), ("/y /a/b/c /x /o9 /o5 /o1", 3, 3));
        set.set("verlauf.das_meistbenutzte_verzeichni", "1");
        let h = hist_rows(&hist, 5, &often, &set, true);
        assert_eq!((names(&h).as_str(), h.focus), ("/y /a/b/c /x /o1 /o9 /o5", 4));
        assert_eq!(shorten("C:/a/very/long/path", 8), "C:/…path");
        // counting: the least visited folder makes room
        let mut o = vec![(p("/a"), 3), (p("/b"), 1), (p("/c"), 2)];
        often_count(&mut o, Path::new("/d"), 3);
        often_count(&mut o, Path::new("/a"), 3);
        assert_eq!(o, [(p("/a"), 4), (p("/c"), 2), (p("/d"), 1)]);
    }

    #[test]
    fn sounds_wait_for_long_operations() {
        let mut set = conf::Settings::default();
        set.set_free("sound.0", "copy.wav");
        set.set_free("sound.5", "oops.wav");
        assert_eq!(sound_for(&set, 0, false, 0.1), Some("copy.wav".into()));
        assert_eq!(sound_for(&set, 2, false, 99.0), None);
        assert_eq!(sound_for(&set, 2, true, 0.0), Some("oops.wav".into()));
        set.set("diverses.nur_bei_langen", "1");
        assert_eq!((sound_for(&set, 0, false, 9.0), sound_for(&set, 0, false, 11.0)), (None, Some("copy.wav".into())));
        assert_eq!(combo(true, false, true, false, "F5"), "CTRL+SHIFT+F5");
        assert_eq!(
            (key_name(Key::F5), key_name(Key::Num7), key_name(Key::PageUp), key_name(Key::ArrowUp)),
            (Some("F5"), Some("7"), Some("PGUP"), None)
        );
    }
}
