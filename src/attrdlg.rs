//! The windows around single files: attributes, comment, new folder, new file, split, combine, encode, decode, checksums.
#[cfg(all(unix, not(target_os = "macos")))]
use super::rights;
use super::{
    admin, codec, egui, extra, form, fsops, mech, more, newnames, preselect, props, sys, tools, tr, App, Dlg, Out,
    Path, PathBuf,
};
use std::{fs, io};

/// The "±" button: keeps the text in the drop-down of the field `name`, or takes it out when it is there.
fn toggle_entry(app: &mut App, name: &str, text: &str) {
    let v = text.trim().replace(['\t', '\n', '\r'], " ");
    if v.is_empty() {
        return;
    }
    let mut list = form::history(&app.set, name);
    match list.iter().position(|x| *x == v) {
        Some(i) => {
            list.remove(i);
        }
        None => {
            list.insert(0, v);
            list.truncate(form::HISTORY);
        }
    }
    // the same key as form::remember writes
    app.set.set_free(&format!("hist.{name}"), &list.join("\t"));
    app.save_conf();
}

/// The name a window starts with: the file or folder under the cursor, a file without its extension.
fn cursor_stem(app: &App) -> String {
    let a = app.active;
    match app.panels[a].cur().filter(|e| e.name != "..") {
        Some(e) if !e.is_dir => mech::split_name(&e.name).0.to_string(),
        Some(e) => e.name.clone(),
        None => String::new(),
    }
}

/// True for one step of a path: a name the system accepts, not "." or "..". Windows refuses more characters than Linux.
pub fn ok_step(s: &str) -> bool {
    if s == "." || s == ".." {
        return false;
    }
    if cfg!(windows) {
        !s.contains(|c: char| c.is_control() || ":*?\"<>|".contains(c))
    } else {
        !s.contains('\0')
    }
}

/// The names of a text, split at "|". On Linux a name may hold that sign: it is written "\|" there. "\" is a
/// letter like others on Linux, so only those right in front of a "|" count, and two of them stand for one.
pub fn split_bar(spec: &str) -> Vec<String> {
    if cfg!(windows) {
        return spec.split('|').map(String::from).collect();
    }
    let (mut out, mut cur, mut slashes) = (Vec::new(), String::new(), 0);
    for c in spec.chars() {
        match c {
            '\\' => {
                slashes += 1;
                continue;
            }
            '|' => {
                cur += &"\\".repeat(slashes / 2);
                match slashes % 2 {
                    0 => out.push(std::mem::take(&mut cur)),
                    _ => cur.push('|'),
                }
            }
            c => {
                cur += &"\\".repeat(slashes);
                cur.push(c);
            }
        }
        slashes = 0;
    }
    out.push(cur + &"\\".repeat(slashes));
    out
}

/// The reverse of `split_bar`.
pub fn join_names(v: &[String]) -> String {
    if cfg!(windows) {
        return v.join("|");
    }
    let mut out = String::new();
    for (i, name) in v.iter().enumerate() {
        let mut slashes = 0;
        for c in name.chars() {
            if c == '|' {
                out += &"\\".repeat(slashes + 1);
            }
            slashes = if c == '\\' { slashes + 1 } else { 0 };
            out.push(c);
        }
        if i + 1 < v.len() {
            out += &"\\".repeat(slashes);
            out.push('|');
        }
    }
    out
}

/// The folder steps of each name in "a\b|c/d": None when a name is empty or has a step that is not allowed.
/// On Linux "\" is a letter like others.
fn folder_steps(spec: &str) -> Option<Vec<Vec<String>>> {
    split_bar(spec)
        .iter()
        .map(|p| {
            let steps: Vec<String> =
                p.split(std::path::is_separator).map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect();
            (!steps.is_empty() && steps.iter().all(|s| ok_step(s))).then_some(steps)
        })
        .collect()
}

/// What is under the field of new names: the text it was worked out for, the names in short, and what the
/// clipboard held then, so that the names made are the ones shown.
#[derive(Default)]
struct Seen {
    text: String,
    line: String,
    clip: String,
}

/// The names a text for new ones stands for (see newnames.rs), or None when it is none. `many`: a "|" in it parts
/// names, so the name under the cursor is written as `join_names` does.
pub fn new_names(app: &App, text: &str, clip: &str, many: bool) -> Option<Vec<String>> {
    let p = &app.panels[app.active];
    let cur = p.cur().filter(|e| e.name != "..");
    let name = cur.map(|e| if many { join_names(std::slice::from_ref(&e.name)) } else { e.name.clone() });
    let now = chrono::Local::now();
    let from = newnames::From {
        dir: &p.dir,
        name: name.as_deref().unwrap_or_default(),
        mtime: cur.map_or(0, |e| e.mtime),
        now: (now.timestamp(), now.timestamp_subsec_millis()),
        clip,
    };
    let taken = |n: &str| {
        let n = if many { split_bar(n).concat() } else { n.to_string() };
        p.dir.join(n).symlink_metadata().is_ok()
    };
    let all = newnames::Mask::new(text.trim())?.all(&from, &taken);
    (!all.is_empty()).then_some(all)
}

/// Under the field: what a text with placeholders will make. It is worked out again when the text changes.
fn preview(ui: &mut egui::Ui, app: &App, text: &str, seen: &mut Seen) {
    if !text.starts_with('<') {
        return;
    }
    if seen.text != text {
        let clip = super::clip::text_for(&[text]);
        let line = match new_names(app, text, &clip, false).as_deref() {
            Some([one]) => one.clone(),
            Some([first, .., last]) => format!("{first}  …  {last}"),
            _ => tr(app.de, "Ungültiger Name", "Invalid name").into(),
        };
        *seen = Seen { text: text.into(), line, clip };
    }
    ui.add(egui::Label::new(seen.line.as_str()).truncate());
}

// ----- new folder (F7) -----

/// "Neuer Ordner (Verzeichnis)": one folder or several separated by "|", nested steps with "\" or "/".
pub struct FolderWin {
    text: String,
    fresh: bool,
    seen: Seen,
}

pub fn open_folder(app: &mut App) {
    let text = join_names(&[cursor_stem(app)]);
    open_folder_named(app, text);
}

/// The same with a name in it already.
pub fn open_folder_named(app: &mut App, text: String) {
    app.tool(FolderWin { text, fresh: true, seen: Default::default() });
}

impl form::Tool for FolderWin {
    fn show(&mut self, app: &mut App, ctx: &egui::Context, enter: bool) -> bool {
        let de = app.de;
        let hist = form::history(&app.set, "mkdir");
        let (mut ok, mut plus, mut cancel) = (enter, false, false);
        let closed =
            form::window(ctx, "folder", tr(de, "Neuer Ordner (Verzeichnis)", "New folder (directory)"), 380.0, |ui| {
                let te = form::field(ui, "folder", &mut self.text, &hist, 350.0);
                if self.fresh {
                    te.request_focus();
                    preselect(ui.ctx(), te.id, self.text.chars().count());
                    self.fresh = false;
                }
                preview(ui, app, &self.text, &mut self.seen);
                if !cfg!(windows) && self.text.contains('|') {
                    ui.label(tr(
                        de,
                        "\"|\" trennt mehrere Ordner. Gehört es zum Namen, \"\\|\" schreiben.",
                        "\"|\" separates several folders. For one inside a name write \"\\|\".",
                    ));
                }
                ui.horizontal(|ui| {
                    newnames::menu(ui, de, &mut self.text);
                    plus = ui
                        .button("±")
                        .on_hover_text(tr(
                            de,
                            "In der Liste behalten oder daraus entfernen",
                            "Keep in the list or take it out",
                        ))
                        .clicked();
                    more::at_end(ui, |ui| {
                        ok |= more::push(ui, "OK");
                        cancel = more::push(ui, tr(de, "Abbrechen", "Cancel"));
                    });
                });
            });
        if plus {
            toggle_entry(app, "mkdir", &self.text);
        }
        if closed || cancel {
            return false;
        }
        if !ok || self.text.trim().is_empty() {
            return true;
        }
        let all = new_names(app, &self.text, &self.seen.clip, true);
        let Some(steps) = all.and_then(|v| v.iter().map(|n| folder_steps(n)).collect::<Option<Vec<_>>>()) else {
            app.error(tr(de, "Ungültiger Name", "Invalid name"));
            return true;
        };
        let steps = steps.concat();
        let a = app.active;
        let dir = app.panels[a].dir.clone();
        let (mut errs, mut denied) = (Vec::new(), Vec::new());
        for s in &steps {
            let p = s.iter().fold(dir.clone(), |p, st| p.join(st));
            if let Err(e) = fs::create_dir_all(&p) {
                errs.push(format!("{}: {e}", p.display()));
                if e.kind() == io::ErrorKind::PermissionDenied {
                    denied.push(admin::Op::MkDir(p));
                }
            }
        }
        let last = steps[steps.len() - 1][0].to_string();
        app.reload();
        app.panels[a].resort(Some(last.as_str()));
        if errs.is_empty() {
            return false;
        }
        admin::report(app, errs.join("\n"), denied);
        true
    }
}

// ----- new file (Shift+F4) -----

/// "Welche Datei bearbeiten:": the file is made if it is not there, then the editor opens it.
pub struct FileWin {
    /// the new file opens in the editor
    edit: bool,
    text: String,
    fresh: bool,
    pick: form::Pick,
    seen: Seen,
}

pub fn open_file(app: &mut App, edit: bool) {
    let text = String::new();
    app.tool(FileWin { edit, text, fresh: true, pick: form::Pick::default(), seen: Default::default() });
}

impl FileWin {
    /// Makes the files typed that are not there yet, one of them also opens in the editor; true = the window stays.
    fn create(&self, app: &mut App) -> bool {
        let de = app.de;
        let a = app.active;
        let Some(names) = new_names(app, &self.text, &self.seen.clip, false) else {
            app.error(tr(de, "Ungültiger Name", "Invalid name"));
            return true;
        };
        let dir = app.panels[a].dir.clone();
        let make = |n: &String| {
            let p = dir.join(n); // an absolute path replaces the folder
            let new = || fs::OpenOptions::new().write(true).create_new(true).open(&p).map(|_| ());
            if p.exists() {
                return Ok(());
            }
            new()
        };
        let made: std::io::Result<()> = names.iter().try_for_each(make);
        app.reload();
        app.panels[a].resort(names.last().map(String::as_str));
        // several new files are only made: that many editors are no help
        let edit = |_| match &names[..] {
            [one] if self.edit => fsops::edit(&dir.join(one), &app.opts.editor),
            _ => Ok(()),
        };
        if let Err(e) = made.and_then(edit) {
            app.error(e);
            return true;
        }
        false
    }
}

impl form::Tool for FileWin {
    fn show(&mut self, app: &mut App, ctx: &egui::Context, enter: bool) -> bool {
        let de = app.de;
        let hist = form::history(&app.set, "neudatei");
        let (mut ok, mut plus, mut cancel, mut tree) = (enter && !self.pick.is_open(), false, false, false);
        let closed = form::window(ctx, "newfile", tr(de, "Neue Datei bearbeiten", "Edit new file"), 380.0, |ui| {
            ui.label(tr(de, "Welche Datei bearbeiten:", "Which file to edit:"));
            let te = form::field(ui, "newfile", &mut self.text, &hist, 350.0);
            if self.fresh {
                te.request_focus();
                preselect(ui.ctx(), te.id, self.text.chars().count());
                self.fresh = false;
            }
            preview(ui, app, &self.text, &mut self.seen);
            ui.horizontal(|ui| {
                newnames::menu(ui, de, &mut self.text);
                plus = ui
                    .button("±")
                    .on_hover_text(tr(
                        de,
                        "In der Liste behalten oder daraus entfernen",
                        "Keep in the list or take it out",
                    ))
                    .clicked();
                tree = more::push(ui, tr(de, "Verzeichnisbaum", "Folder tree"));
                more::at_end(ui, |ui| {
                    ok |= more::push(ui, "OK");
                    cancel = more::push(ui, tr(de, "Abbrechen", "Cancel"));
                });
            });
        });
        if plus {
            toggle_entry(app, "neudatei", &self.text);
        }
        if tree {
            let dir = app.panels[app.active].dir.clone();
            self.pick.open(app, &dir);
        }
        // the tree chosen: the folder goes in front of the name that was typed
        if let Some(d) = self.pick.show(app, ctx, enter) {
            let name = self.text.rsplit(['\\', '/']).next().unwrap_or("").to_string();
            self.text = d.join(name).display().to_string();
        }
        if closed || cancel {
            return false;
        }
        if !ok || self.text.trim().is_empty() {
            return true;
        }
        self.create(app)
    }
}

