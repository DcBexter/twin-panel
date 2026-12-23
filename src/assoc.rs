//! File associations: the system's ("Verknüpfen") and the program's own ("Eigene Dateizuordnungen").
//! The system's file types go through `Store` (the registry on Windows, the xdg files on Linux, a
//! stand-in in the tests). The program's own list is `Settings::recs("assoc")`; Enter and "Öffnen mit..."
//! look into it before the system's way.
use super::{conf, egui, extra, form, fsops, mech, sys, tr, App};
use crate::form::Tool;
#[cfg(target_os = "linux")]
use std::collections::BTreeMap;
#[cfg(windows)]
use std::collections::BTreeSet;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

/// The free setting that offers the actions of all matching types ("Weitere Befehle …").
const ALL: &str = "assoc_extra";

type Pick = Receiver<io::Result<Option<PathBuf>>>;
/// The types a thread has read: the store it belongs to, and the list or the error.
type Loaded = (Box<dyn Store>, io::Result<Snapshot>);

/// One action of a file type: its name and the command line it starts.
#[derive(Clone, Default, PartialEq, Debug)]
pub struct Verb {
    pub name: String,
    pub cmd: String,
    /// the action has a DDE part in the system: shown, never edited here
    pub dde: bool,
}

/// A file type of the system (`id` = its key name) or an internal entry (`id` = its file pattern).
#[derive(Clone, Default, Debug)]
pub struct FType {
    pub id: String,
    pub desc: String,
    /// "file,index" of the icon
    pub icon: String,
    /// name of the default action ("" = none)
    pub default: String,
    pub verbs: Vec<Verb>,
}

/// What the system store holds: each extension with its type id ("" = none), and the types.
#[derive(Clone, Default, Debug)]
pub struct Snapshot {
    pub exts: Vec<(String, String)>,
    pub types: Vec<FType>,
}

/// The system's file type store. `load` runs on a thread of its own.
pub trait Store: Send {
    fn load(&self) -> io::Result<Snapshot>;
    /// Makes `id` the type of `ext` (".txt").
    fn link(&mut self, ext: &str, id: &str) -> io::Result<()>;
    /// Takes the type of `ext` away; the type itself stays.
    fn unlink(&mut self, ext: &str) -> io::Result<()>;
    /// Writes the description, icon and actions of `t`, and deletes the actions the person removed.
    fn save_type(&mut self, t: &FType) -> io::Result<()>;
    /// A new type that opens files with the program `path`.
    fn new_type(&mut self, path: &Path) -> io::Result<FType>;
    /// The system's window for a program file; the answer comes on the channel.
    fn pick(&self, title: &str) -> Pick {
        spawn_pick(title)
    }
}

fn spawn_pick(title: &str) -> Pick {
    let (tx, rx) = mpsc::channel();
    let title = title.to_string();
    std::thread::spawn(move || {
        let _ = tx.send(sys::choose_program(&title));
    });
    rx
}

/// The store of this system; None where the program has none (macOS).
#[cfg(windows)]
fn real_store() -> Option<Box<dyn Store>> {
    Some(Box::new(Reg))
}

#[cfg(target_os = "linux")]
fn real_store() -> Option<Box<dyn Store>> {
    Some(Box::new(Xdg))
}

#[cfg(not(any(windows, target_os = "linux")))]
fn real_store() -> Option<Box<dyn Store>> {
    None
}

// ----- checks of what the person types -----

/// The extension as typed, with its dot and in lower case; None when it is no extension.
fn clean_ext(s: &str) -> Option<String> {
    let e = s.trim().trim_start_matches('.');
    let ok = !e.is_empty() && e.chars().count() <= 63 && e.chars().all(|c| c.is_alphanumeric() || "-_+~".contains(c));
    ok.then(|| format!(".{}", e.to_lowercase()))
}

/// A type or action name: short, not empty, no control characters, no backslash (the registry's separator).
fn name_ok(s: &str, max: usize) -> bool {
    let t = s.trim();
    !t.is_empty()
        && t.chars().count() <= max
        && t != "."
        && t != ".."
        && t.chars().all(|c| !c.is_control() && c != '\\')
}

/// Free text such as a description or an icon: short, no control characters.
fn text_ok(s: &str, max: usize) -> bool {
    s.chars().count() <= max && !s.chars().any(char::is_control)
}

/// A command line: not empty, no control characters.
fn cmd_ok(s: &str) -> bool {
    !s.trim().is_empty() && text_ok(s, 2000)
}

/// A file pattern ("*.txt"), or a regular expression after a "<".
fn pattern_ok(s: &str) -> bool {
    let t = s.trim();
    if let Some(re) = t.strip_prefix('<') {
        return !re.is_empty() && regex::Regex::new(&format!("(?i){re}")).is_ok();
    }
    !t.is_empty() && !t.contains(['\\', '/']) && text_ok(t, 260)
}

// ----- the program's own list and the command lines -----

/// Does the internal pattern take the file `name`? A "<" at the start makes it a regular expression.
fn pat_hits(pat: &str, name: &str) -> bool {
    match pat.strip_prefix('<') {
        Some(re) => regex::Regex::new(&format!("(?i){re}")).is_ok_and(|r| r.is_match(name)),
        None => mech::wild(pat, name),
    }
}

/// The command line that starts `file` with `cmd`: the file goes in quotes where a placeholder stands, else at the end.
fn expand(cmd: &str, file: &Path) -> String {
    let q = format!("\"{}\"", file.display());
    let mut out = cmd.to_string();
    let mut hit = false;
    for ph in ["\"%1\"", "\"%L\"", "%1", "%L", "%l", "%*", "%f", "%F", "%u", "%U"] {
        if out.contains(ph) {
            hit = true;
            out = out.replace(ph, &q);
        }
    }
    if !hit {
        out = format!("{out} {q}");
    }
    out.trim().to_string()
}

/// The entries of the program's own list, in the order they are tried.
fn rows_of(set: &conf::Settings) -> Vec<FType> {
    set.recs("assoc")
        .into_iter()
        .filter_map(|r| {
            let mut f = r.into_iter();
            let id = f.next()?;
            let default = f.next().unwrap_or_default();
            let verbs = f
                .collect::<Vec<String>>()
                .chunks(2)
                .map(|c| Verb { name: c[0].clone(), cmd: c.get(1).cloned().unwrap_or_default(), dde: false })
                .collect();
            Some(FType { id, default, verbs, ..Default::default() })
        })
        .collect()
}

/// The record of an entry: pattern, default action, then name and command of each action.
fn rec_of(t: &FType) -> Vec<String> {
    let mut r = vec![t.id.clone(), t.default.clone()];
    for v in &t.verbs {
        r.push(v.name.clone());
        r.push(v.cmd.clone());
    }
    r
}

/// The entries that take the file `name`, in order.
fn hits<'a>(rows: &'a [FType], name: &str) -> Vec<&'a FType> {
    rows.iter().filter(|t| pat_hits(&t.id, name)).collect()
}

/// The action that opens a file of this type: the default one, else "open", else the first.
fn default_verb(t: &FType) -> Option<&Verb> {
    t.verbs
        .iter()
        .find(|v| v.name == t.default)
        .or_else(|| t.verbs.iter().find(|v| v.name.eq_ignore_ascii_case("open")))
        .or(t.verbs.first())
}

/// Text of a type in the list: its name and the command that opens it.
fn type_label(t: &FType) -> String {
    let name = if t.desc.is_empty() { &t.id } else { &t.desc };
    format!("{name} ({})", default_verb(t).map_or("", |v| v.cmd.as_str()))
}

/// Starts `line` in `dir`. The tests record the line instead.
pub fn start(dir: &Path, line: &str) -> io::Result<()> {
    #[cfg(test)]
    {
        let _ = dir;
        STARTED.with(|s| s.borrow_mut().push(line.to_string()));
        Ok(())
    }
    #[cfg(not(test))]
    fsops::run_cmd(dir, line)
}

#[cfg(test)]
thread_local! {
    static STARTED: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Opens `dir/name` with the program's own association when an entry takes the name (Enter, double click).
/// False when none does: the caller opens the file the usual way.
pub fn open_internal(app: &mut App, dir: &Path, name: &str) -> bool {
    let path = dir.join(name);
    // a name with % or ! would change the command line that cmd runs
    if !extra::shell_safe(&path.to_string_lossy()) {
        return false;
    }
    let rows = rows_of(&app.set);
    let Some(line) = hits(&rows, name).first().and_then(|t| default_verb(t)).map(|v| expand(&v.cmd, &path)) else {
        return false;
    };
    if let Err(e) = start(dir, &line) {
        app.error(e);
    }
    true
}

/// "Öffnen mit...": the program's own actions for the file as a choice (those of the first matching
/// entry, or of all of them when the box is on), the system's window last. False when no entry takes
/// the file or the name is unsafe for a command line: the caller shows the system's window.
pub fn open_with(app: &mut App, dir: &Path, name: &str) -> bool {
    let path = dir.join(name);
    if !extra::shell_safe(&path.to_string_lossy()) {
        return false;
    }
    let rows = rows_of(&app.set);
    let found = hits(&rows, name);
    let take = if app.set.free(ALL) == "1" { found.len() } else { 1 };
    let (mut opts, mut lines) = (vec![], vec![]);
    for t in found.into_iter().take(take) {
        for v in &t.verbs {
            opts.push(format!("{} ({})", v.name, v.cmd));
            lines.push(expand(&v.cmd, &path));
        }
    }
    if opts.is_empty() {
        return false;
    }
    let de = app.de;
    let n = lines.len();
    opts.push(tr(de, "Mit dem System-Dialog...", "With the system's dialog...").to_string());
    let (dir, title) = (dir.to_path_buf(), tr(de, "Öffnen mit", "Open with").to_string());
    app.choose(&title, opts, move |app, i| {
        if i < n {
            if let Err(e) = start(&dir, &lines[i]) {
                app.error(e);
            }
        } else {
            system_open_with(app, &path);
        }
    });
    true
}

/// The system's window for choosing the program of a file (Windows only).
pub fn system_open_with(app: &mut App, path: &Path) {
    let de = app.de;
    match fsops::associate(path) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::Unsupported => {
            let text = tr(
                de,
                "Welches Programm einen Dateityp öffnet, legen auf diesem System die Systemeinstellungen fest.",
                "On this system the system settings decide which program opens a file type.",
            );
            app.info(tr(de, "Verknüpfen", "Associate"), text);
        }
        Err(e) => app.error(e),
    }
}

/// cm_Associate: the window of the system's file types, with the extension of the cursor file.
pub fn open_system(app: &mut App) {
    let de = app.de;
    let p = &app.panels[app.active];
    let ext = p.cur().filter(|e| !e.is_dir).map(|e| mech::split_name(&e.name).1.to_string()).unwrap_or_default();
    match real_store() {
        Some(s) => app.tool(Assoc::new(s, &ext)),
        None => {
            let text = tr(
                de,
                "Auf diesem System ist das nicht verfügbar. Die Zuordnung setzt man im Finder: Datei wählen, Ablage > Informationen (⌘I), dort „Öffnen mit“ und „Für alle Dokumente dieser Art ändern“.",
                "Not available on this system. Set the association in Finder: select the file, File > Get Info (⌘I), then under \"Open with\" choose \"Change All\".",
            );
            app.info(tr(de, "Verknüpfen", "Associate"), text);
        }
    }
}

/// cm_InternalAssociate: the window of the program's own list.
pub fn open_list(app: &mut App) {
    let w = Internal::new(&app.set);
    app.tool(w);
}

/// The type of an extension in the snapshot ("" = none).
fn current(snap: &Snapshot, ext: &str) -> String {
    snap.exts.iter().find(|(e, _)| e.eq_ignore_ascii_case(ext)).map(|(_, id)| id.clone()).unwrap_or_default()
}

/// What a button or key asked for.
#[derive(Clone, Copy, PartialEq)]
enum Act {
    Add,
    New,
    Edit,
    Del,
    Default,
    Pick,
    Ok,
    Cancel,
}

// ----- "Verknüpfen": the system's type of an extension -----

/// The window "Verknüpfen": the type of an extension, chosen from the registered types.
pub struct Assoc {
    store: Option<Box<dyn Store>>,
    loading: Option<Receiver<Loaded>>,
    pick: Option<Pick>,
    snap: Option<Snapshot>,
    ext: String,
    filter: String,
    /// the type ticked in the list; "" = none ("(keine)")
    sel: String,
    edit: Option<TypeEdit>,
    msg: String,
}