// ----- volume label -----

/// "Datenträger benennen - c:\": the name the drive shows.
pub struct LabelWin {
    text: String,
    fresh: bool,
    dir: PathBuf,
    root: String,
}

pub fn open_label(app: &mut App) {
    let a = app.active;
    let dir = app.panels[a].dir.clone();
    #[cfg(all(unix, not(target_os = "macos")))]
    let root = crate::disks::root_of(&dir).display().to_string();
    #[cfg(any(windows, target_os = "macos"))]
    let root = dir.ancestors().last().unwrap_or(&dir).display().to_string();
    let text = app.panels[a].vol.0.clone();
    app.tool(LabelWin { text, fresh: true, dir, root });
}

impl form::Tool for LabelWin {
    fn show(&mut self, app: &mut App, ctx: &egui::Context, enter: bool) -> bool {
        let de = app.de;
        let title = format!("{} - {}", tr(de, "Datenträger benennen", "Name the drive"), self.root);
        let (mut ok, mut cancel) = (enter, false);
        let closed = form::window(ctx, "label", &title, 300.0, |ui| {
            let te = ui.add(egui::TextEdit::singleline(&mut self.text).desired_width(f32::INFINITY));
            if self.fresh {
                te.request_focus();
                preselect(ui.ctx(), te.id, self.text.chars().count());
                self.fresh = false;
            }
            more::buttons(ui, |ui| {
                ok |= more::push(ui, "OK");
                cancel = more::push(ui, tr(de, "Abbrechen", "Cancel"));
            });
        });
        if closed || cancel {
            return false;
        }
        if !ok {
            return true;
        }
        // the system may ask for a password first
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            let (dir, name) = (self.dir.clone(), self.text.trim().to_string());
            app.spawn(&title, move |_, _| match fsops::set_label(&dir, &name) {
                Ok(()) => crate::Out::Msg(String::new(), String::new(), true),
                Err(e) => crate::Out::Err(e.to_string()),
            });
            false
        }
        #[cfg(any(windows, target_os = "macos"))]
        match fsops::set_label(&self.dir, &self.text) {
            Ok(()) => {
                app.reload_keep();
                false
            }
            Err(e) if e.kind() == io::ErrorKind::Unsupported => {
                let text = tr(
                    de,
                    "Auf diesem System benennt die Datenträgerverwaltung des Systems die Laufwerke.",
                    "On this system the system's disk tool names the drives.",
                );
                app.info(tr(de, "Datenträgerbezeichnung", "Volume label"), text);
                true
            }
            Err(e) => {
                app.error(e);
                true
            }
        }
    }
}

// ----- comment (Ctrl+Z) -----

/// "Dateikommentar": several lines; F2 or "F2 OK" keeps it, an empty text removes the comment.
pub struct CommentWin {
    dir: PathBuf,
    name: String,
    pub text: String,
    dos: bool,
    fresh: bool,
}

pub fn open_comment(app: &mut App) {
    let a = app.active;
    if app.in_zip() {
        return;
    }
    let Some(name) = app.panels[a].cur().filter(|e| e.name != "..").map(|e| e.name.clone()) else {
        return;
    };
    let dir = app.panels[a].dir.clone();
    let parent = dir.join(&name).parent().unwrap_or(&dir).to_path_buf();
    let leaf = crate::extra::leaf(&name).to_string();
    let text = tools::notes(&parent).remove(&leaf).unwrap_or_default();
    let dos = tools::note_conf().dos;
    app.tool(CommentWin { dir: parent, name: leaf, text, dos, fresh: true });
}

impl form::Tool for CommentWin {
    fn show(&mut self, app: &mut App, ctx: &egui::Context, _enter: bool) -> bool {
        let de = app.de;
        let f2 = ctx.input(|i| i.key_pressed(egui::Key::F2));
        let (mut ok, mut cancel) = (false, false);
        let closed = form::window(ctx, "comment", tr(de, "Dateikommentar", "File comment"), 600.0, |ui| {
            ui.label(tr(de, "Kommentar bearbeiten für:", "Edit comment for:"));
            ui.strong(self.name.as_str());
            let te = ui.add(egui::TextEdit::multiline(&mut self.text).desired_rows(12).desired_width(f32::INFINITY));
            if self.fresh {
                te.request_focus();
                self.fresh = false;
            }
            ui.horizontal(|ui| {
                ui.checkbox(&mut self.dos, tr(de, "Benutze OEM (DOS)-Schrift", "Use OEM (DOS) font"));
                ui.label(self.text.chars().count().to_string());
                more::at_end(ui, |ui| {
                    ok = more::push(ui, "F2 OK");
                    cancel = more::push(ui, tr(de, "Abbrechen", "Cancel"));
                });
            });
        });
        if closed || cancel {
            return false;
        }
        if !(ok || f2) {
            return true;
        }
        let c = tools::NoteConf { dos: self.dos, ..tools::note_conf() };
        match tools::set_note_as(&self.dir, &self.name, &self.text, c) {
            Ok(()) => {
                app.reload_keep();
                false
            }
            Err(e) => {
                app.error(e);
                true
            }
        }
    }
}

// ----- split, combine, encode, decode -----

/// The first entry of "Bytes pro Datei": as much as the target has free.
const AUTO: &str = "Automatisch";

/// The presets of "Bytes pro Datei" with their sizes in bytes; the megabytes are 1024 * 1024 here.
const SIZES: [(&str, u64); 8] = [
    ("1,44 MB (3.5\")", 1_474_560),
    ("1,2 MB (5.25\")", 1_228_800),
    ("720 k (3.5\")", 737_280),
    ("360 k (5.25\")", 368_640),
    ("100 MB (ZIP)", 100 << 20),
    ("250 MB (ZIP)", 250 << 20),
    ("650 MB (CD-R)", 650 << 20),
    ("700 MB (CD-R)", 700 << 20),
];

#[derive(Clone, Copy, PartialEq)]
pub enum Work {
    Split,
    Combine,
    Encode,
    Decode,
}

/// The four windows of one file: what they do is in `run`; the layout follows `work`.
pub struct Files {
    work: Work,
    /// the file under the cursor when the window opened (split, encode)
    file: PathBuf,
    /// the file to combine or decode, as typed (a name in the active folder or a full path)
    src: String,
    /// the target folder, as typed
    dst: String,
    /// bytes per part, as typed (split)
    size: String,
    /// split: delete the files of the target folder first; decode: a taken name gets a new one
    flag: bool,
    /// encode: 0 MIME (Base64), 1 UUE, 2 XXE
    kind: usize,
    pick: form::Pick,
}

/// Opens one of the four for the file under the cursor, the target is the other panel's folder.
pub fn open_work(app: &mut App, work: Work) {
    let Some(file) = app.cur_file() else { return };
    let Some(dst) = app.other_dir() else { return };
    let src = file.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let size = SIZES[0].0.to_string();
    app.tool(Files {
        work,
        file,
        src,
        dst: dst.display().to_string(),
        size,
        flag: false,
        kind: 0,
        pick: form::Pick::default(),
    });
}

/// Deletes the files (not the folders) directly in `dir`.
fn clear_files(dir: &Path) -> io::Result<()> {
    for e in fs::read_dir(dir)? {
        let e = e?;
        if e.file_type()?.is_file() {
            fs::remove_file(e.path())?;
        }
    }
    Ok(())
}

/// Starts the split in the background: the files of the target are removed first when `clear` is set.
fn split_go(app: &mut App, file: PathBuf, dst: PathBuf, size: u64, clear: bool) {
    let de = app.de;
    let title = tr(de, "Aufspalten", "Split");
    app.spawn(title, move |stop, _| {
        let res = (|| {
            if clear {
                clear_files(&dst)?;
            }
            // ponytail: "Automatisch" is read once, before the parts are made; the parts may not fill the disk exactly
            let size = if size == 0 { fs4::available_space(&dst)? } else { size };
            if size == 0 {
                return Err(io::Error::other(tr(
                    de,
                    "Auf dem Ziel ist kein Platz frei.",
                    "The target has no free space.",
                )));
            }
            tools::split(&file, &dst, size, stop)
        })();
        match res {
            Ok(n) => Out::Msg(title.into(), format!("{n} {}", tr(de, "Teile erzeugt", "parts created")), true),
            Err(e) => extra::fail(e),
        }
    });
}

impl Files {
    fn title(&self, de: bool) -> &'static str {
        match self.work {
            Work::Split => tr(de, "Aufspalten", "Split"),
            Work::Combine => tr(de, "Zusammenfügen", "Combine"),
            Work::Encode => tr(de, "Codieren", "Encode"),
            Work::Decode => tr(de, "Decodieren", "Decode"),
        }
    }

    /// Does the job; false = the window is done (the job runs or a question is asked), true = keep it open.
    fn run(&mut self, app: &mut App) -> bool {
        let de = app.de;
        let title = self.title(de);
        let dir = app.panels[app.active].dir.clone();
        let dst = dir.join(self.dst.trim()); // an absolute path replaces the folder
        if !dst.is_dir() {
            app.error(format!("{}: {}", dst.display(), tr(de, "kein Verzeichnis", "not a folder")));
            return true;
        }
        match self.work {
            Work::Split => self.split_run(app, title, dst),
            Work::Combine => {
                let src = dir.join(self.src.trim());
                let ext = src.extension().unwrap_or_default().to_string_lossy().to_lowercase();
                if ext != "001" && ext != "crc" {
                    let text = tr(
                        de,
                        "Bitte die erste Datei (.001) oder die .crc-Datei angeben.",
                        "Please give the first file (.001) or the .crc file.",
                    );
                    app.error(text);
                    return true;
                }
                app.spawn(title, move |stop, _| match tools::combine(&src, &dst, stop) {
                    Ok(p) => Out::Msg(title.into(), p.display().to_string(), true),
                    Err(e) => extra::fail(e),
                });
                false
            }
            Work::Encode => {
                let kind = [codec::Kind::Mime, codec::Kind::Uu, codec::Kind::Xx][self.kind.min(2)];
                let file = self.file.clone();
                app.spawn(title, move |_, _| match tools::encode_file(&file, &dst, kind) {
                    Ok(p) => Out::Msg(title.into(), p.display().to_string(), true),
                    Err(e) => extra::fail(e),
                });
                false
            }
            Work::Decode => {
                let src = dir.join(self.src.trim());
                let rename = self.flag;
                app.spawn(title, move |_, _| match tools::decode_file(&src, &dst, rename) {
                    Ok(p) => Out::Msg(title.into(), p.display().to_string(), true),
                    Err(e) => extra::fail(e),
                });
                false
            }
        }
    }

    /// Splits the file into parts of the typed size, into `dst`. With the flag set, the folder's files go first, after a question.
    fn split_run(&mut self, app: &mut App, title: &'static str, dst: PathBuf) -> bool {
        let de = app.de;
        let Some(size) = self.part_size(app) else {
            return true;
        };
        let file = self.file.clone();
        if self.flag {
            if !sys::removable(&dst) {
                app.error(tr(
                    de,
                    "Dateien löschen geht nur auf wechselbaren Datenträgern.",
                    "Deleting files works only on removable disks.",
                ));
                return true;
            }
            // the source must not go with the files that are deleted
            if file.parent() == Some(dst.as_path()) {
                app.error(tr(de, "Die Datei liegt im Zielverzeichnis.", "The file is in the target folder."));
                return true;
            }
            let text = format!(
                "{}\n{}",
                tr(de, "Alle Dateien in diesem Verzeichnis löschen?", "Delete all files in this folder?"),
                dst.display()
            );
            app.dlg = Dlg::Confirm {
                title: title.into(),
                text,
                yes: Some(Box::new(move |app: &mut App| split_go(app, file, dst, size, true))),
            };
            return false;
        }
        split_go(app, file, dst, size, false);
        false
    }

    /// The part size typed: 0 for automatic, else the size in bytes. None when it is no size (the error is shown).
    fn part_size(&self, app: &mut App) -> Option<u64> {
        let de = app.de;
        let text = self.size.trim();
        if text == AUTO {
            return Some(0);
        }
        let size = SIZES.iter().find(|s| s.0 == text).map(|s| s.1).or_else(|| tools::parse_size(text));
        if size.is_none() {
            app.error(tr(
                de,
                "Bitte eine Größe angeben, zum Beispiel 1.44 MB oder 700 k.",
                "Please give a size, for example 1.44 MB or 700 k.",
            ));
        }
        size
    }
}

impl form::Tool for Files {
    fn show(&mut self, app: &mut App, ctx: &egui::Context, enter: bool) -> bool {
        let de = app.de;
        let title = self.title(de);
        let name = self.file.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let presets: Vec<String> = std::iter::once(AUTO).chain(SIZES.iter().map(|s| s.0)).map(str::to_string).collect();
        // the other panel's file, for the ">>" of the combine window
        let other = {
            let o = 1 - app.active;
            app.panels[o].cur().filter(|e| !e.is_dir).map(|e| app.panels[o].dir.join(&e.name))
        };
        let mut c = FilesClicks { ok: enter && !self.pick.is_open(), ..Default::default() };
        let closed = form::window(ctx, "files", title, 420.0, |ui| {
            self.fields(ui, de, &name, &presets, other.is_some(), &mut c);
        });
        if c.take {
            if let Some(f) = other {
                self.src = f.display().to_string();
            }
        }
        if c.tree {
            let at = app.panels[app.active].dir.join(self.dst.trim());
            self.pick.open(app, &at);
        }
        // the folder chosen in the tree goes into the field
        if let Some(d) = self.pick.show(app, ctx, enter) {
            self.dst = d.display().to_string();
        }
        if closed || c.cancel {
            return false;
        }
        if !c.ok {
            return true;
        }
        self.run(app)
    }
}

/// The buttons of the files window as they were used this frame.
#[derive(Default)]
struct FilesClicks {
    ok: bool,
    cancel: bool,
    /// the folder tree of the target was asked for
    tree: bool,
    /// the ">>" of the combine window: take the file of the other panel
    take: bool,
}

impl Files {
    /// The fields of the work chosen, then the OK and cancel buttons.
    fn fields(
        &mut self,
        ui: &mut egui::Ui,
        de: bool,
        name: &str,
        presets: &[String],
        has_other: bool,
        c: &mut FilesClicks,
    ) {
        match self.work {
            Work::Split => self.split_fields(ui, de, name, presets, c),
            Work::Combine => self.combine_fields(ui, de, has_other, c),
            Work::Encode => self.encode_fields(ui, de, name, c),
            Work::Decode => self.decode_fields(ui, de, c),
        }
        more::buttons(ui, |ui| {
            c.ok |= more::push(ui, "OK");
            c.cancel = more::push(ui, tr(de, "Abbrechen", "Cancel"));
        });
    }

    fn split_fields(&mut self, ui: &mut egui::Ui, de: bool, name: &str, presets: &[String], c: &mut FilesClicks) {
        ui.label(format!("\"{name}\" {}", tr(de, "aufteilen, Größe der Teile:", "split, size of the parts:")));
        form::field(ui, "split_size", &mut self.size, presets, 300.0);
        c.tree = target_field(ui, de, &mut self.dst);
        ui.checkbox(
            &mut self.flag,
            tr(
                de,
                "Zieldatenträger vorher leeren (nur Wechseldatenträger)",
                "Empty the target disk first (removable disks only)",
            ),
        );
    }

    fn combine_fields(&mut self, ui: &mut egui::Ui, de: bool, has_other: bool, c: &mut FilesClicks) {
        ui.label(tr(de, "Erste Datei (.001) oder .crc-Datei:", "First file (.001) or .crc file:"));
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut self.src).desired_width(300.0));
            c.take = ui
                .add_enabled(has_other, egui::Button::new(">>"))
                .on_hover_text(tr(
                    de,
                    "Die Datei unter dem Cursor im anderen Fenster",
                    "The file under the cursor in the other panel",
                ))
                .clicked();
        });
        c.tree = target_field(ui, de, &mut self.dst);
    }

    fn encode_fields(&mut self, ui: &mut egui::Ui, de: bool, name: &str, c: &mut FilesClicks) {
        ui.label(format!(
            "{} {name} {}",
            tr(de, "Codiere die Datei", "Encode the file"),
            tr(de, "ins Verzeichnis:", "into the folder:")
        ));
        ui.add(egui::TextEdit::singleline(&mut self.dst).desired_width(f32::INFINITY));
        c.tree = more::push(ui, tr(de, "Verzeichnisbaum", "Folder tree"));
        ui.separator();
        ui.label(tr(de, "Codieren als", "Encode as"));
        for (n, l) in [(0, "MIME (Base64)"), (1, "UUE-Codierung"), (2, "XXE-Codierung")] {
            ui.radio_value(&mut self.kind, n, l);
        }
        // ponytail: one file per coded text; the line and byte limits that cut it into parts are not built
        let mut none = String::new();
        for l in [tr(de, "Zeilen pro Datei:", "Lines per file:"), tr(de, "Bytes pro Datei:", "Bytes per file:")] {
            ui.horizontal(|ui| {
                ui.label(l);
                ui.add_enabled(false, egui::TextEdit::singleline(&mut none).desired_width(120.0)).on_hover_text(tr(
                    de,
                    "Nicht gebaut: der Text geht in eine Datei",
                    "Not built: the text goes into one file",
                ));
            });
        }
    }

    fn decode_fields(&mut self, ui: &mut egui::Ui, de: bool, c: &mut FilesClicks) {
        ui.label(tr(de, "Datei:", "File:"));
        ui.add(egui::TextEdit::singleline(&mut self.src).desired_width(f32::INFINITY));
        c.tree = target_field(ui, de, &mut self.dst);
        ui.checkbox(
            &mut self.flag,
            tr(de, "Bei vorhandenen Dateien einen neuen Namen vergeben", "Give a new name where a file exists"),
        );
    }
}

/// The target folder as a field with the folder tree button beside it. True when the tree is asked for.
fn target_field(ui: &mut egui::Ui, de: bool, dst: &mut String) -> bool {
    ui.label(tr(de, "In Verzeichnis:", "Into folder:"));
    let mut tree = false;
    ui.horizontal(|ui| {
        ui.add(egui::TextEdit::singleline(dst).desired_width(300.0));
        tree = more::push(ui, tr(de, "Verzeichnisbaum", "Folder tree"));
    });
    tree
}

// ----- checksums (cm_CRCcreate, cm_CRCcheck) -----

use crate::hash::Algo;

/// Display order is column-major.
const METHODS: [Algo; 12] = [
    Algo::Crc32,
    Algo::Md5,
    Algo::Sha1,
    Algo::Blake3,
    Algo::Sha224,
    Algo::Sha256,
    Algo::Sha384,
    Algo::Sha512,
    Algo::Sha3_224,
    Algo::Sha3_256,
    Algo::Sha3_384,
    Algo::Sha3_512,
];

fn sum_label(ext: &str) -> Option<&'static str> {
    match ext {
        "sha2" => Some("SHA2"),
        "sha3" => Some("SHA3"),
        _ => Algo::from_extension(ext, 64).map(Algo::label),
    }
}

/// The name with the extension of `from` exchanged for that of `to`; a name without it stays as typed.
fn swap_sum_ext(name: &str, from: Algo, to: Algo) -> String {
    match name.strip_suffix(&format!(".{}", tools::sum_ext(from))) {
        Some(base) => format!("{base}.{}", tools::sum_ext(to)),
        None => name.to_string(),
    }
}

/// "Prüfsummen erzeugen": the names of the active panel (marked or under the cursor) get a checksum file.
pub struct SumWin {
    dir: PathBuf,
    names: Vec<String>,
    /// the checksum file of the names that are not made into files of their own
    path: String,
    /// an index into METHODS
    method: usize,
    each_file: bool,
    each_dir: bool,
    utf8: bool,
    unix: bool,
    fresh: bool,
}

pub fn open_sum(app: &mut App, names: Vec<String>, dir: PathBuf) {
    let saved = app
        .set
        .free("sum.method")
        .parse::<usize>()
        .ok()
        .and_then(|i| Algo::SAVED.get(i))
        .copied()
        .unwrap_or(Algo::Crc32);
    let method = METHODS.iter().position(|&a| a == saved).unwrap_or(0);
    let stem = match names.as_slice() {
        [one] => one.clone(),
        _ => dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or("checksums".into()),
    };
    let path = format!("{stem}.{}", saved.extension());
    let enabled = |key| app.set.free(key) == "1";
    let each_file = enabled("sum.files");
    app.tool(SumWin {
        dir,
        names,
        path,
        method,
        each_file,
        each_dir: !each_file && enabled("sum.dirs"),
        utf8: enabled("sum.utf8"),
        unix: enabled("sum.unix"),
        fresh: true,
    });
}

impl SumWin {
    /// Makes the checksum files: a ticked file or folder gets its own file named after it, the others share `path`.
    fn run(&mut self, app: &mut App) -> bool {
        let de = app.de;
        let title = tr(de, "Prüfsummen erzeugen", "Create checksums");
        let algo = METHODS[self.method];
        let name = self.path.trim().to_string();
        if name.is_empty() || !ok_step(&name) || name.contains(['/', '\\']) {
            app.error(tr(de, "Ungültiger Name", "Invalid name"));
            return true;
        }
        let jobs = self.sum_jobs(tools::sum_ext(algo), name);
        let outs: Vec<PathBuf> = jobs.iter().map(|j| self.dir.join(&j.0)).collect();
        if self.clashing(&outs) {
            app.error(tr(
                de,
                "Eine Ausgabedatei ist bereits ausgewählt oder doppelt vergeben.",
                "An output is selected as input or used twice.",
            ));
            return true;
        }
        let taken: Vec<_> = outs.iter().filter(|p| p.exists()).cloned().collect();
        let confirmed = taken.iter().cloned().collect();
        let run = SumRun {
            title,
            de,
            algo,
            dir: self.dir.clone(),
            opt: tools::SumOpt { unix: self.unix, utf8: self.utf8, overwrite: false },
            each_file: self.each_file,
            each_dir: self.each_dir,
            jobs,
            outs,
            confirmed,
        };
        if taken.is_empty() {
            run.start(app);
        } else {
            let list = taken.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join("\n");
            let text = format!(
                "{list}\n{}",
                tr(de, "Die Datei existiert bereits. Überschreiben?", "The file already exists. Overwrite?")
            );
            app.dlg =
                Dlg::Confirm { title: title.into(), text, yes: Some(Box::new(move |app: &mut App| run.start(app))) };
        }
        false
    }