impl Assoc {
    /// The window for `ext` (with or without its dot). The types are read on a thread of their own.
    pub fn new(store: Box<dyn Store>, ext: &str) -> Assoc {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let r = store.load();
            let _ = tx.send((store, r));
        });
        Assoc {
            store: None,
            loading: Some(rx),
            pick: None,
            snap: None,
            ext: clean_ext(ext).unwrap_or_default(),
            filter: String::new(),
            sel: String::new(),
            edit: None,
            msg: String::new(),
        }
    }

    /// Takes in what the threads brought: the loaded types, a program chosen for a new type.
    fn poll(&mut self) {
        self.poll_loaded();
        self.poll_pick();
    }

    /// Takes in the types the thread has read.
    fn poll_loaded(&mut self) {
        let got = self.loading.as_ref().and_then(|rx| rx.try_recv().ok());
        let Some((s, r)) = got else { return };
        self.loading = None;
        self.store = Some(s);
        match r {
            Ok(mut snap) => {
                // the name shown: the description, or the key name where there is none
                snap.types.sort_by_key(|t| if t.desc.is_empty() { t.id.to_lowercase() } else { t.desc.to_lowercase() });
                self.sel = current(&snap, &self.ext);
                self.snap = Some(snap);
            }
            Err(e) => self.msg = e.to_string(),
        }
    }

    /// Takes in the program chosen for a new type.
    fn poll_pick(&mut self) {
        let got = self.pick.as_ref().and_then(|rx| rx.try_recv().ok());
        let Some(got) = got else { return };
        self.pick = None;
        match got {
            Ok(Some(p)) => self.add_type(&p),
            Ok(None) => {}
            Err(e) => self.msg = e.to_string(),
        }
    }

    /// Adds a type for `program` to the list and selects it.
    fn add_type(&mut self, program: &Path) {
        match self.store.as_mut().map(|s| s.new_type(program)) {
            Some(Ok(t)) => {
                self.sel = t.id.clone();
                if let Some(snap) = &mut self.snap {
                    snap.types.push(t);
                }
            }
            Some(Err(e)) => self.msg = e.to_string(),
            None => {}
        }
    }

    /// The rows of the list: "(keine)" first, then the types that match the filter.
    fn rows(&self, de: bool) -> Vec<(String, String)> {
        let mut v = vec![(String::new(), tr(de, "(keine)", "(none)").to_string())];
        let f = self.filter.trim().to_lowercase();
        if let Some(snap) = &self.snap {
            for t in &snap.types {
                let label = type_label(t);
                if f.is_empty() || label.to_lowercase().contains(&f) {
                    v.push((t.id.clone(), label));
                }
            }
        }
        v
    }

    /// Makes the choice of the window true: the type of the extension is linked, or taken away.
    fn ok(&mut self, de: bool) -> Result<(), String> {
        let ext = clean_ext(&self.ext).ok_or_else(|| {
            tr(
                de,
                "Die Endung ist ungültig: nur Buchstaben, Ziffern und - _ + ~.",
                "The extension is invalid: only letters, digits and - _ + ~.",
            )
            .to_string()
        })?;
        let cur = self.snap.as_ref().map(|s| current(s, &ext)).unwrap_or_default();
        if self.sel != cur {
            let store = self.store.as_mut().ok_or_else(|| {
                tr(de, "Die Dateitypen sind noch nicht gelesen.", "The file types are not read yet.").to_string()
            })?;
            let r = if self.sel.is_empty() { store.unlink(&ext) } else { store.link(&ext, &self.sel) };
            r.map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    /// Writes an edited type to the system and into the list.
    fn write(&mut self, t: &FType) -> Result<(), String> {
        let store = self.store.as_mut().ok_or_else(|| "not read".to_string())?;
        store.save_type(t).map_err(|e| e.to_string())?;
        if let Some(snap) = &mut self.snap {
            match snap.types.iter_mut().find(|x| x.id == t.id) {
                Some(x) => *x = t.clone(),
                None => snap.types.push(t.clone()),
            }
        }
        Ok(())
    }
}

impl Tool for Assoc {
    fn show(&mut self, app: &mut App, ctx: &egui::Context, enter: bool) -> bool {
        let de = app.de;
        self.poll();
        if self.loading.is_some() || self.pick.is_some() {
            ctx.request_repaint_after(Duration::from_millis(50));
        }
        let sub = self.edit.is_some();
        let rows = self.rows(de);
        let mut act = None;
        let closed = form::window(ctx, "assoc.system", tr(de, "Verknüpfen", "Associate"), 486.0, |ui| {
            self.window_ui(ui, &rows, enter, de, &mut act);
        });
        if sub {
            self.show_edit(ctx, de, enter);
            return true;
        }
        if closed {
            return false;
        }
        self.run_act(act, de)
    }
}

impl Assoc {
    /// The body of the window. The list is read only while the type window is in front.
    fn window_ui(
        &mut self,
        ui: &mut egui::Ui,
        rows: &[(String, String)],
        enter: bool,
        de: bool,
        act: &mut Option<Act>,
    ) {
        let sub = self.edit.is_some();
        let ready = self.snap.is_some();
        // while the type window is in front, this one is read only
        ui.add_enabled_ui(!sub, |ui| {
            ui.label(tr(de, "Alle Dateien mit Erweiterung (Endung):", "All files with extension:"));
            ui.horizontal(|ui| self.ext_row(ui, de));
            ui.label(tr(de, "Verknüpfen mit:", "Associate with:"));
            ui.add(egui::TextEdit::singleline(&mut self.filter).desired_width(355.0));
            ui.horizontal_top(|ui| {
                self.list_box(ui, rows);
                self.buttons(ui, ready, enter, de, act);
            });
        });
        if !self.msg.is_empty() {
            ui.colored_label(egui::Color32::RED, self.msg.as_str());
        }
    }

    /// The extension field with the drop down of the known extensions.
    fn ext_row(&mut self, ui: &mut egui::Ui, de: bool) {
        ui.add(egui::TextEdit::singleline(&mut self.ext).desired_width(330.0));
        // ponytail: every known extension is drawn when the list opens, show_rows in the popup if that gets slow
        let snap = self.snap.as_ref();
        egui::ComboBox::from_id_salt("assoc.exts")
            .width(22.0)
            .selected_text("")
            .show_ui(ui, |ui| {
                for (e, _) in snap.into_iter().flat_map(|s| &s.exts) {
                    if ui.selectable_label(false, e.as_str()).clicked() {
                        self.ext = e.clone();
                        ui.close();
                    }
                }
            })
            .response
            .on_hover_text(tr(de, "Bekannte Endungen", "Known extensions"));
    }

    /// The list of types, in a box of fixed size.
    fn list_box(&mut self, ui: &mut egui::Ui, rows: &[(String, String)]) {
        let h = ui.text_style_height(&egui::TextStyle::Body);
        // a fixed box: the list must not take the width of the buttons beside it
        ui.allocate_ui_with_layout(egui::vec2(355.0, 220.0), egui::Layout::top_down(egui::Align::LEFT), |ui| {
            egui::ScrollArea::vertical().id_salt("assoc.list").auto_shrink([false, false]).show_rows(
                ui,
                h,
                rows.len(),
                |ui, range| {
                    for (id, text) in &rows[range] {
                        if ui.add(egui::Button::selectable(self.sel == *id, text.as_str()).truncate()).clicked() {
                            self.sel = id.clone();
                        }
                    }
                },
            );
        });
    }

    /// The buttons beside the list; a click sets `act`.
    fn buttons(&self, ui: &mut egui::Ui, ready: bool, enter: bool, de: bool, act: &mut Option<Act>) {
        ui.vertical(|ui| {
            if ui.add_enabled(ready, egui::Button::new(tr(de, "Neu", "New"))).clicked() {
                *act = Some(Act::New);
            }
            if ui
                .add_enabled(
                    ready && !self.sel.is_empty(),
                    egui::Button::new(tr(de, "Typ bearbeiten...", "Edit type...")),
                )
                .clicked()
            {
                *act = Some(Act::Edit);
            }
            // takes the type away from the extension; the type itself stays
            if ui.add_enabled(ready, egui::Button::new(tr(de, "Löschen", "Delete"))).clicked() {
                *act = Some(Act::Del);
            }
            ui.add_space(20.0);
            if ui.add_enabled(ready, egui::Button::new("OK")).clicked() || (enter && ready) {
                *act = Some(Act::Ok);
            }
            if ui.button(tr(de, "Abbrechen", "Cancel")).clicked() {
                *act = Some(Act::Cancel);
            }
        });
    }

    /// Shows the type window in front of this one and writes its result.
    fn show_edit(&mut self, ctx: &egui::Context, de: bool, enter: bool) {
        if let Some(mut e) = self.edit.take() {
            match e.show(ctx, de, enter) {
                None => self.edit = Some(e),
                Some(true) => {
                    if let Err(m) = self.write(&e.t) {
                        e.msg = m;
                        self.edit = Some(e);
                    }
                }
                Some(false) => {}
            }
        }
    }

    /// Runs the button that was clicked; false when the window closes.
    fn run_act(&mut self, act: Option<Act>, de: bool) -> bool {
        match act {
            Some(Act::Cancel) => false,
            Some(Act::Ok) => match self.ok(de) {
                Ok(()) => false,
                Err(m) => {
                    self.msg = m;
                    true
                }
            },
            Some(Act::New) => {
                self.pick = self.store.as_ref().map(|s| s.pick(tr(de, "Programm wählen", "Choose a program")));
                true
            }
            Some(Act::Edit) => {
                self.start_edit();
                true
            }
            Some(Act::Del) => {
                self.sel.clear();
                true
            }
            _ => true,
        }
    }

    /// Opens the type window for the selected type.
    fn start_edit(&mut self) {
        let t = self.snap.as_ref().and_then(|s| s.types.iter().find(|t| t.id == self.sel)).cloned();
        if let Some(t) = t {
            self.edit = Some(TypeEdit::new(t, true));
        }
    }
}

// ----- "Dateityp bearbeiten": one type (or entry) with its actions; used by both windows -----

/// The window "Dateityp bearbeiten" for a system type (`sys`) or an internal entry.
pub struct TypeEdit {
    pub t: FType,
    /// a system type: its name stays, the description and DDE show; else an entry whose name is its pattern
    sys: bool,
    sel: usize,
    ifile: String,
    iidx: String,
    /// the action window in front of this one
    verb: Option<VerbEdit>,
    pick: Option<Pick>,
    msg: String,
}

/// The window "Aktion": a name and a command; `at` = the action it changes, None = a new one.
struct VerbEdit {
    at: Option<usize>,
    name: String,
    cmd: String,
    msg: String,
}

impl TypeEdit {
    pub fn new(t: FType, sys: bool) -> TypeEdit {
        let (ifile, iidx) = match t.icon.rfind(',') {
            Some(i) => (t.icon[..i].to_string(), t.icon[i + 1..].to_string()),
            None => (t.icon.clone(), String::new()),
        };
        TypeEdit { t, sys, sel: 0, ifile, iidx, verb: None, pick: None, msg: String::new() }
    }

    /// None = still open, Some(true) = OK, Some(false) = cancelled.
    pub fn show(&mut self, ctx: &egui::Context, de: bool, enter: bool) -> Option<bool> {
        self.poll_pick(ctx);
        let mut act = None;
        let closed = form::window(ctx, "assoc.type", tr(de, "Dateityp bearbeiten", "Edit file type"), 390.0, |ui| {
            self.type_ui(ui, enter, de, &mut act);
        });
        if self.verb.is_some() {
            self.action_ui(ctx, de, enter);
            return None;
        }
        if closed {
            return Some(false);
        }
        self.run_type_act(act, de)
    }

    /// Takes in the program chosen for the command of an action.
    fn poll_pick(&mut self, ctx: &egui::Context) {
        let got = self.pick.as_ref().and_then(|rx| rx.try_recv().ok());
        if let Some(got) = got {
            self.pick = None;
            match got {
                Ok(Some(p)) => {
                    let cmd = format!("\"{}\" \"%1\"", p.display());
                    if let Some(v) = self.verb.as_mut() {
                        v.cmd = cmd;
                    } else if let Some(v) = self.t.verbs.get_mut(self.sel) {
                        v.cmd = cmd;
                    }
                }
                Ok(None) => {}
                Err(e) => self.msg = e.to_string(),
            }
        }
        if self.pick.is_some() {
            ctx.request_repaint_after(Duration::from_millis(50));
        }
    }

    /// The body of the window. Read only while the action window is in front of it.
    fn type_ui(&mut self, ui: &mut egui::Ui, enter: bool, de: bool, act: &mut Option<Act>) {
        let sub = self.verb.is_some();
        let has = !self.t.verbs.is_empty();
        ui.add_enabled_ui(!sub, |ui| {
            if self.sys {
                self.sys_fields(ui, de);
            } else {
                ui.label(tr(de, "Dateiart (Muster):", "File type (pattern):"));
                ui.add(egui::TextEdit::singleline(&mut self.t.id).desired_width(360.0));
            }
            ui.strong(tr(de, "Aktionen", "Actions"));
            ui.horizontal(|ui| self.verb_row(ui, has, de, act));
            self.verb_list(ui);
            ui.horizontal(|ui| self.verb_buttons(ui, has, de, act));
            ui.horizontal(|ui| {
                if ui.button("OK").clicked() || enter {
                    *act = Some(Act::Ok);
                }
                if ui.button(tr(de, "Abbrechen", "Cancel")).clicked() {
                    *act = Some(Act::Cancel);
                }
            });
        });
        if !self.msg.is_empty() {
            ui.colored_label(egui::Color32::RED, self.msg.as_str());
        }
    }

    /// The fields of a system type: icon, name (read only), description.
    fn sys_fields(&mut self, ui: &mut egui::Ui, de: bool) {
        ui.horizontal(|ui| {
            ui.label(tr(de, "Symbol:", "Icon:"));
            ui.add(egui::TextEdit::singleline(&mut self.ifile).desired_width(230.0));
            ui.label(tr(de, "Index:", "Index:"));
            ui.add(egui::TextEdit::singleline(&mut self.iidx).desired_width(50.0));
        });
        ui.label(tr(de, "Typname:", "Type name:"));
        let mut name = self.t.id.clone();
        ui.add_enabled(false, egui::TextEdit::singleline(&mut name).desired_width(360.0));
        ui.label(tr(de, "Beschreibung des Typs:", "Description of the type:"));
        ui.add(egui::TextEdit::singleline(&mut self.t.desc).desired_width(360.0));
    }

    /// The name of the selected action with its command and the button for a program.
    fn verb_row(&mut self, ui: &mut egui::Ui, has: bool, de: bool, act: &mut Option<Act>) {
        let name = self.t.verbs.get(self.sel).map(|v| v.name.clone()).unwrap_or_default();
        ui.strong(name);
        if let Some(v) = self.t.verbs.get_mut(self.sel) {
            ui.add(egui::TextEdit::singleline(&mut v.cmd).desired_width(230.0));
        }
        if ui
            .add_enabled(has, egui::Button::new(">>"))
            .on_hover_text(tr(de, "Programm wählen", "Choose a program"))
            .clicked()
        {
            *act = Some(Act::Pick);
        }
        if self.sys {
            let mut dde = self.t.verbs.get(self.sel).is_some_and(|v| v.dde);
            ui.add_enabled(false, egui::Checkbox::new(&mut dde, "DDE"));
        }
    }

    /// The list of the actions; the default one is bold.
    fn verb_list(&mut self, ui: &mut egui::Ui) {
        let rows: Vec<(String, bool)> =
            self.t.verbs.iter().map(|v| (format!("{}  ({})", v.name, v.cmd), v.name == self.t.default)).collect();
        egui::ScrollArea::vertical().id_salt("assoc.verbs").max_height(120.0).auto_shrink([false, false]).show(
            ui,
            |ui| {
                for (i, (text, def)) in rows.iter().enumerate() {
                    let rt = egui::RichText::new(text.as_str());
                    let rt = if *def { rt.strong() } else { rt };
                    if ui.selectable_label(self.sel == i, rt).clicked() {
                        self.sel = i;
                    }
                }
            },
        );
    }

    /// The buttons for the list of the actions.
    fn verb_buttons(&self, ui: &mut egui::Ui, has: bool, de: bool, act: &mut Option<Act>) {
        if ui.button(tr(de, "Neu...", "New...")).clicked() {
            *act = Some(Act::New);
        }
        if ui.add_enabled(has, egui::Button::new(tr(de, "Bearbeiten...", "Edit..."))).clicked() {
            *act = Some(Act::Edit);
        }
        if ui.add_enabled(has, egui::Button::new(tr(de, "Löschen", "Delete"))).clicked() {
            *act = Some(Act::Del);
        }
        if ui.add_enabled(has, egui::Button::new(tr(de, "Standard setzen", "Set default"))).clicked() {
            *act = Some(Act::Default);
        }
    }

    /// Runs the button that was clicked: Some(result) closes the window, None keeps it open.
    fn run_type_act(&mut self, act: Option<Act>, de: bool) -> Option<bool> {
        match act {
            Some(Act::Cancel) => Some(false),
            Some(Act::Ok) => match self.check(de) {
                Ok(()) => Some(true),
                Err(m) => {
                    self.msg = m;
                    None
                }
            },
            Some(Act::New) => {
                self.verb = Some(VerbEdit { at: None, name: String::new(), cmd: String::new(), msg: String::new() });
                None
            }
            Some(Act::Edit) => {
                self.start_verb_edit();
                None
            }
            Some(Act::Del) => {
                self.delete_verb();
                None
            }
            Some(Act::Default) => {
                if let Some(v) = self.t.verbs.get(self.sel) {
                    self.t.default = v.name.clone();
                }
                None
            }
            Some(Act::Pick) => {
                self.pick = Some(spawn_pick(tr(de, "Programm wählen", "Choose a program")));
                None
            }
            _ => None,
        }
    }

    /// Opens the action window for the selected action.
    fn start_verb_edit(&mut self) {
        if let Some(v) = self.t.verbs.get(self.sel) {
            self.verb =
                Some(VerbEdit { at: Some(self.sel), name: v.name.clone(), cmd: v.cmd.clone(), msg: String::new() });
        }
    }

    /// Takes the selected action away; the default is cleared when it was the default.
    fn delete_verb(&mut self) {
        if self.sel < self.t.verbs.len() {
            let v = self.t.verbs.remove(self.sel);
            if self.t.default == v.name {
                self.t.default.clear();
            }
            self.sel = self.sel.min(self.t.verbs.len().saturating_sub(1));
        }
    }

    /// The action window ("Aktion") in front of this one.
    fn action_ui(&mut self, ctx: &egui::Context, de: bool, enter: bool) {
        let Some(mut v) = self.verb.take() else { return };
        let (mut vact, mut pick) = (None, false);
        let closed = form::window(ctx, "assoc.verb", tr(de, "Aktion", "Action"), 360.0, |ui| {
            ui.label(tr(de, "Name der Aktion:", "Action name:"));
            ui.add(egui::TextEdit::singleline(&mut v.name).desired_width(340.0));
            ui.label(tr(de, "Befehl:", "Command:"));
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut v.cmd).desired_width(300.0));
                if ui.button(">>").on_hover_text(tr(de, "Programm wählen", "Choose a program")).clicked() {
                    pick = true;
                }
            });
            if !v.msg.is_empty() {
                ui.colored_label(egui::Color32::RED, v.msg.as_str());
            }
            ui.horizontal(|ui| {
                if ui.button("OK").clicked() || enter {
                    vact = Some(Act::Ok);
                }
                if ui.button(tr(de, "Abbrechen", "Cancel")).clicked() {
                    vact = Some(Act::Cancel);
                }
            });
        });
        if pick {
            self.pick = Some(spawn_pick(tr(de, "Programm wählen", "Choose a program")));
        }
        match vact {
            Some(Act::Ok) => self.verb = self.apply_verb(v, de),
            Some(_) => {}
            None if closed => {}
            None => self.verb = Some(v),
        }
    }

    /// Puts an action into the entry. Returns the action window again when its input is wrong.
    fn apply_verb(&mut self, v: VerbEdit, de: bool) -> Option<VerbEdit> {
        let name = v.name.trim().to_string();
        let cmd = v.cmd.trim().to_string();
        let dup = self.t.verbs.iter().enumerate().any(|(i, x)| Some(i) != v.at && x.name.eq_ignore_ascii_case(&name));
        let bad = if !name_ok(&name, 64) {
            Some(tr(
                de,
                "Der Name ist leer oder enthält \\ oder Steuerzeichen.",
                "The name is empty or contains \\ or control characters.",
            ))
        } else if dup {
            Some(tr(de, "Diese Aktion gibt es schon.", "This action exists already."))
        } else if !cmd_ok(&cmd) {
            Some(tr(de, "Der Befehl fehlt oder ist ungültig.", "The command is missing or invalid."))
        } else {
            None
        };
        if let Some(m) = bad {
            return Some(VerbEdit { at: v.at, name: v.name, cmd: v.cmd, msg: m.to_string() });
        }
        match v.at {
            Some(i) => {
                if let Some(x) = self.t.verbs.get_mut(i) {
                    let old = std::mem::replace(&mut x.name, name.clone());
                    x.cmd = cmd;
                    if self.t.default == old {
                        self.t.default = name;
                    }
                    self.sel = i;
                }
            }
            None => {
                self.t.verbs.push(Verb { name: name.clone(), cmd, dde: false });
                self.sel = self.t.verbs.len() - 1;
                if self.t.default.is_empty() {
                    self.t.default = name;
                }
            }
        }
        None
    }

    /// What is checked before the entry is kept: the description and icon, or the pattern and at least one action.
    fn check(&mut self, de: bool) -> Result<(), String> {
        // the inline command field edits an action in place, so every action is checked here
        if self.t.verbs.iter().any(|v| !name_ok(&v.name, 64) || !cmd_ok(&v.cmd)) {
            return Err(tr(
                de,
                "Eine Aktion hat keinen gültigen Namen oder Befehl.",
                "An action has no valid name or command.",
            )
            .to_string());
        }
        if self.sys {
            let (file, idx) = (self.ifile.trim(), self.iidx.trim());
            if !text_ok(&self.t.desc, 260) || !text_ok(file, 260) || !text_ok(idx, 20) {
                return Err(tr(
                    de,
                    "Die Beschreibung oder das Symbol enthält Steuerzeichen oder ist zu lang.",
                    "The description or the icon contains control characters or is too long.",
                )
                .to_string());
            }
            self.t.icon = match (file.is_empty(), idx.is_empty()) {
                (true, _) => String::new(),
                (false, true) => file.to_string(),
                (false, false) => format!("{file},{idx}"),
            };
        } else {
            if !pattern_ok(&self.t.id) {
                return Err(tr(
                    de,
                    "Das Muster ist leer, enthält \\ oder / oder ist keine gültige RegEx.",
                    "The pattern is empty, contains \\ or /, or is not a valid regular expression.",
                )
                .to_string());
            }
            self.t.id = self.t.id.trim().to_string();
            if self.t.verbs.is_empty() {
                return Err(tr(de, "Mindestens eine Aktion ist nötig.", "At least one action is needed.").to_string());
            }
        }
        Ok(())
    }
}