    /// The checksum files to write, each with the names it covers: a ticked file or folder gets its own file named
    /// after it, the others share `name`.
    fn sum_jobs(&self, ext: &str, name: String) -> Vec<(String, Vec<String>)> {
        let mut jobs = Vec::new();
        let mut rest = Vec::new();
        for n in &self.names {
            let is_dir = self.dir.join(n).is_dir();
            if (is_dir && self.each_dir) || (!is_dir && self.each_file) {
                jobs.push((format!("{n}.{ext}"), vec![n.clone()]));
            } else {
                rest.push(n.clone());
            }
        }
        if !rest.is_empty() {
            jobs.push((name, rest));
        }
        jobs
    }

    /// True when an output is also an input, or two outputs are the same file.
    fn clashing(&self, outs: &[PathBuf]) -> bool {
        let inputs: std::collections::HashSet<_> = self.names.iter().map(|n| self.dir.join(n)).collect();
        let mut unique = std::collections::HashSet::new();
        outs.iter().any(|p| inputs.contains(p) || !unique.insert(p))
    }
}

/// The checksum files of one run: each output with the names it covers, and the settings it is made with.
struct SumRun {
    title: &'static str,
    de: bool,
    algo: Algo,
    dir: PathBuf,
    opt: tools::SumOpt,
    each_file: bool,
    each_dir: bool,
    /// (checksum file, names it covers), in the order of `outs`
    jobs: Vec<(String, Vec<String>)>,
    outs: Vec<PathBuf>,
    /// the outputs that exist and may be overwritten
    confirmed: std::collections::HashSet<PathBuf>,
}

impl SumRun {
    /// Saves the choices as the defaults and starts the work in the background.
    fn start(self, app: &mut App) {
        let id = Algo::SAVED.iter().position(|&a| a == self.algo).unwrap();
        app.set.set_free("sum.method", &id.to_string());
        for (key, on) in [
            ("sum.files", self.each_file),
            ("sum.dirs", self.each_dir),
            ("sum.utf8", self.opt.utf8),
            ("sum.unix", self.opt.unix),
        ] {
            app.set.set_free(key, if on { "1" } else { "" });
        }
        app.save_conf();
        let title = self.title;
        app.spawn_checksum(title, move |stop, note| self.write(stop, note));
    }

    /// Writes the checksum files one after the other. The first cancel stops; other errors are collected.
    fn write(&self, stop: &tools::Stop, note: &std::sync::Mutex<String>) -> Out {
        let (mut n, mut errs) = (0, Vec::new());
        for ((_, names), out) in self.jobs.iter().zip(&self.outs) {
            if let Ok(mut s) = note.lock() {
                *s = out.display().to_string();
            }
            let opt = tools::SumOpt { overwrite: self.confirmed.contains(out), ..self.opt };
            match tools::checksum_create(&self.dir, names, self.algo, out, opt, stop) {
                Ok(k) => n += k,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => return extra::fail(e),
                Err(e) => errs.push(format!("{}: {e}", out.display())),
            }
        }
        if errs.is_empty() {
            let unit = if n == 1 { tr(self.de, "Datei", "file") } else { tr(self.de, "Dateien", "files") };
            Out::Msg(self.title.into(), format!("{n} {unit}"), true)
        } else {
            extra::fail(io::Error::other(errs.join("\n")))
        }
    }
}

impl form::Tool for SumWin {
    fn show(&mut self, app: &mut App, ctx: &egui::Context, enter: bool) -> bool {
        let de = app.de;
        let title = tr(de, "Prüfsummen erzeugen", "Create checksums");
        let (mut ok, mut cancel) = (enter, false);
        let before = self.method;
        let closed = form::window(ctx, "sumwin", title, 430.0, |ui| {
            self.name_row(ui, de);
            self.method_grid(ui, de);
            self.options(ui, de);
            more::buttons(ui, |ui| {
                ok |= more::push(ui, "OK");
                cancel = more::push(ui, tr(de, "Abbrechen", "Cancel"));
            });
        });
        // the name follows the method: "a.sfv" becomes "a.md5"
        if self.method != before {
            self.path = swap_sum_ext(&self.path, METHODS[before], METHODS[self.method]);
        }
        if closed || cancel {
            return false;
        }
        if !ok {
            return true;
        }
        self.run(app)
    }
}

impl SumWin {
    /// The name of the checksum file, focused when the window opens.
    fn name_row(&mut self, ui: &mut egui::Ui, de: bool) {
        ui.label(tr(de, "Name der Prüfsummendatei:", "Name of the checksum file:"));
        let te = ui.add(egui::TextEdit::singleline(&mut self.path).desired_width(f32::INFINITY));
        if self.fresh {
            te.request_focus();
            preselect(ui.ctx(), te.id, self.path.chars().count());
            self.fresh = false;
        }
    }

    /// The checksum methods as a grid of radio buttons; the first is CRC32.
    fn method_grid(&mut self, ui: &mut egui::Ui, de: bool) {
        ui.label(tr(de, "Prüfsummenmethode:", "Checksum method:"));
        egui::Grid::new("sum_methods").num_columns(3).show(ui, |ui| {
            for row in 0..4 {
                for col in 0..3 {
                    let i = col * 4 + row;
                    let label = if i == 0 { "CRC32 (SFV)" } else { METHODS[i].label() };
                    ui.radio_value(&mut self.method, i, label);
                }
                ui.end_row();
            }
        });
    }

    /// The check boxes: one file per file or folder, UTF-8 names, and the Unix format.
    fn options(&mut self, ui: &mut egui::Ui, de: bool) {
        ui.checkbox(&mut self.each_file, tr(de, "Eine Prüfsummendatei je Datei", "One checksum file for each file"));
        ui.checkbox(&mut self.each_dir, tr(de, "Eine Prüfsummendatei je Ordner", "One checksum file for each folder"));
        ui.checkbox(&mut self.utf8, tr(de, "Namen stets als UTF-8 schreiben", "Always write names as UTF-8"));
        ui.checkbox(
            &mut self.unix,
            tr(de, "Wie unter Unix: Zeilenenden und / in Pfaden", "As on Unix: line ends and / in paths"),
        );
    }
}

/// Results from foreground or background verification.
pub struct CheckWin {
    pub title: String,
    pub v: tools::Verified,
    file: PathBuf,
    errors: Vec<usize>,
    only_bad: bool,
}

/// Checks the checksum file under the cursor; the result window opens when the check is done.
pub fn open_check(app: &mut App, file: PathBuf) {
    let de = app.de;
    let title = tr(de, "Prüfsummen prüfen", "Verify checksums");
    let ext = file.extension().unwrap_or_default().to_string_lossy().to_lowercase();
    let Some(alg) = sum_label(&ext) else {
        let text = tr(
            de,
            "Bitte eine Prüfsummendatei auswählen (.sfv, .md5, .sha, .sha1, .sha2, .sha224, .sha256, .sha384, .sha512, .sha3, .blake3).",
            "Select a checksum file (.sfv, .md5, .sha, .sha1, .sha2, .sha224, .sha256, .sha384, .sha512, .sha3, .blake3).",
        );
        return app.info(title, text);
    };
    let task = format!("{title} · {}", file.file_name().unwrap_or_default().to_string_lossy());
    app.spawn_checksum(&task, move |stop, note| {
        match tools::verify_with_progress(&file, stop, |name| {
            if let Ok(mut s) = note.lock() {
                name.clone_into(&mut s);
            }
        }) {
            Ok(v) if v.rows.is_empty() => Out::Msg(
                title.into(),
                tr(de, "Die Liste enthält keine Prüfsummen.", "The list contains no checksums.").into(),
                false,
            ),
            Ok(v) => {
                let errors: Vec<_> =
                    v.rows.iter().enumerate().filter_map(|(i, r)| (r.0 != tools::Mark::Ok).then_some(i)).collect();
                let n = errors.len();
                let head = format!("{alg}: {} {n}", tr(de, "Fehler:", "Errors:"));
                Out::Then(Box::new(move |app: &mut App| {
                    app.tool(CheckWin { title: head, v, file, errors, only_bad: false })
                }))
            }
            Err(e) => extra::fail(e),
        }
    });
}

fn mark_text(de: bool, m: tools::Mark) -> &'static str {
    match m {
        tools::Mark::Ok => "OK:",
        tools::Mark::Bad => tr(de, "falsche Prüfsumme:", "wrong checksum:"),
        tools::Mark::Missing => tr(de, "nicht gefunden:", "not found:"),
        tools::Mark::Read => tr(de, "Lesefehler:", "read error:"),
    }
}

impl form::Tool for CheckWin {
    fn show(&mut self, app: &mut App, ctx: &egui::Context, enter: bool) -> bool {
        let de = app.de;
        let (mut close, title) = (enter, self.title.clone());
        let closed = form::window(ctx, "sumcheck", &title, 460.0, |ui| {
            let v = &self.v;
            let path = self.file.display().to_string();
            ui.add(egui::Label::new(&path).truncate()).on_hover_text(&path);
            ui.label(format!(
                "{} {}, {} {}, {} {}, {} {}",
                tr(de, "OK:", "OK:"),
                v.ok,
                tr(de, "nicht gefunden:", "not found:"),
                v.missing.len(),
                tr(de, "Lesefehler:", "read errors:"),
                v.read.len(),
                tr(de, "falsche Prüfsumme:", "wrong checksum:"),
                v.bad.len()
            ));
            ui.checkbox(&mut self.only_bad, tr(de, "Nur Fehler", "Errors only"));
            let only = self.only_bad;
            let count = if only { self.errors.len() } else { v.rows.len() };
            more::sheet(ui, |ui| {
                let height = ui.spacing().interact_size.y;
                egui::ScrollArea::vertical().id_salt(("sum_rows", only)).max_height(280.0).show_rows(
                    ui,
                    height,
                    count,
                    |ui, range| {
                        for i in range {
                            let (m, name) = &v.rows[if only { self.errors[i] } else { i }];
                            ui.add(egui::Label::new(format!("{} {name}", mark_text(de, *m))).truncate())
                                .on_hover_text(name);
                        }
                    },
                )
            });
            more::buttons(ui, |ui| {
                close |= more::push(ui, tr(de, "Schließen", "Close"));
            });
        });
        !(closed || close)
    }
}

// ----- attributes (cm_SetAttrib) -----

/// A plugin attribute to set: an index into props::PROPS and the value for it.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    prop: usize,
    value: String,
}

/// The settings sets are kept under this name: one record per set, the name first.
const SETS: &str = "attrsets";
/// The rights and the owner stand in a set like one of its rows, under this name.
#[cfg(all(unix, not(target_os = "macos")))]
const RIGHTS: &str = "rights";
/// Items of the F2 combo: 0 its caption, 1 saves the window's settings, 2 deletes a saved one, 3 and up load them.
const SAVE_ITEM: usize = 1;
const DEL_ITEM: usize = 2;

/// The flags in the order of the window, with their index in the array r, a, h, s of get_attrs.
#[cfg(any(windows, target_os = "macos"))]
const FLAGS: [(usize, &str, &str); 4] = [
    (1, "a  Archiv-Bit", "a  Archive bit"),
    (0, "r  schreibgeschützt", "r  read-only"),
    (2, "h  versteckt", "h  hidden"),
    (3, "s  System-Bit", "s  System bit"),
];