// ----- "Eigene Dateizuordnungen": the program's own list -----

/// The window "Eigene Dateizuordnungen": the entries of the program's own list, in order.
pub struct Internal {
    rows: Vec<FType>,
    sel: usize,
    all: bool,
    /// "Dateityp bearbeiten" of the entry at this index; the flag says it was just added
    edit: Option<(TypeEdit, usize, bool)>,
    /// "Dateiart angeben": the pattern typed and the message
    add: Option<(String, String)>,
}

impl Internal {
    pub fn new(set: &conf::Settings) -> Internal {
        Internal { rows: rows_of(set), sel: 0, all: set.free(ALL) == "1", edit: None, add: None }
    }

    /// The windows in front of the list, one at a time: the pattern, then the entry.
    fn sub_ui(&mut self, app: &mut App, ctx: &egui::Context, enter: bool) {
        if let Some((text, msg)) = self.add.take() {
            self.add_ui(app, ctx, enter, text, msg);
        } else {
            self.edit_ui(app, ctx, enter);
        }
    }

    /// The window "Dateiart angeben": the pattern of a new entry.
    fn add_ui(&mut self, app: &mut App, ctx: &egui::Context, enter: bool, mut text: String, mut msg: String) {
        let de = app.de;
        let hist = form::history(&app.set, "assoc.pat");
        let (mut ok, mut cancel) = (false, false);
        let closed = form::window(ctx, "assoc.add", tr(de, "Dateiart angeben", "File type"), 380.0, |ui| {
            ui.label(tr(
                de,
                "Dateiart angeben, z.B. *.txt, oder RegEx mit '<' am Anfang:",
                "File type, e.g. *.txt, or a regular expression starting with '<':",
            ));
            form::field(ui, "assoc.pat", &mut text, &hist, 360.0);
            if !msg.is_empty() {
                ui.colored_label(egui::Color32::RED, msg.as_str());
            }
            ui.horizontal(|ui| {
                ok = ui.button("OK").clicked() || enter;
                cancel = ui.button(tr(de, "Abbrechen", "Cancel")).clicked();
            });
        });
        if cancel || closed {
            return;
        }
        if !ok {
            self.add = Some((text, msg));
            return;
        }
        let pat = text.trim().to_string();
        if pattern_ok(&pat) {
            form::remember(&mut app.set, "assoc.pat", &pat);
            self.add_entry(pat);
        } else {
            msg = tr(
                de,
                "Das Muster ist leer, enthält \\ oder / oder ist keine gültige RegEx.",
                "The pattern is empty, contains \\ or /, or is not a valid regular expression.",
            )
            .to_string();
            self.add = Some((text, msg));
        }
    }