/// "Attribute ändern": the flags, date, time and plugin attributes of the files and folders in `paths`.
pub struct AttrWin {
    paths: Vec<PathBuf>,
    /// r, a, h, s; None = leave as it is
    flags: [Option<bool>; 4],
    sub: bool,
    set_date: bool,
    date: String,
    time: String,
    plug: bool,
    rows: Vec<Row>,
    /// the F2 combo; it is 0 again after each pick
    pick: usize,
    /// the name of a settings set while it is typed
    naming: Option<String>,
    #[cfg(all(unix, not(target_os = "macos")))]
    rights: rights::Fields,
}

/// The buttons of the window that do something at once.
#[derive(Clone, Copy, PartialEq)]
enum Act {
    FromSrc,
    FromDst,
    Now,
    Stamp,
    Help,
}

/// Opens the window for these files. `arg` is what was typed behind the command OPENATTRIBUTES:
/// it fills the window in, and with "=" in front the change is made at once, without the window.
pub fn open_attr(app: &mut App, paths: Vec<PathBuf>, arg: &str) {
    let (date, time) = stamp_of(&paths[0]).unwrap_or_default();
    #[cfg(all(unix, not(target_os = "macos")))]
    let rights = rights::Fields::new(&paths);
    let mut w = AttrWin {
        paths,
        flags: [None; 4],
        sub: false,
        set_date: false,
        date,
        time,
        plug: false,
        rows: Vec::new(),
        pick: 0,
        naming: None,
        #[cfg(all(unix, not(target_os = "macos")))]
        rights,
    };
    if w.params(app, arg) {
        w.run(app);
    } else {
        app.tool(w);
    }
}

/// Date and time of a file as the window writes them.
fn stamp_of(path: &Path) -> Option<(String, String)> {
    let t: chrono::DateTime<chrono::Local> = fs::metadata(path).ok()?.modified().ok()?.into();
    Some((t.format("%d.%m.%Y").to_string(), t.format("%H:%M:%S").to_string()))
}

/// The file under the cursor of the active panel, or of the other one; None for folders and inside archives.
fn cursor_of(app: &App, other: bool) -> Option<PathBuf> {
    let i = if other { 1 - app.active } else { app.active };
    let p = &app.panels[i];
    if p.zip.is_some() || p.remote.is_some() {
        return None;
    }
    p.cur().filter(|e| !e.is_dir && e.name != "..").map(|e| p.dir.join(&e.name))
}

impl AttrWin {
    fn title(&self, de: bool) -> String {
        let head = tr(de, "Attribute ändern", "Change attributes");
        match self.paths.as_slice() {
            [one] => format!("{head}: {}", one.file_name().unwrap_or_default().to_string_lossy()),
            many => format!("{head}: {} {}", many.len(), tr(de, "Objekte", "items")),
        }
    }

    /// The date and time are valid, or they are not used.
    fn valid(&self) -> bool {
        !self.set_date || fsops::parse_stamp(&format!("{} {}", self.date, self.time)).is_some()
    }