    /// Appends an entry for `pat` and opens its window.
    fn add_entry(&mut self, pat: String) {
        self.rows.push(FType { id: pat, ..Default::default() });
        let at = self.rows.len() - 1;
        self.sel = at;
        self.edit = Some((TypeEdit::new(self.rows[at].clone(), false), at, true));
    }

    /// The window "Dateityp bearbeiten" of an entry: OK writes it, a cancelled new entry is removed.
    fn edit_ui(&mut self, app: &mut App, ctx: &egui::Context, enter: bool) {
        let de = app.de;
        if let Some((mut e, at, new)) = self.edit.take() {
            match e.show(ctx, de, enter) {
                None => self.edit = Some((e, at, new)),
                Some(true) => {
                    if let Some(x) = self.rows.get_mut(at) {
                        *x = e.t;
                    }
                }
                Some(false) => {
                    if new && at < self.rows.len() {
                        self.rows.remove(at);
                        self.sel = self.sel.min(self.rows.len().saturating_sub(1));
                    }
                }
            }
        }
    }

    /// Opens the window of the selected entry.
    fn start_edit(&mut self) {
        if let Some(t) = self.rows.get(self.sel) {
            self.edit = Some((TypeEdit::new(t.clone(), false), self.sel, false));
        }
    }

    /// Takes the selected entry away.
    fn delete_row(&mut self) {
        if self.sel < self.rows.len() {
            self.rows.remove(self.sel);
            self.sel = self.sel.min(self.rows.len().saturating_sub(1));
        }
    }

    /// Writes the list to the settings.
    fn save(&self, app: &mut App) {
        app.set.set_recs("assoc", &self.rows.iter().map(rec_of).collect::<Vec<_>>());
        app.set.set_free(ALL, if self.all { "1" } else { "" });
        app.save_conf();
    }

    /// Keys of the list: Ctrl+Up/Down move the selected entry, Space edits it unless a text field has the keys.
    fn read_keys(&mut self, ctx: &egui::Context, sub: bool) -> Option<Act> {
        // Space edits unless a text field has the keys (a focused button does not take it away)
        let focus = ctx.egui_wants_keyboard_input();
        let (up, down, space) = ctx.input(|i| {
            (
                i.modifiers.ctrl && i.key_pressed(egui::Key::ArrowUp),
                i.modifiers.ctrl && i.key_pressed(egui::Key::ArrowDown),
                i.key_pressed(egui::Key::Space),
            )
        });
        if sub {
            return None;
        }
        // the order is the order the entries are tried in: Ctrl+Up/Down move the entry
        if up && self.sel > 0 {
            self.rows.swap(self.sel, self.sel - 1);
            self.sel -= 1;
        }
        if down && self.sel + 1 < self.rows.len() {
            self.rows.swap(self.sel, self.sel + 1);
            self.sel += 1;
        }
        (space && !focus).then_some(Act::Edit)
    }

    /// The body of the window; read only while a window in front of it is open.
    fn window_ui(&mut self, ui: &mut egui::Ui, rows: &[String], sub: bool, de: bool, act: &mut Option<Act>) {
        ui.add_enabled_ui(!sub, |ui| {
            ui.label(tr(
                de,
                "Dateitypen (sortieren mit Strg+Pfeil auf/ab, ändern mit <Leertaste>):",
                "File types (sort with Ctrl+Up/Down, change with <Space>):",
            ));
            ui.horizontal_top(|ui| {
                self.list_box(ui, rows);
                self.side_buttons(ui, de, act);
            });
            ui.checkbox(
                &mut self.all,
                tr(
                    de,
                    "Befehle aller zutreffenden Dateitypen anbieten",
                    "Offer the commands of all file types that match",
                ),
            );
        });
    }

    /// The list of the entries in a box of fixed size.
    fn list_box(&mut self, ui: &mut egui::Ui, rows: &[String]) {
        let h = ui.text_style_height(&egui::TextStyle::Body);
        ui.allocate_ui_with_layout(egui::vec2(355.0, 260.0), egui::Layout::top_down(egui::Align::LEFT), |ui| {
            egui::ScrollArea::vertical().id_salt("assoc.rules").auto_shrink([false, false]).show_rows(
                ui,
                h,
                rows.len(),
                |ui, range| {
                    for i in range {
                        if ui.add(egui::Button::selectable(self.sel == i, rows[i].as_str()).truncate()).clicked() {
                            self.sel = i;
                        }
                    }
                },
            );
        });
    }

    /// The buttons beside the list; a click sets `act`.
    fn side_buttons(&self, ui: &mut egui::Ui, de: bool, act: &mut Option<Act>) {
        ui.vertical(|ui| {
            let has = !self.rows.is_empty();
            if ui.button(tr(de, "Hinzufügen..", "Add..")).clicked() {
                *act = Some(Act::Add);
            }
            if ui.add_enabled(has, egui::Button::new(tr(de, "Bearbeiten..", "Edit.."))).clicked() {
                *act = Some(Act::Edit);
            }
            if ui.add_enabled(has, egui::Button::new(tr(de, "Löschen", "Delete"))).clicked() {
                *act = Some(Act::Del);
            }
            ui.add_space(24.0);
            if ui.button("OK").clicked() {
                *act = Some(Act::Ok);
            }
            if ui.button(tr(de, "Abbrechen", "Cancel")).clicked() {
                *act = Some(Act::Cancel);
            }
        });
    }

    /// Runs the button that was clicked; false when the window closes.
    fn run_act(&mut self, app: &mut App, act: Option<Act>) -> bool {
        match act {
            Some(Act::Cancel) => false,
            Some(Act::Ok) => {
                self.save(app);
                false
            }
            Some(Act::Add) => {
                self.add = Some((String::new(), String::new()));
                true
            }
            Some(Act::Edit) => {
                self.start_edit();
                true
            }
            Some(Act::Del) => {
                self.delete_row();
                true
            }
            _ => true,
        }
    }
}

impl Tool for Internal {
    fn show(&mut self, app: &mut App, ctx: &egui::Context, enter: bool) -> bool {
        let de = app.de;
        let sub = self.edit.is_some() || self.add.is_some();
        let mut act = self.read_keys(ctx, sub);
        let rows: Vec<String> = self.rows.iter().map(type_label).collect();
        let closed = form::window(
            ctx,
            "assoc.internal",
            tr(de, "Eigene Dateizuordnungen", "File associations of your own"),
            490.0,
            |ui| {
                self.window_ui(ui, &rows, sub, de, &mut act);
            },
        );
        if sub {
            self.sub_ui(app, ctx, enter);
            return true;
        }
        if closed {
            return false;
        }
        if enter && act.is_none() {
            act = Some(Act::Ok);
        }
        self.run_act(app, act)
    }
}

// ----- the store of Windows: the per-user classes are written, the classes root is read as well -----

/// The registry: reads the per-user classes first and the classes root after; writes only the per-user classes.
#[cfg(windows)]
struct Reg;

/// A registry value read from the per-user classes, else from the classes root ("" when neither has it).
#[cfg(windows)]
fn reg_read(path: &str, name: &str) -> String {
    sys::reg_value(true, path, name)
        .filter(|s| !s.is_empty())
        .or_else(|| sys::reg_value(false, path, name))
        .unwrap_or_default()
}

/// The file type `id` with its actions: the default action and the commands of both places.
#[cfg(windows)]
fn read_type(id: &str) -> FType {
    let shell = format!("{id}\\shell");
    let mut names = sys::reg_names(true, &shell);
    names.extend(sys::reg_names(false, &shell));
    names.sort();
    names.dedup();
    let verbs = names
        .into_iter()
        .map(|n| {
            let vp = format!("{shell}\\{n}");
            let dde = sys::reg_names(true, &vp).into_iter().chain(sys::reg_names(false, &vp)).any(|s| s == "ddeexec");
            Verb { cmd: reg_read(&format!("{vp}\\command"), ""), name: n, dde }
        })
        .collect();
    FType {
        id: id.to_string(),
        desc: reg_read(id, ""),
        icon: reg_read(&format!("{id}\\DefaultIcon"), ""),
        default: reg_read(&shell, ""),
        verbs,
    }
}

#[cfg(windows)]
impl Store for Reg {
    fn load(&self) -> io::Result<Snapshot> {
        let (mut ids, mut exts) = (BTreeSet::new(), BTreeSet::new());
        for n in sys::reg_names(true, "").into_iter().chain(sys::reg_names(false, "")) {
            if n.starts_with('.') {
                exts.insert(n);
            } else if !n.is_empty() {
                ids.insert(n);
            }
        }
        let exts = exts.into_iter().map(|e| {
            let id = reg_read(&e, "");
            (e, id)
        });
        // ponytail: every class name is read, the classes root has thousands; a cache of the names would help
        let types =
            ids.into_iter().map(|id| read_type(&id)).filter(|t| !t.desc.is_empty() || !t.verbs.is_empty()).collect();
        Ok(Snapshot { exts: exts.collect(), types })
    }

    fn link(&mut self, ext: &str, id: &str) -> io::Result<()> {
        sys::reg_set(ext, "", id)?;
        sys::assoc_changed();
        Ok(())
    }

    fn unlink(&mut self, ext: &str) -> io::Result<()> {
        // only the default value: the other values under the extension (OpenWithProgids etc.) stay
        // ponytail: "(keine)" does not hide a system default in HKEY_CLASSES_ROOT; the user has no key to delete there
        sys::reg_unset(ext, "")?;
        sys::assoc_changed();
        Ok(())
    }

    fn save_type(&mut self, t: &FType) -> io::Result<()> {
        if !name_ok(&t.id, 255) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        // only what differs from what is stored now is written; the system's own values are never copied
        let old = read_type(&t.id);
        if t.desc != old.desc {
            sys::reg_set(&t.id, "", &t.desc)?;
        }
        if !t.icon.is_empty() && t.icon != old.icon {
            sys::reg_set(&format!("{}\\DefaultIcon", t.id), "", &t.icon)?;
        }
        let shell = format!("{}\\shell", t.id);
        for v in &t.verbs {
            if !old.verbs.iter().any(|o| o.name == v.name && o.cmd == v.cmd) {
                sys::reg_set(&format!("{shell}\\{}\\command", v.name), "", &v.cmd)?;
            }
        }
        // only the actions this user defined can go; the ones of the system stay
        for n in sys::reg_names(true, &shell) {
            if !t.verbs.iter().any(|v| v.name == n) {
                sys::reg_remove(&format!("{shell}\\{n}"))?;
            }
        }
        if t.default != old.default {
            if t.default.is_empty() {
                sys::reg_unset(&shell, "")?;
            } else {
                sys::reg_set(&shell, "", &t.default)?;
            }
        }
        sys::assoc_changed();
        Ok(())
    }

    fn new_type(&mut self, program: &Path) -> io::Result<FType> {
        let stem: String = program
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .chars()
            .filter(|c| c.is_alphanumeric() || *c == '-' || *c == '_')
            .take(40)
            .collect();
        let stem = if stem.is_empty() { "Programm".to_string() } else { stem };
        let mut id = format!("{stem}.file");
        for n in 2.. {
            if !sys::reg_has(true, &id) && !sys::reg_has(false, &id) {
                break;
            }
            id = format!("{stem}.file{n}");
        }
        let cmd = format!("\"{}\" \"%1\"", program.display());
        let t = FType {
            id,
            desc: stem,
            icon: String::new(),
            default: "open".into(),
            verbs: vec![Verb { name: "open".into(), cmd, dde: false }],
        };
        self.save_type(&t)?;
        Ok(t)
    }
}

// ----- the store of Linux: the desktop entries are the types, xdg-mime sets and reads the defaults -----