    /// The settings as one record: name, flags, the checkboxes, date, time, then the plugin rows as pairs.
    fn encode(&self, name: &str) -> Vec<String> {
        let flags: String = self
            .flags
            .iter()
            .map(|f| match f {
                Some(true) => '1',
                Some(false) => '0',
                None => '-',
            })
            .collect();
        let on = |b: bool| if b { "1" } else { "0" }.to_string();
        let mut r = vec![
            name.to_string(),
            flags,
            on(self.sub),
            on(self.set_date),
            self.date.clone(),
            self.time.clone(),
            on(self.plug),
        ];
        for row in &self.rows {
            r.push(props::PROPS[row.prop].en.to_string());
            r.push(row.value.clone());
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        r.extend([RIGHTS.to_string(), self.rights.encode()]);
        r
    }

    /// Takes a record of `encode` into the window.
    fn decode(&mut self, r: &[String]) {
        let at = |i: usize| r.get(i).cloned().unwrap_or_default();
        for (f, c) in self.flags.iter_mut().zip(at(1).chars()) {
            *f = match c {
                '1' => Some(true),
                '0' => Some(false),
                _ => None,
            };
        }
        self.sub = at(2) == "1";
        self.set_date = at(3) == "1";
        self.date = at(4);
        self.time = at(5);
        self.plug = at(6) == "1";
        #[cfg(all(unix, not(target_os = "macos")))]
        if let Some(i) = r.iter().skip(7).step_by(2).position(|k| k == RIGHTS) {
            self.rights.decode(&at(8 + 2 * i));
        }
        self.rows = r
            .iter()
            .skip(7)
            .collect::<Vec<_>>()
            .chunks(2)
            .filter_map(|c| {
                let prop = props::find(c.first()?)?;
                Some(Row { prop, value: c.get(1).map_or(String::new(), |v| v.to_string()) })
            })
            .collect();
    }

    /// Takes the attributes and the date of a file.
    /// Fills the window in from the words behind OPENATTRIBUTES: +f subfolders; +r -r +a -a +h -h +s -s the
    /// attributes; +dDate +tTime; +c the time now; +L and +L2 as the file under the cursor here or in the
    /// other panel has them. True = "=" stood in front: change at once.
    // ponytail: settings of plugins have no counterpart here
    fn params(&mut self, app: &App, arg: &str) -> bool {
        let arg = arg.trim();
        for w in arg.trim_start_matches('=').split_whitespace() {
            let on = w.starts_with('+');
            if !on && !w.starts_with('-') {
                continue;
            }
            let (rest, low) = (&w[1..], w[1..].to_lowercase());
            match low.as_str() {
                "f" => self.sub = on,
                "r" | "a" | "h" | "s" => self.flags["rahs".find(low.as_str()).unwrap_or(0)] = Some(on),
                "c" if on => {
                    let now = chrono::Local::now();
                    (self.date, self.time, self.set_date) =
                        (now.format("%d.%m.%Y").to_string(), now.format("%H:%M:%S").to_string(), true);
                }
                "l" | "l2" if on => {
                    if let Some(p) = cursor_of(app, low == "l2") {
                        self.from(&p);
                    }
                }
                _ if on && low.len() > 1 && low.starts_with('d') => {
                    (self.date, self.set_date) = (rest[1..].into(), true)
                }
                _ if on && low.len() > 1 && low.starts_with('t') => {
                    (self.time, self.set_date) = (rest[1..].into(), true)
                }
                _ => {}
            }
        }
        arg.starts_with('=')
    }

    fn from(&mut self, p: &Path) {
        #[cfg(all(unix, not(target_os = "macos")))]
        self.rights.from(p);
        self.flags = fsops::get_attrs(p).map(Some);
        if let Some((d, t)) = stamp_of(p) {
            self.date = d;
            self.time = t;
            self.set_date = true;
        }
    }

    /// Does the change in the background: the files and, with "subfolders", the folders below them.
    fn run(&mut self, app: &mut App) -> bool {
        let de = app.de;
        let title = tr(de, "Attribute ändern", "Change attributes");
        let when = if self.set_date {
            match fsops::parse_stamp(&format!("{} {}", self.date, self.time)) {
                Some(t) => Some(t),
                None => {
                    app.error(tr(
                        de,
                        "Datum oder Zeit ist nicht gültig (TT.MM.JJJJ hh:mm:ss).",
                        "The date or time is not valid (DD.MM.YYYY hh:mm:ss).",
                    ));
                    return true;
                }
            }
        } else {
            None
        };
        #[cfg(all(unix, not(target_os = "macos")))]
        let rights = match self.rights.change() {
            Ok(r) => r,
            Err(e) => {
                app.error(e);
                return true;
            }
        };
        let (paths, sub) = (self.paths.clone(), self.sub);
        let flags = self.flags;
        let rows: Vec<(usize, String)> =
            if self.plug { self.rows.iter().map(|r| (r.prop, r.value.clone())).collect() } else { Vec::new() };
        // the comments are written with the settings of this window: the job's thread has none of its own
        let conf = tools::note_conf();
        app.spawn(title, move |stop, note| {
            tools::note_conf_set(conf);
            let all = all_targets(&paths, sub);
            let errs = write_attrs(&all, when, flags, &rows, stop, note);
            #[cfg(all(unix, not(target_os = "macos")))]
            let (refused, bad) = write_rights(&all, rights, stop);
            #[cfg(all(unix, not(target_os = "macos")))]
            let errs = [errs, bad].concat();
            #[cfg(all(unix, not(target_os = "macos")))]
            if !refused.is_empty() {
                let text = summarize_errors(errs);
                return Out::Then(Box::new(move |app: &mut App| {
                    app.reload_keep();
                    admin::report(app, text, refused);
                }));
            }
            Out::Msg(title.into(), summarize_errors(errs), true)
        });
        false
    }
}

/// The paths to change: the chosen ones, and with the subfolder check box also what lies below the folders. A link
/// below them is left out: a change would hit its target, which may lie anywhere.
fn all_targets(paths: &[PathBuf], sub: bool) -> Vec<PathBuf> {
    let mut all = Vec::new();
    for p in paths {
        all.push(p.clone());
        if sub && p.is_dir() {
            fsops::walk(p, &mut |q, _| {
                if q != p.as_path() && !q.is_symlink() {
                    all.push(q.to_path_buf());
                }
            });
        }
    }
    all
}

/// Changes the rights and the owner. What lies in a folder goes before it: the folder may be closed afterwards.
/// Returns what the administrator could still do, and all errors.
#[cfg(all(unix, not(target_os = "macos")))]
fn write_rights(all: &[PathBuf], c: rights::Change, stop: &tools::Stop) -> (Vec<admin::Op>, Vec<String>) {
    let (mut refused, mut bad) = (vec![], vec![]);
    if c.is_none() {
        return (refused, bad);
    }
    for p in all.iter().rev().take_while(|_| !stop.load(std::sync::atomic::Ordering::Relaxed)) {
        let Err(e) = c.apply(p) else { continue };
        bad.push(format!("{}: {e}", p.display()));
        if e.kind() == io::ErrorKind::PermissionDenied {
            refused.push(admin::Op::Rights(p.clone(), c));
        }
    }
    (refused, bad)
}

/// Sets the time, the flags and the plugin values of each file in turn. Returns the errors.
fn write_attrs(
    all: &[PathBuf],
    when: Option<std::time::SystemTime>,
    flags: [Option<bool>; 4],
    rows: &[(usize, String)],
    stop: &tools::Stop,
    note: &std::sync::Mutex<String>,
) -> Vec<String> {
    let mut errs = Vec::new();
    for (n, p) in all.iter().enumerate() {
        if stop.load(std::sync::atomic::Ordering::Relaxed) {
            break;
        }
        if let Ok(mut s) = note.lock() {
            *s = format!("{}/{}", n + 1, all.len());
        }
        // the time first: a file that just became read-only would refuse it
        let res = when
            .map_or(Ok(()), |t| fsops::set_mtime(p, t))
            .and_then(|_| fsops::set_attrs(p, flags))
            .and_then(|_| rows.iter().try_for_each(|(i, v)| props::set(*i, p, v)));
        if let Err(e) = res {
            errs.push(format!("{}: {e}", p.display()));
        }
    }
    errs
}

/// The first twelve errors, with a note how many more there were.
fn summarize_errors(mut errs: Vec<String>) -> String {
    let more = errs.len().saturating_sub(12);
    errs.truncate(12);
    if more > 0 {
        errs.push(format!("... (+{more})"));
    }
    errs.join("\n")
}

impl form::Tool for AttrWin {
    fn show(&mut self, app: &mut App, ctx: &egui::Context, enter: bool) -> bool {
        let de = app.de;
        let title = self.title(de);
        let saved: Vec<String> = app.set.recs(SETS).iter().filter_map(|r| r.first().cloned()).collect();
        let mut items: Vec<String> = vec![
            tr(de, "F2 Vorlagen", "F2 Presets").into(),
            tr(de, "Einstellungen speichern", "Save settings").into(),
            tr(de, "Eintrag löschen", "Delete entry").into(),
        ];
        items.extend(saved.iter().cloned());
        let item_refs: Vec<&str> = items.iter().map(String::as_str).collect();
        let valid = self.valid();
        let key = |k| ctx.input(|i| i.modifiers.alt && i.key_pressed(k));
        let keys = (key(egui::Key::Num1), key(egui::Key::Num2));
        let mut c = AttrClicks { ok: enter && valid, ..Default::default() };
        let closed = form::window(ctx, "attr", &title, 424.0, |ui| {
            self.fields(ui, de, &item_refs, valid, keys, &mut c);
        });
        let names = props::names(de, true);
        if let Some(i) = c.take {
            self.take_value(i);
        }
        self.edit_rows(&c, &names);
        if c.drop_name {
            self.naming = None;
        }
        if c.save_name && !self.save_setting(app, de) {
            return true;
        }
        if self.pick_item(app, de, &title, saved) {
            return true;
        }
        if self.act_now(app, de, &title, c.act) {
            return true;
        }
        if closed || c.cancel {
            return false;
        }
        if !c.ok {
            return true;
        }
        self.run(app)
    }
}

/// The buttons and check boxes of the attribute window as they were used this frame.
#[derive(Default)]
struct AttrClicks {
    ok: bool,
    cancel: bool,
    /// the button that does something at once
    act: Option<Act>,
    save_name: bool,
    drop_name: bool,
    /// the row whose value is taken from the first file
    take: Option<usize>,
    /// the row that gets a copy below it
    dup: Option<usize>,
    more: bool,
    fewer: bool,
}

impl AttrWin {
    /// The fields and buttons of the window, in the order they are drawn.
    fn fields(
        &mut self,
        ui: &mut egui::Ui,
        de: bool,
        item_refs: &[&str],
        valid: bool,
        keys: (bool, bool),
        c: &mut AttrClicks,
    ) {
        let names = props::names(de, true);
        let labels: Vec<&str> = names.iter().map(|(_, n)| *n).collect();
        ui.checkbox(&mut self.sub, tr(de, "Unterordner einschließen", "Include subfolders"));
        self.flags_group(ui, de);
        self.date_group(ui, de, c);
        // the F2 combo sits on the row of the plugin attributes
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.plug, tr(de, "Weitere Angaben ändern:", "Change further details:"));
            form::combo(ui, "attr_sets", &mut self.pick, item_refs, 170.0);
        });
        self.naming_row(ui, de, c);
        if self.plug {
            self.plugin_rows(ui, de, &names, &labels, c);
        }
        self.source_group(ui, de, keys, c);
        more::buttons(ui, |ui| {
            c.ok |= more::push_if(ui, valid, "OK");
            c.cancel = more::push(ui, tr(de, "Abbrechen", "Cancel"));
            if more::push(ui, tr(de, "Hilfe", "Help")) {
                c.act = Some(Act::Help);
            }
        });
    }

    /// The attribute check boxes: set, unchanged or cleared.
    fn flags_group(&mut self, ui: &mut egui::Ui, de: bool) {
        ui.group(|ui| {
            ui.set_min_width(ui.available_width());
            ui.weak(tr(de, "grau = unverändert, Haken = setzen", "grey = unchanged, tick = set"));
            // the rights say it all
            #[cfg(all(unix, not(target_os = "macos")))]
            self.rights.ui(ui, de, self.sub);
            // macOS shows read-only alone
            #[cfg(any(windows, target_os = "macos"))]
            for (i, de_label, en_label) in FLAGS.iter().filter(|f| cfg!(windows) || f.0 == 0) {
                form::tri(ui, &mut self.flags[*i], tr(de, de_label, en_label));
            }
        });
    }

    /// The date and time of the change, with the buttons that take them from the first file or from now.
    fn date_group(&mut self, ui: &mut egui::Ui, de: bool, c: &mut AttrClicks) {
        ui.group(|ui| {
            ui.set_min_width(ui.available_width());
            ui.checkbox(&mut self.set_date, tr(de, "Datum/Zeit ändern:", "Change date/time:"));
            ui.add_enabled_ui(self.set_date, |ui| {
                egui::Grid::new("attr_date").num_columns(3).show(ui, |ui| {
                    ui.label(tr(de, "Datum:", "Date:"));
                    ui.add(
                        egui::TextEdit::singleline(&mut self.date)
                            .hint_text("dd.mm.yyyy")
                            .min_size(egui::vec2(130.0, 0.0)),
                    );
                    if ui
                        .button(">>")
                        .on_hover_text(tr(de, "Datum und Zeit der ersten Datei", "Date and time of the first file"))
                        .clicked()
                    {
                        c.act = Some(Act::Stamp);
                    }
                    ui.end_row();
                    ui.label(tr(de, "Zeit:", "Time:"));
                    ui.add(
                        egui::TextEdit::singleline(&mut self.time)
                            .hint_text("hh:mm:ss")
                            .min_size(egui::vec2(130.0, 0.0)),
                    );
                    if ui.button(tr(de, "Aktuelles", "Now")).clicked() {
                        c.act = Some(Act::Now);
                    }
                    ui.end_row();
                });
            });
        });
    }

    /// The name field for a settings set that is being saved, with its save and cancel buttons.
    fn naming_row(&mut self, ui: &mut egui::Ui, de: bool, c: &mut AttrClicks) {
        if let Some(name) = self.naming.as_mut() {
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(name)
                        .hint_text(tr(de, "Name der Einstellung", "Name of the settings"))
                        .desired_width(200.0),
                );
                c.save_name = more::push(ui, tr(de, "Speichern", "Save"));
                c.drop_name = more::push(ui, tr(de, "Abbrechen", "Cancel"));
            });
        }
    }

    /// The rows of plugin attributes: source, property, value, and the buttons of each row.
    fn plugin_rows(
        &mut self,
        ui: &mut egui::Ui,
        de: bool,
        names: &[(usize, &str)],
        labels: &[&str],
        c: &mut AttrClicks,
    ) {
        ui.group(|ui| {
            for (i, row) in self.rows.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    let mut src = 0;
                    form::combo(ui, &format!("attr_src{i}"), &mut src, &[props::SOURCE], 70.0);
                    let mut cur = names.iter().position(|(p, _)| *p == row.prop).unwrap_or(0);
                    if form::combo(ui, &format!("attr_prop{i}"), &mut cur, labels, 150.0) {
                        row.prop = names[cur].0;
                    }
                    ui.add(egui::TextEdit::singleline(&mut row.value).desired_width(110.0));
                    if ui
                        .button(">>")
                        .on_hover_text(tr(
                            de,
                            "Den Wert der ersten Datei übernehmen",
                            "Take the value of the first file",
                        ))
                        .clicked()
                    {
                        c.take = Some(i);
                    }
                    if ui
                        .button("+")
                        .on_hover_text(tr(
                            de,
                            "Noch eine Zeile für dieselbe Eigenschaft",
                            "Another row for the same property",
                        ))
                        .clicked()
                    {
                        c.dup = Some(i);
                    }
                });
            }
            ui.horizontal(|ui| {
                c.more = ui.button(tr(de, "Weitere Angabe", "One more detail")).clicked();
                c.fewer = ui.button(tr(de, "Letzte Angabe weg", "Drop the last detail")).clicked();
            });
        });
    }

    /// Buttons that take the attributes of the file under the cursor of the source or the target panel.
    fn source_group(&mut self, ui: &mut egui::Ui, de: bool, keys: (bool, bool), c: &mut AttrClicks) {
        let (src_key, dst_key) = keys;
        ui.group(|ui| {
            ui.label(tr(de, "Angaben einer Datei übernehmen", "Take over the details of a file"));
            ui.horizontal(|ui| {
                if ui
                    .button(tr(de, "Unter dem Cursor, aktive Seite (1)", "Under the cursor, active side (1)"))
                    .clicked()
                    || src_key
                {
                    c.act = Some(Act::FromSrc);
                }
                if ui.button(tr(de, "Unter dem Cursor, andere Seite (2)", "Under the cursor, other side (2)")).clicked()
                    || dst_key
                {
                    c.act = Some(Act::FromDst);
                }
            });
        });
    }

    /// Reads the plugin value of the first file into row `i`.
    fn take_value(&mut self, i: usize) {
        if let (Some(p), Some(prop)) = (self.paths.first(), self.rows.get(i).map(|r| r.prop)) {
            if let Ok(md) = fs::metadata(p) {
                let v = props::get(prop, p, &md, &mut props::Cx::default()).text;
                self.rows[i].value = v;
            }
        }
    }

    /// Adds or removes plugin rows: a copy below row `dup`, a new row at the end, or the last row goes.
    fn edit_rows(&mut self, c: &AttrClicks, names: &[(usize, &str)]) {
        if let Some(i) = c.dup {
            let prop = self.rows[i].prop;
            self.rows.insert(i + 1, Row { prop, value: String::new() });
        }
        if c.more {
            self.rows.push(Row { prop: names.first().map_or(0, |n| n.0), value: String::new() });
        }
        if c.fewer {
            self.rows.pop();
        }
    }

    /// Stores the current settings under the typed name. False when no name was typed (the error is shown).
    fn save_setting(&mut self, app: &mut App, de: bool) -> bool {
        let name = self.naming.take().unwrap_or_default().trim().replace(['\t', '\n', '\r'], " ");
        if name.is_empty() {
            app.error(tr(de, "Bitte einen Namen angeben.", "Please give a name."));
            return false;
        }
        let rec = self.encode(&name);
        let mut recs = app.set.recs(SETS);
        match recs.iter().position(|r| r.first() == Some(&name)) {
            Some(i) => recs[i] = rec,
            None => recs.push(rec),
        }
        app.set.set_recs(SETS, &recs);
        app.save_conf();
        true
    }

    /// The F2 list: the caption does nothing; the other entries start a naming, a deletion or load a set.
    /// True when the window has nothing more to do this frame.
    fn pick_item(&mut self, app: &mut App, de: bool, title: &str, saved: Vec<String>) -> bool {
        match std::mem::take(&mut self.pick) {
            SAVE_ITEM => self.naming = Some(String::new()),
            DEL_ITEM => {
                if saved.is_empty() {
                    app.info(title, tr(de, "Keine Einstellungen gespeichert.", "No settings saved."));
                    return true;
                }
                app.dlg = Dlg::Choice {
                    title: tr(de, "Eintrag löschen", "Delete entry").into(),
                    options: saved,
                    then: Some(Box::new(|app: &mut App, n: usize| {
                        let mut recs = app.set.recs(SETS);
                        if n < recs.len() {
                            recs.remove(n);
                        }
                        app.set.set_recs(SETS, &recs);
                        app.save_conf();
                    })),
                };
                return true;
            }
            n if n > DEL_ITEM => {
                if let Some(rec) = app.set.recs(SETS).get(n - DEL_ITEM - 1).cloned() {
                    self.decode(&rec);
                }
            }
            _ => {}
        }
        false
    }

    /// Runs the button that was pressed at once. True when the window has nothing more to do this frame.
    fn act_now(&mut self, app: &mut App, de: bool, title: &str, act: Option<Act>) -> bool {
        match act {
            Some(a @ (Act::FromSrc | Act::FromDst)) => match cursor_of(app, a == Act::FromDst) {
                Some(p) => self.from(&p),
                None => {
                    app.info(title, tr(de, "Keine Datei unter dem Cursor.", "No file under the cursor."));
                    return true;
                }
            },
            Some(Act::Now) => {
                let now = chrono::Local::now();
                self.date = now.format("%d.%m.%Y").to_string();
                self.time = now.format("%H:%M:%S").to_string();
                self.set_date = true;
            }
            Some(Act::Stamp) => {
                if let Some((d, t)) = self.paths.first().and_then(|p| stamp_of(p)) {
                    self.date = d;
                    self.time = t;
                    self.set_date = true;
                }
            }
            Some(Act::Help) => {
                let text = tr(
                    de,
                    "Grau lässt das Attribut, Haken setzt es, leer löscht es. Datum und Zeit gelten für alle gewählten Objekte, mit Unterverzeichnissen auch darunter. Pluginattribute schreiben Eigenschaften wie den Kommentar. Einstellungen speichert und lädt die F2-Liste.",
                    "Grey leaves the attribute, tick sets it, empty clears it. Date and time apply to all chosen items, with subfolders also below them. Plugin attributes write properties such as the comment. The F2 list saves and loads settings.",
                );
                app.info(title, text);
                return true;
            }
            None => {}
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::e2e::*;
    use crate::*;
    use egui::Role;

    /// Stops the editor from starting: a program that does not exist.
    fn no_editor(r: &mut Rig) {
        r.app.opts.editor = "twin-panel-no-editor-for-tests".into();
    }

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn folders_nested_several_and_refused() {
        #[cfg(windows)]
        assert_eq!(folder_steps("a\\b/c|d").unwrap(), vec![s(&["a", "b", "c"]), s(&["d"])]);
        #[cfg(not(windows))]
        assert_eq!(folder_steps("a\\b/c|d").unwrap(), vec![s(&["a\\b", "c"]), s(&["d"])]);
        // whatever names are joined come apart again, on Linux also with "|" in them and "\" at their end
        let odd: &[&str] = if cfg!(windows) { &["a", "b c"] } else { &["x|y", "a\\", "b\\|c\\\\", "|", "e\\f\\"] };
        assert_eq!(split_bar(&join_names(&s(odd))), odd);
        #[cfg(not(windows))]
        assert_eq!(folder_steps("x\\|y|z\\\\|w\\").unwrap(), vec![s(&["x|y"]), s(&["z\\"]), s(&["w\\"])]);
        assert!(folder_steps("a||b").is_none());
        assert!(folder_steps("a/../b").is_none());
        assert_eq!(folder_steps("x:y").is_none(), cfg!(windows));
        let mut r = Rig::plain("attrdlg-folder", &[("a/", ""), ("f.txt", "f")]);
        r.on("f.txt");
        r.key(Key::F7, NONE);
        // the name under the cursor, without its extension, is typed over
        assert!(form::state::<FolderWin>(&mut r.app.dlg).is_some());
        r.text("n1|n2/n3");
        r.key(Key::Enter, NONE);
        assert!(r.calm());
        assert!(r.p("n1").is_dir() && r.p("n2/n3").is_dir());
        // a step up is refused; the window waits behind the message and comes back
        r.key(Key::F7, NONE);
        r.text("..");
        r.key(Key::Enter, NONE);
        assert_eq!(r.info().0, "Fehler");
        r.key(Key::Escape, NONE);
        assert!(!r.calm());
        r.key(Key::Escape, NONE);
        assert!(r.calm());
    }

    #[test]
    fn folder_name_is_kept_by_the_plus_button() {
        let mut r = Rig::plain("attrdlg-hist", &[("a/", "")]);
        r.key(Key::F7, NONE);
        r.text("zz1");
        r.click(Role::Button, "±", 0);
        assert_eq!(form::history(&r.app.set, "mkdir"), ["zz1"]);
        r.click(Role::Button, "±", 0);
        assert!(form::history(&r.app.set, "mkdir").is_empty());
        r.click(Role::Button, "Abbrechen", 0);
        assert!(r.calm());
    }

    #[test]
    fn new_file_is_made_and_edited() {
        let mut r = Rig::plain("attrdlg-file", &[("a/", "")]);
        no_editor(&mut r);
        r.key(Key::F4, SHIFT);
        assert!(form::state::<FileWin>(&mut r.app.dlg).is_some());
        r.text("note.txt");
        r.key(Key::Enter, NONE);
        // the editor is not there: the file is made, the error comes back and the window with it
        assert!(r.has("note.txt"));
        assert_eq!(r.info().0, "Fehler");
        r.key(Key::Escape, NONE);
        assert!(!r.calm());
        r.click(Role::Button, "Abbrechen", 0);
        assert!(r.calm());
        // a file that is there is only opened
        r.key(Key::F4, SHIFT);
        r.text("note.txt");
        r.key(Key::Enter, NONE);
        assert_eq!(r.read("note.txt"), "");
        assert_eq!(r.info().0, "Fehler");
        r.key(Key::Escape, NONE);
        r.click(Role::Button, "Abbrechen", 0);
        assert!(r.calm());
    }

    /// Closes the message that is showing, Escape keeps the window behind it open.
    fn close_message(r: &mut Rig) {
        r.key(Key::Escape, NONE);
    }

    #[test]
    fn split_combine_encode_decode_windows() {
        let body = "0123456789".repeat(300);
        let mut r = Rig::plain(
            "attrdlg-split",
            &[("src/big.bin", &body), ("parts/", ""), ("back/", ""), ("dec/", ""), ("auto/", "")],
        );
        r.go(0, "src");
        r.go(1, "parts");
        r.on("big.bin");
        r.menu("Dateien", "Datei aufspalten...");
        assert!(form::state::<Files>(&mut r.app.dlg).is_some());
        assert!(r.sees(Role::Button, "Verzeichnisbaum") && r.sees(Role::Button, "Abbrechen"));
        // a size that is not one: refused, the window waits behind the message
        r.fill(0, "viel");
        r.click(Role::Button, "OK", 0);
        assert_eq!(r.info().0, "Fehler");
        close_message(&mut r);
        assert!(!r.calm());
        // parts of 1 k into the other panel; the file is in the source folder, not the target
        r.fill(0, "1 k");
        r.click(Role::Button, "OK", 0);
        r.wait();
        assert_eq!(r.said(), (String::from("Aufspalten"), String::from("3 Teile erzeugt")));
        assert_eq!(r.names(1), ["..", "big.bin.001", "big.bin.002", "big.bin.003", "big.bin.crc"]);
        assert_eq!(std::fs::metadata(r.p("parts/big.bin.003")).unwrap().len(), 3000 - 2048);
        // "Automatisch": the parts are as big as the free space of the target, here one part
        r.menu("Dateien", "Datei aufspalten...");
        r.fill(0, AUTO);
        r.fill(1, &r.p("auto").display().to_string());
        r.click(Role::Button, "OK", 0);
        r.wait();
        assert_eq!(r.said(), (String::from("Aufspalten"), String::from("1 Teile erzeugt")));
        assert!(r.has("auto/big.bin.001") && !r.has("auto/big.bin.002"));
        // deleting the files of a fixed disk is refused; a plain folder has no files to lose
        r.menu("Dateien", "Datei aufspalten...");
        r.click(Role::CheckBox, "Zieldatenträger vorher leeren (nur Wechseldatenträger)", 0);
        r.click(Role::Button, "OK", 0);
        assert_eq!(r.info().0, "Fehler");
        close_message(&mut r);
        r.click(Role::Button, "Abbrechen", 0);
        assert!(r.calm() && r.has("parts/big.bin.001"));

        // joining: the first part or the .crc file, into the other panel
        r.key(Key::Tab, NONE);
        r.go(0, "back");
        r.on("big.bin.002");
        r.menu("Dateien", "Dateien zusammenfügen...");
        r.click(Role::Button, "OK", 0);
        assert_eq!(r.info().0, "Fehler");
        close_message(&mut r);
        r.fill(0, "big.bin.crc");
        r.click(Role::Button, "OK", 0);
        r.wait();
        assert_eq!(r.said().0, "Zusammenfügen");
        assert_eq!(r.read("back/big.bin"), body);
        // the name is taken now: never over a file that is there
        std::fs::write(r.p("back/big.bin"), "mine").unwrap();
        r.menu("Dateien", "Dateien zusammenfügen...");
        r.fill(0, "big.bin.001");
        r.click(Role::Button, "OK", 0);
        r.wait();
        assert_eq!(r.said().0, "Fehler");
        assert_eq!(r.read("back/big.bin"), "mine");

        // coding the file as text: the kind is a radio choice, the target the other panel
        r.key(Key::Tab, NONE);
        r.go(0, "src");
        r.on("big.bin");
        r.menu("Dateien", "Datei codieren...");
        r.click(Role::Button, "Abbrechen", 0);
        assert!(r.calm() && r.names(1).len() == 5);
        for (kind, ext) in [("MIME (Base64)", "b64"), ("UUE-Codierung", "uue"), ("XXE-Codierung", "xxe")] {
            r.on("big.bin");
            r.menu("Dateien", "Datei codieren...");
            r.click(Role::RadioButton, kind, 0);
            r.click(Role::Button, "OK", 0);
            r.wait();
            assert_eq!(r.said().0, "Codieren", "{kind}");
            assert!(r.has(&format!("parts/big.bin.{ext}")), "{kind}");
        }
        r.key(Key::Tab, NONE);
        for ext in ["b64", "uue", "xxe"] {
            let name = format!("big.bin.{ext}");
            // the name is taken in the source: refused
            r.go(0, "src");
            r.on(&name);
            r.menu("Dateien", "Datei decodieren...");
            r.click(Role::Button, "OK", 0);
            r.wait();
            assert_eq!(r.said().0, "Fehler", "{ext}");
            assert_eq!(r.read("src/big.bin"), body);
            let _ = std::fs::remove_file(r.p("dec/big.bin"));
            r.go(0, "dec");
            r.on(&name);
            r.menu("Dateien", "Datei decodieren...");
            r.click(Role::Button, "OK", 0);
            r.wait();
            assert_eq!(r.said().0, "Decodieren", "{ext}");
            assert_eq!(r.read("dec/big.bin"), body, "{ext}");
        }
        // with the renaming on, a taken name gets a new one
        std::fs::write(r.p("dec/big.bin"), "again").unwrap();
        r.on("big.bin.b64");
        r.menu("Dateien", "Datei decodieren...");
        r.click(Role::CheckBox, "Bei vorhandenen Dateien einen neuen Namen vergeben", 0);
        r.click(Role::Button, "OK", 0);
        r.wait();
        assert_eq!(r.said().0, "Decodieren");
        assert_eq!(r.read("dec/big (2).bin"), body);
        assert_eq!(r.read("dec/big.bin"), "again");
    }

    #[test]
    fn comment_keeps_several_lines() {
        let mut r = Rig::plain("attrdlg-comment", &[("a.txt", "a")]);
        r.on("a.txt");
        r.key(Key::Z, CTRL);
        assert!(form::state::<CommentWin>(&mut r.app.dlg).is_some());
        r.text("erste Zeile");
        r.key(Key::Enter, NONE);
        r.text("zweite Zeile");
        r.key(Key::F2, NONE);
        assert!(r.calm());
        assert_eq!(std::fs::read(r.p("descript.ion")).unwrap(), b"a.txt erste Zeile\\nzweite Zeile\x04\xc2\n");
        assert_eq!(tools::notes(&r.p(""))["a.txt"], "erste Zeile\nzweite Zeile");
        // opened again with the text; Escape keeps it as it was
        r.on("a.txt");
        r.key(Key::Z, CTRL);
        assert_eq!(form::state::<CommentWin>(&mut r.app.dlg).unwrap().text, "erste Zeile\nzweite Zeile");
        r.text("!");
        r.key(Key::Escape, NONE);
        assert_eq!(tools::notes(&r.p(""))["a.txt"], "erste Zeile\nzweite Zeile");
        // an empty comment removes the file
        r.on("a.txt");
        r.key(Key::Z, CTRL);
        form::state::<CommentWin>(&mut r.app.dlg).unwrap().text.clear();
        r.click(Role::Button, "F2 OK", 0);
        assert!(r.calm() && !r.has("descript.ion"));
    }
}

#[cfg(test)]
mod sum_tests {
    use super::*;
    use crate::e2e::*;
    use crate::*;
    use egui::Role;

    #[test]
    fn method_names_follow_the_extension() {
        assert_eq!(swap_sum_ext("d.sfv", Algo::Crc32, Algo::Md5), "d.md5");
        assert_eq!(swap_sum_ext("d.md5", Algo::Md5, Algo::Sha224), "d.sha224");
        assert_eq!(swap_sum_ext("notes", Algo::Md5, Algo::Sha1), "notes");
        assert_eq!(sum_label("sha224"), Some("SHA224"));
        assert_eq!(sum_label("txt"), None);
    }

    #[test]
    fn sums_window_one_file_then_one_per_file_then_the_question() {
        let mut r = Rig::plain("attrdlg-sums", &[("d/a.txt", "alpha"), ("d/b.txt", "beta"), ("d/sub/c.txt", "gamma")]);
        r.go(0, "d");
        r.mark(&["a.txt", "b.txt"]);
        r.menu("Dateien", "Erzeuge Prüfsummen...");
        assert_eq!(form::state::<SumWin>(&mut r.app.dlg).unwrap().path, "d.sfv");
        assert!(r.sees(Role::RadioButton, "SHA256") && !r.greyed("SHA384") && !r.greyed("SHA256"));
        assert!(r.sees(Role::CheckBox, "Namen stets als UTF-8 schreiben"));
        // the name follows the method
        r.click(Role::RadioButton, "MD5", 0);
        assert_eq!(form::state::<SumWin>(&mut r.app.dlg).unwrap().path, "d.md5");
        r.click(Role::Button, "Abbrechen", 0);
        assert!(r.calm() && !r.has("d/d.md5"));
        r.menu("Dateien", "Erzeuge Prüfsummen...");
        r.click(Role::RadioButton, "MD5", 0);
        r.click(Role::Button, "OK", 0);
        r.wait();
        assert_eq!(r.said(), ("Prüfsummen erzeugen".to_string(), "2 Dateien".to_string()));
        // Windows format: CRLF ends and "\" in the names of folders
        let sums = r.read("d/d.md5");
        assert_eq!(sums.matches("\r\n").count(), 2, "{sums}");
        assert!(sums.contains(" *a.txt\r\n") && sums.contains(" *b.txt\r\n"), "{sums}");
        // one file per file, Unix format: one file for b.txt, LF ends
        r.mark(&[]);
        r.on("b.txt");
        r.menu("Dateien", "Erzeuge Prüfsummen...");
        assert_eq!(form::state::<SumWin>(&mut r.app.dlg).unwrap().path, "b.txt.md5");
        r.click(Role::RadioButton, "CRC32 (SFV)", 0);
        r.click(Role::CheckBox, "Eine Prüfsummendatei je Datei", 0);
        r.click(Role::CheckBox, "Wie unter Unix: Zeilenenden und / in Pfaden", 0);
        r.click(Role::Button, "OK", 0);
        r.wait();
        assert_eq!(r.said(), ("Prüfsummen erzeugen".to_string(), "1 Datei".to_string()));
        let one = r.read("d/b.txt.sfv");
        assert!(one.starts_with("b.txt ") && one.ends_with("\n") && !one.contains('\r'), "{one}");
        // the name is there already: a question first, "Nein" keeps the file
        r.mark(&["a.txt", "b.txt"]);
        r.menu("Dateien", "Erzeuge Prüfsummen...");
        let win = form::state::<SumWin>(&mut r.app.dlg).unwrap();
        assert!(win.each_file && win.unix);
        r.click(Role::CheckBox, "Eine Prüfsummendatei je Datei", 0);
        r.click(Role::RadioButton, "MD5", 0);
        r.click(Role::Button, "OK", 0);
        assert!(matches!(&r.app.dlg, Dlg::Confirm { title, .. } if title == "Prüfsummen erzeugen"));
        r.click(Role::Button, "Nein", 0);
        assert!(r.calm());
        assert_eq!(r.read("d/d.md5"), sums);
    }

    #[test]
    fn check_window_lists_the_lines_and_hides_the_good_ones() {
        let mut r = Rig::plain("attrdlg-check", &[("d/a.txt", "alpha"), ("d/b.txt", "beta")]);
        r.go(0, "d");
        r.mark(&["a.txt", "b.txt"]);
        r.menu("Dateien", "Erzeuge Prüfsummen...");
        r.click(Role::Button, "OK", 0);
        r.wait();
        r.said();
        std::fs::write(r.p("d/b.txt"), "BETA!").unwrap();
        r.on("d.sfv");
        r.menu("Dateien", "Verifiziere Prüfsummen");
        r.wait();
        let w = form::state::<CheckWin>(&mut r.app.dlg).unwrap();
        assert_eq!(w.title, "CRC32: Fehler: 1");
        assert_eq!(w.v.rows, vec![(tools::Mark::Ok, "a.txt".to_string()), (tools::Mark::Bad, "b.txt".to_string())]);
        assert!(r.sees(Role::Label, "OK: a.txt") && r.sees(Role::Label, "falsche Prüfsumme: b.txt"));
        r.click(Role::CheckBox, "Nur Fehler", 0);
        assert!(!r.sees(Role::Label, "OK: a.txt") && r.sees(Role::Label, "falsche Prüfsumme: b.txt"));
        r.click(Role::Button, "Schließen", 0);
        assert!(r.calm());
        // a file that is not a checksum file: a message
        r.on("a.txt");
        r.menu("Dateien", "Verifiziere Prüfsummen");
        let (title, text) = r.said();
        assert!(title == "Prüfsummen prüfen" && text.contains(".sfv"), "{text}");
    }
}

#[cfg(test)]
mod attr_tests {
    use super::*;
    use crate::e2e::*;
    use crate::*;
    use egui::Role;

    fn blank() -> AttrWin {
        AttrWin {
            paths: Vec::new(),
            flags: [None; 4],
            sub: false,
            set_date: false,
            date: String::new(),
            time: String::new(),
            plug: false,
            rows: Vec::new(),
            pick: 0,
            naming: None,
            #[cfg(all(unix, not(target_os = "macos")))]
            rights: Default::default(),
        }
    }

    #[test]
    fn words_behind_the_command_fill_the_window() {
        let r = Rig::plain("attr-args", &[("a.txt", "1")]);
        let mut w = blank();
        assert!(!w.params(&r.app, "+f +R -a +d01.02.2020 +t03:04:05 x +q"));
        assert_eq!((w.flags, w.sub, w.set_date), ([Some(true), Some(false), None, None], true, true));
        assert_eq!((w.date.as_str(), w.time.as_str()), ("01.02.2020", "03:04:05"));
        let mut w = blank();
        assert!(w.params(&r.app, "=+h -s -f +c"));
        assert_eq!((w.flags, w.sub, w.set_date), ([None, None, Some(true), Some(false)], false, true));
        assert_eq!(w.date.len(), 10);
        assert!(!blank().params(&r.app, ""));
    }

    #[test]
    fn settings_record_round_trip_and_taking_from_a_file() {
        let mut w = blank();
        w.flags = [Some(true), None, Some(false), None];
        w.sub = true;
        w.set_date = true;
        w.date = "01.02.2020".into();
        w.time = "03:04:05".into();
        w.plug = true;
        w.rows = vec![Row { prop: props::find("Comment").unwrap(), value: "x".into() }];
        let rec = w.encode("eins");
        assert_eq!(rec[..7], ["eins", "1-0-", "1", "1", "01.02.2020", "03:04:05", "1"]);
        let mut back = blank();
        back.decode(&rec);
        assert!(back.flags == w.flags && back.sub && back.set_date && back.plug);
        assert!(back.date == w.date && back.time == w.time && back.rows == w.rows);
        // a file gives its flags and its date; the flags are all set (none is grey)
        let r = Rig::plain("attrdlg-from", &[("a.txt", "x")]);
        let mut f = blank();
        f.from(&r.p("a.txt"));
        assert!(f.flags.iter().all(|x| x.is_some()) && f.set_date);
        assert!(f.date.len() == 10 && f.time.len() == 8, "{} {}", f.date, f.time);
    }

    #[test]
    fn plugin_row_writes_the_comment_and_bad_values_are_reported() {
        let mut r = Rig::plain("attrdlg-attr", &[("d/a.txt", "alpha"), ("d/b.txt", "beta")]);
        r.go(0, "d");
        r.on("a.txt");
        r.menu("Dateien", "Dateiattribute ändern...");
        assert!(form::state::<AttrWin>(&mut r.app.dlg).is_some());
        // the plugin row writes the comment of the file; two lines stay two lines
        r.click(Role::CheckBox, "Weitere Angaben ändern:", 0);
        let comment = props::find("Comment").unwrap();
        form::state::<AttrWin>(&mut r.app.dlg).unwrap().rows.push(Row { prop: comment, value: "zwei\nZeilen".into() });
        r.click(Role::Button, "OK", 0);
        r.wait();
        assert!(r.calm());
        assert_eq!(tools::notes(&r.p("d"))["a.txt"], "zwei\nZeilen");
        // a value that is no date: the message names the file that did not take it
        r.on("b.txt");
        r.menu("Dateien", "Dateiattribute ändern...");
        r.click(Role::CheckBox, "Weitere Angaben ändern:", 0);
        let date = props::find("Modification date").unwrap();
        form::state::<AttrWin>(&mut r.app.dlg).unwrap().rows.push(Row { prop: date, value: "kaputt".into() });
        r.click(Role::Button, "OK", 0);
        r.wait();
        let (title, text) = r.said();
        assert!(title == "Attribute ändern" && text.contains("b.txt"), "{text}");
    }

    #[test]
    fn settings_sets_are_saved_loaded_and_deleted() {
        let mut r = Rig::plain("attrdlg-sets", &[("d/a.txt", "alpha")]);
        r.go(0, "d");
        r.on("a.txt");
        r.menu("Dateien", "Dateiattribute ändern...");
        {
            let w = form::state::<AttrWin>(&mut r.app.dlg).unwrap();
            w.flags = [Some(true), None, None, None];
            w.pick = SAVE_ITEM;
        }
        // a frame with the pick: the line for the name appears
        r.click(Role::CheckBox, "Unterordner einschließen", 0);
        form::state::<AttrWin>(&mut r.app.dlg).unwrap().naming = Some("eins".into());
        r.click(Role::Button, "Speichern", 0);
        assert_eq!(r.app.set.recs(SETS).iter().map(|x| x[0].clone()).collect::<Vec<_>>(), ["eins"]);
        // loaded again: the set comes back, the window keeps its place
        r.click(Role::Button, "Abbrechen", 0);
        assert!(r.calm());
        r.menu("Dateien", "Dateiattribute ändern...");
        {
            let w = form::state::<AttrWin>(&mut r.app.dlg).unwrap();
            w.flags = [None; 4];
            w.pick = DEL_ITEM + 1;
        }
        r.click(Role::CheckBox, "Unterordner einschließen", 0);
        assert_eq!(form::state::<AttrWin>(&mut r.app.dlg).unwrap().flags, [Some(true), None, None, None]);
        // deleted from the list of the combo
        {
            let w = form::state::<AttrWin>(&mut r.app.dlg).unwrap();
            w.pick = DEL_ITEM;
        }
        r.click(Role::CheckBox, "Unterordner einschließen", 0);
        assert!(matches!(&r.app.dlg, Dlg::Choice { title, .. } if title == "Eintrag löschen"));
        r.click(Role::Button, "eins", 0);
        assert!(r.app.set.recs(SETS).is_empty());
        r.click(Role::Button, "Abbrechen", 0);
        assert!(r.calm());
    }
}