/// The extension and MIME type of the shared MIME database; the user's own file wins.
#[cfg(target_os = "linux")]
fn xdg_globs() -> Vec<(String, String)> {
    let home = std::env::var("HOME").unwrap_or_default();
    let mut map: BTreeMap<String, String> = BTreeMap::new();
    for f in [format!("{home}/.local/share/mime/globs2"), "/usr/share/mime/globs2".to_string()] {
        for line in std::fs::read_to_string(f).unwrap_or_default().lines() {
            let mut p = line.splitn(3, ':');
            let (Some(_weight), Some(mime), Some(glob)) = (p.next(), p.next(), p.next()) else {
                continue;
            };
            if let Some(e) = glob.strip_prefix("*.") {
                if !e.contains(['*', '?', '[']) {
                    map.entry(format!(".{}", e.to_lowercase())).or_insert_with(|| mime.to_string());
                }
            }
        }
    }
    map.into_iter().collect()
}

/// The desktop entry that opens a MIME type ("" = none).
#[cfg(target_os = "linux")]
fn xdg_query(mime: &str) -> String {
    std::process::Command::new("xdg-mime")
        .args(["query", "default", mime])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default()
}

/// The applications of the usual folders: one type per desktop entry, opened with its Exec line.
#[cfg(target_os = "linux")]
fn desktop_types() -> Vec<FType> {
    let home = std::env::var("HOME").unwrap_or_default();
    let dirs = [
        format!("{home}/.local/share/applications"),
        "/usr/local/share/applications".into(),
        "/usr/share/applications".into(),
        "/var/lib/flatpak/exports/share/applications".into(),
    ];
    let mut seen: BTreeMap<String, FType> = BTreeMap::new();
    for d in dirs {
        for f in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let name = f.file_name().to_string_lossy().into_owned();
            if !name.ends_with(".desktop") || seen.contains_key(&name) {
                continue;
            }
            let e = read_entry(&std::fs::read_to_string(f.path()).unwrap_or_default());
            if !e.hidden && !e.exec.is_empty() {
                let verbs = vec![Verb { name: "open".into(), cmd: e.exec, dde: false }];
                seen.insert(
                    name.clone(),
                    FType { id: name, desc: e.desc, icon: String::new(), default: "open".into(), verbs },
                );
            }
        }
    }
    let mut v: Vec<FType> = seen.into_values().collect();
    v.sort_by_key(|t| t.desc.to_lowercase());
    v
}

/// The keys of the `[Desktop Entry]` group that the types need.
#[cfg(target_os = "linux")]
#[derive(Default)]
struct DesktopEntry {
    desc: String,
    exec: String,
    hidden: bool,
}

/// Reads the keys of a desktop file; the last one of a key wins.
#[cfg(target_os = "linux")]
fn read_entry(text: &str) -> DesktopEntry {
    let mut e = DesktopEntry::default();
    let mut in_entry = false;
    for line in text.lines() {
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
        } else if in_entry {
            entry_key(&mut e, line);
        }
    }
    e
}

/// Takes one line of the `[Desktop Entry]` group into `e`.
#[cfg(target_os = "linux")]
fn entry_key(e: &mut DesktopEntry, line: &str) {
    if let Some(v) = line.strip_prefix("Name=") {
        e.desc = v.to_string();
    } else if let Some(v) = line.strip_prefix("Exec=") {
        e.exec = v.to_string();
    } else if line == "Hidden=true" {
        e.hidden = true;
    }
}

/// Linux: the defaults are set with `xdg-mime default`; the types of the system are only listed.
#[cfg(target_os = "linux")]
struct Xdg;

#[cfg(target_os = "linux")]
impl Store for Xdg {
    fn load(&self) -> io::Result<Snapshot> {
        // one query per MIME type, not per extension: many extensions share their type
        let mut by_mime: BTreeMap<String, String> = BTreeMap::new();
        let exts = xdg_globs().into_iter().map(|(e, mime)| {
            let id = by_mime.entry(mime).or_insert_with_key(|m| xdg_query(m)).clone();
            (e, id)
        });
        Ok(Snapshot { exts: exts.collect(), types: desktop_types() })
    }

    fn link(&mut self, ext: &str, id: &str) -> io::Result<()> {
        let mime = xdg_globs()
            .into_iter()
            .find(|(e, _)| e == ext)
            .map(|(_, m)| m)
            .ok_or_else(|| io::Error::other("unknown file type"))?;
        if std::process::Command::new("xdg-mime").args(["default", id, &mime]).status()?.success() {
            Ok(())
        } else {
            Err(io::Error::other("xdg-mime failed"))
        }
    }

    fn unlink(&mut self, _ext: &str) -> io::Result<()> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "not available on this system"))
    }

    fn save_type(&mut self, _t: &FType) -> io::Result<()> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "not available on this system"))
    }

    fn new_type(&mut self, _program: &Path) -> io::Result<FType> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "not available on this system"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::e2e::*;
    use crate::*;
    use egui::accesskit::{Action, NodeId};
    use egui::{Key, Role};
    use std::sync::{Arc, Mutex};

    /// The store of the tests: the types and their changes are kept in memory and logged.
    #[derive(Clone, Default)]
    struct Mem(Arc<Mutex<MemState>>);

    #[derive(Default)]
    struct MemState {
        snap: Snapshot,
        log: Vec<String>,
        pick: Option<PathBuf>,
    }

    impl Mem {
        fn new(exts: &[(&str, &str)], types: Vec<FType>) -> Mem {
            let exts = exts.iter().map(|(e, t)| (e.to_string(), t.to_string())).collect();
            Mem(Arc::new(Mutex::new(MemState { snap: Snapshot { exts, types }, ..Default::default() })))
        }
        fn log(&self) -> Vec<String> {
            self.0.lock().unwrap().log.clone()
        }
        fn types(&self) -> Vec<FType> {
            self.0.lock().unwrap().snap.types.clone()
        }
    }

    impl Store for Mem {
        fn load(&self) -> io::Result<Snapshot> {
            Ok(self.0.lock().unwrap().snap.clone())
        }
        fn link(&mut self, ext: &str, id: &str) -> io::Result<()> {
            let mut s = self.0.lock().unwrap();
            s.log.push(format!("link {ext} {id}"));
            match s.snap.exts.iter_mut().find(|e| e.0 == ext) {
                Some(e) => e.1 = id.into(),
                None => s.snap.exts.push((ext.into(), id.into())),
            }
            Ok(())
        }
        fn unlink(&mut self, ext: &str) -> io::Result<()> {
            let mut s = self.0.lock().unwrap();
            s.log.push(format!("unlink {ext}"));
            if let Some(e) = s.snap.exts.iter_mut().find(|e| e.0 == ext) {
                e.1.clear();
            }
            Ok(())
        }
        fn save_type(&mut self, t: &FType) -> io::Result<()> {
            let mut s = self.0.lock().unwrap();
            s.log.push(format!("type {}", t.id));
            match s.snap.types.iter_mut().find(|x| x.id == t.id) {
                Some(x) => *x = t.clone(),
                None => s.snap.types.push(t.clone()),
            }
            Ok(())
        }
        fn new_type(&mut self, program: &Path) -> io::Result<FType> {
            self.0.lock().unwrap().log.push("new".into());
            Ok(FType { id: "new.file".into(), desc: program.display().to_string(), ..Default::default() })
        }
        fn pick(&self, _title: &str) -> Pick {
            let (tx, rx) = mpsc::channel();
            let _ = tx.send(Ok(self.0.lock().unwrap().pick.clone()));
            rx
        }
    }

    fn ft(id: &str, desc: &str, cmd: &str) -> FType {
        FType {
            id: id.into(),
            desc: desc.into(),
            default: "open".into(),
            verbs: vec![Verb { name: "open".into(), cmd: cmd.into(), dde: false }],
            ..Default::default()
        }
    }

    fn cmd(r: &mut Rig, line: &str) {
        r.app.command(line);
        r.settle();
    }

    /// Frames until the window has read the types (or failed to).
    fn loaded(r: &mut Rig) {
        for _ in 0..3000 {
            r.run(vec![], NONE);
            if form::state::<Assoc>(&mut r.app.dlg).is_some_and(|a| a.snap.is_some() || !a.msg.is_empty()) {
                r.settle();
                return;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        panic!("the file types were not read");
    }

    /// Presses the enabled button with this label. A window behind the one in front is read only,
    /// so its buttons are not found.
    fn press(r: &mut Rig, label: &str) {
        r.click(Role::Button, label, 0);
    }

    /// Clicks the list row with this text (whatever role the row has).
    fn row(r: &mut Rig, text: &str) {
        let id: NodeId = r
            .nodes
            .iter()
            .find(|(_, n)| !n.is_disabled() && n.label() == Some(text))
            .map(|(id, _)| *id)
            .unwrap_or_else(|| panic!("no row {text:?}"));
        r.act(id, Action::Click, None);
    }

    fn started() -> Vec<String> {
        STARTED.with(|s| s.borrow().clone())
    }

    /// Replaces the program's own list in the settings (the window reads it from there).
    fn set_rows(r: &mut Rig, rows: &[(&str, &str, &str)]) {
        let recs: Vec<Vec<String>> =
            rows.iter().map(|(p, v, c)| vec![p.to_string(), v.to_string(), v.to_string(), c.to_string()]).collect();
        r.app.set.set_recs("assoc", &recs);
    }

    #[test]
    fn typed_names_are_checked() {
        assert_eq!(clean_ext("TXT").as_deref(), Some(".txt"));
        assert_eq!(clean_ext(" .tar ").as_deref(), Some(".tar"));
        for bad in ["", ".", "a/b", "a b", "x*", "a\\b"] {
            assert_eq!(clean_ext(bad), None, "{bad:?}");
        }
        assert!(name_ok("open", 64) && !name_ok("a\\b", 64) && !name_ok("..", 64) && !name_ok("a\nb", 64));
        assert!(
            pattern_ok("*.txt")
                && pattern_ok("<\\.tx?t$")
                && !pattern_ok("<(")
                && !pattern_ok("a\\b")
                && !pattern_ok("")
        );
    }

    #[test]
    fn expand_puts_the_file_in_quotes() {
        let f = Path::new("C:/a b/x.txt");
        let q = "\"C:/a b/x.txt\"";
        assert_eq!(expand("prog \"%1\"", f), format!("prog {q}"));
        assert_eq!(expand("prog /open %L", f), format!("prog /open {q}"));
        assert_eq!(expand("prog", f), format!("prog {q}"));
    }

    #[test]
    fn enter_starts_the_first_matching_entry() {
        let mut r = Rig::plain("assoc_enter", &[("a.txt", "x"), ("a.log", "y")]);
        set_rows(&mut r, &[("*.txt", "open", "editor %1"), ("*.*", "open", "viewer %1")]);
        STARTED.with(|s| s.borrow_mut().clear());
        let (txt, log) = (r.p("a.txt"), r.p("a.log"));
        r.on("a.txt");
        r.key(Key::Enter, NONE);
        r.on("a.log");
        r.key(Key::Enter, NONE);
        assert_eq!(started(), vec![format!("editor \"{}\"", txt.display()), format!("viewer \"{}\"", log.display())]);
        assert!(r.calm());
    }

    #[test]
    fn open_with_offers_the_actions_of_all_matches_when_asked() {
        let mut r = Rig::plain("assoc_with", &[("a.txt", "x")]);
        set_rows(&mut r, &[("*.txt", "open", "editor %1"), ("a*", "print", "printer %1")]);
        let dir = r.dir(0);
        assert!(open_with(&mut r.app, &dir, "a.txt"));
        match &r.app.dlg {
            Dlg::Choice { options, .. } => assert_eq!(options.len(), 2, "first match only, and the system's entry"),
            _ => panic!("no choice"),
        }
        r.app.dlg = Dlg::None;
        r.app.set.set_free(ALL, "1");
        assert!(open_with(&mut r.app, &dir, "a.txt"));
        match &r.app.dlg {
            Dlg::Choice { options, .. } => assert_eq!(options.len(), 3),
            _ => panic!("no choice"),
        }
    }

    #[test]
    fn system_window_links_the_chosen_type() {
        let m = Mem::new(
            &[(".txt", "txtfile")],
            vec![ft("txtfile", "Textdatei", "notepad \"%1\""), ft("other", "Anderes", "other \"%1\"")],
        );
        let mut r = Rig::plain("assoc_link", &[("a.txt", "x")]);
        r.app.tool(Assoc::new(Box::new(m.clone()), "txt"));
        loaded(&mut r);
        assert_eq!(form::state::<Assoc>(&mut r.app.dlg).unwrap().sel, "txtfile");
        r.fill(0, "log");
        row(&mut r, "Anderes (other \"%1\")");
        press(&mut r, "OK");
        assert_eq!(m.log(), vec!["link .log other".to_string()]);
        assert!(r.calm());
    }

    #[test]
    fn system_window_takes_the_type_away_with_delete() {
        let m = Mem::new(&[(".txt", "txtfile")], vec![ft("txtfile", "Textdatei", "notepad \"%1\"")]);
        let mut r = Rig::plain("assoc_unlink", &[("a.txt", "x")]);
        r.app.tool(Assoc::new(Box::new(m.clone()), ".txt"));
        loaded(&mut r);
        press(&mut r, "Löschen");
        press(&mut r, "OK");
        assert_eq!(m.log(), vec!["unlink .txt".to_string()]);
    }

    #[test]
    fn type_editor_writes_the_new_action() {
        let m = Mem::new(&[(".txt", "txtfile")], vec![ft("txtfile", "Textdatei", "notepad \"%1\"")]);
        let mut r = Rig::plain("assoc_type", &[("a.txt", "x")]);
        r.app.tool(Assoc::new(Box::new(m.clone()), ".txt"));
        loaded(&mut r);
        press(&mut r, "Typ bearbeiten...");
        press(&mut r, "Neu...");
        r.fill(0, "print");
        r.fill(1, "notepad /p \"%1\"");
        press(&mut r, "OK");
        press(&mut r, "OK");
        let t = m.types().into_iter().find(|t| t.id == "txtfile").unwrap();
        assert!(t.verbs.iter().any(|v| v.name == "print" && v.cmd == "notepad /p \"%1\""), "{:?}", t.verbs);
        assert_eq!(m.log(), vec!["type txtfile".to_string()]);
    }

    #[test]
    fn internal_window_adds_an_entry_and_opens_with_it() {
        let mut r = Rig::plain("assoc_internal", &[("a.md", "x")]);
        cmd(&mut r, "cm_InternalAssociate");
        press(&mut r, "Hinzufügen..");
        r.fill(0, "*.md");
        press(&mut r, "OK");
        press(&mut r, "Neu...");
        r.fill(0, "open");
        r.fill(1, "write \"%1\"");
        press(&mut r, "OK");
        press(&mut r, "OK");
        press(&mut r, "OK");
        assert!(r.calm());
        let rows = rows_of(&r.app.set);
        assert_eq!(rows.len(), 1);
        assert_eq!((rows[0].id.as_str(), rows[0].verbs[0].cmd.as_str()), ("*.md", "write \"%1\""));
        STARTED.with(|s| s.borrow_mut().clear());
        r.on("a.md");
        r.key(Key::Enter, NONE);
        assert_eq!(started(), vec![format!("write \"{}\"", r.p("a.md").display())]);
    }

    #[test]
    fn an_entry_without_default_reads_back_intact() {
        let mut r = Rig::plain("assoc_nodefault", &[("a.md", "x")]);
        r.app.set.set_recs(
            "assoc",
            &[vec!["*.md".to_string(), String::new(), "open".to_string(), "write \"%1\"".to_string()]],
        );
        let rows = rows_of(&r.app.set);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].default, "");
        assert_eq!((rows[0].verbs[0].name.as_str(), rows[0].verbs[0].cmd.as_str()), ("open", "write \"%1\""));
    }

    #[test]
    fn keys_reorder_and_edit_the_entries() {
        let mut r = Rig::plain("assoc_keys", &[("a.md", "x")]);
        set_rows(&mut r, &[("*.md", "open", "one %1"), ("*.txt", "open", "two %1")]);
        cmd(&mut r, "cm_InternalAssociate");
        row(&mut r, "*.txt (two %1)");
        r.key(Key::ArrowUp, CTRL);
        assert_eq!(form::state::<Internal>(&mut r.app.dlg).unwrap().rows[0].id, "*.txt");
        r.key(Key::Space, NONE);
        assert!(form::state::<Internal>(&mut r.app.dlg).unwrap().edit.is_some());
    }

    #[test]
    fn an_action_needs_a_command() {
        let mut e = TypeEdit::new(ft("txtfile", "Textdatei", ""), true);
        assert!(e.check(false).is_err());
        e.t.verbs[0].cmd = "notepad \"%1\"".into();
        assert!(e.check(false).is_ok());
    }

    #[test]
    fn real_store_lists_without_writing() {
        // read-only: the registry is read on this thread and nothing is written. The window is not
        // opened here: its load would run on in the background and slow the tests that follow.
        if cfg!(windows) {
            let snap = real_store().expect("a store").load().expect("the classes root");
            assert!(!snap.types.is_empty());
        }
    }
}
