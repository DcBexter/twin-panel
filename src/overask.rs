//! The questions of a running job: a target that exists (with both files side by side), a failure, and the rest.
use super::{attrdlg, dialogs, egui, fsops, mech, more, own_words, thumbs, tr, App, Busy, Dlg, Path, PathBuf};
use crate::raw::Raw;
use rust_bausteine::look::step;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{mpsc, Arc};
use std::time::SystemTime;

/// The side of the small pictures.
const PIC: u32 = 72;

/// Both files of an overwrite question, and what the window finds out about them meanwhile.
pub struct Pair {
    /// none = the new file comes out of an archive
    src: Option<PathBuf>,
    dst: PathBuf,
    /// size and time: the existing file, then the new one
    info: [(u64, Option<SystemTime>); 2],
    /// the field for another name
    name: String,
    bad: bool,
    /// the target can grow: it is a file of its own, not a link and not protected
    grows: bool,
    pics: Option<mpsc::Receiver<(usize, egui::ColorImage)>>,
    shown: [Option<egui::TextureHandle>; 2],
    check: Option<Check>,
}

/// The comparison of both files, in a thread of its own.
struct Check {
    stop: Arc<AtomicBool>,
    rx: mpsc::Receiver<Result<bool, String>>,
    end: Option<Result<bool, String>>,
}

impl Drop for Check {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
    }
}

impl Pair {
    pub fn new(src: Option<PathBuf>, dst: PathBuf, new: (u64, Option<SystemTime>)) -> Pair {
        let md = std::fs::symlink_metadata(&dst);
        let old = md.as_ref().map(|m| (m.len(), m.modified().ok())).unwrap_or_default();
        let free = fsops::free_name(&dst);
        let [ro, _, hid, sys] = fsops::get_attrs(&dst);
        Pair {
            grows: src.is_some() && md.is_ok_and(|m| m.is_file()) && !(ro || hid || sys),
            name: free.file_name().unwrap_or_default().text(),
            src,
            dst,
            info: [old, new],
            bad: false,
            pics: None,
            shown: [None, None],
            check: None,
        }
    }

    /// Starts making the pictures once, and takes in what is finished.
    fn pictures(&mut self, ctx: &egui::Context, th: &thumbs::Conf) {
        let (dst, src) = (self.dst.clone(), self.src.clone());
        let rx = self.pics.get_or_insert_with(|| {
            let (tx, rx) = mpsc::channel();
            let (ctx, th) = (ctx.clone(), th.clone());
            std::thread::spawn(move || {
                for (n, p) in [Some(dst), src].into_iter().enumerate() {
                    if let thumbs::Got::Pic(im, _) = p.map_or(thumbs::Got::None, |p| thumbs::make(&p, PIC, Some(&th))) {
                        let _ = tx.send((n, im));
                        ctx.request_repaint();
                    }
                }
            });
            rx
        });
        while let Ok((n, im)) = rx.try_recv() {
            self.shown[n] = Some(ctx.load_texture(format!("overask{n}"), im, egui::TextureOptions::LINEAR));
        }
    }

    /// One of the two files: picture, folder and name, size and time; the newer and the bigger one say so.
    fn file(&self, ui: &mut egui::Ui, de: bool, n: usize, fmt: &mech::Fmt) {
        let other = self.info[1 - n];
        ui.horizontal(|ui| {
            if let Some(t) = &self.shown[n] {
                ui.add(egui::Image::new(t).max_size(egui::Vec2::splat(PIC as f32)));
            }
            ui.vertical(|ui| {
                ui.strong(if n == 0 { tr(de, "Vorhanden:", "Existing:") } else { tr(de, "Neu:", "New:") });
                let path = if n == 0 { Some(self.dst.as_path()) } else { self.src.as_deref() };
                let text =
                    path.map_or_else(|| tr(de, "(aus dem Archiv)", "(from the archive)").to_string(), |p| p.text());
                // whole: the name is at the end, and it is what the question is about
                ui.add(egui::Label::new(text).wrap());
                ui.label(facts(de, self.info[n], other, fmt));
            });
        });
    }

    /// The comparison by content: its button, or what it found.
    fn compare(&mut self, ui: &mut egui::Ui, de: bool) {
        let Some(src) = &self.src else { return };
        let Some(c) = &mut self.check else {
            if ui.button(tr(de, "Inhalt vergleichen", "Compare contents")).clicked() {
                let (tx, rx) = mpsc::channel();
                let stop = Arc::new(AtomicBool::new(false));
                let (a, b, s, ctx) = (src.clone(), self.dst.clone(), stop.clone(), ui.ctx().clone());
                std::thread::spawn(move || {
                    let _ = tx.send(fsops::same_bytes_until(&a, &b, &s).map_err(|e| e.to_string()));
                    ctx.request_repaint();
                });
                self.check = Some(Check { stop, rx, end: None });
            }
            return;
        };
        if c.end.is_none() {
            c.end = c.rx.try_recv().ok();
        }
        ui.label(match &c.end {
            None => tr(de, "wird verglichen...", "comparing...").into(),
            Some(Ok(true)) => tr(de, "Der Inhalt ist gleich.", "The contents are the same.").into(),
            Some(Ok(false)) => tr(de, "Der Inhalt ist verschieden.", "The contents differ.").into(),
            Some(Err(e)) => own_words(e, de),
        });
    }
}

/// The size and time line of a file; the bigger and the newer one of the two say so.
fn facts(
    de: bool,
    (len, time): (u64, Option<SystemTime>),
    other: (u64, Option<SystemTime>),
    fmt: &mech::Fmt,
) -> String {
    let mut line = format!("{} Bytes", mech::thousands(len, fmt));
    if len > other.0 {
        line += tr(de, " (größer)", " (bigger)");
    }
    if let Some(t) = time {
        if let Ok(t) = jiff::ZonedDateTime::try_from(t) {
            line += &format!(",  {}", t.strftime("%d.%m.%Y %H:%M:%S"));
        }
        if other.1.is_some_and(|o| t > o) {
            line += tr(de, " (neuer)", " (newer)");
        }
    }
    line
}

/// What was clicked: yes or no (and for all), a rule for all, another name, or something added to the target.
enum Click {
    Plain(bool, bool),
    Rule(u8),
    Name(String),
    Add(u8),
}

/// A row of buttons; what the clicked one stands for.
fn row(ui: &mut egui::Ui, items: Vec<(&str, Click)>, got: &mut Option<Click>) {
    ui.horizontal_wrapped(|ui| {
        for (label, click) in items {
            if more::push(ui, label) {
                *got = Some(click);
            }
        }
    });
}

/// The open question of a job with its answers.
pub fn show(ui: &mut egui::Ui, de: bool, job: &mut fsops::Job, th: &thumbs::Conf, fmt: &mech::Fmt) {
    let Some(path) = job.ask.clone() else { return };
    let mut got = None;
    ui.separator();
    if job.why == 7 {
        failed(ui, de, job, &path, &mut got);
    } else {
        let (ask, yes) = dialogs::job_question(de, job.why);
        ui.label(ask);
        match &mut job.pair {
            Some(p) => {
                p.pictures(ui.ctx(), th);
                for n in 0..2 {
                    ui.add_space(step::S);
                    p.file(ui, de, n, fmt);
                }
                ui.add_space(step::S);
            }
            None => {
                ui.add(egui::Label::new(path.text()).wrap());
            }
        }
        let items = vec![
            (yes, Click::Plain(true, false)),
            (tr(de, "Alle", "All"), Click::Plain(true, true)),
            (tr(de, "Überspringen", "Skip"), Click::Plain(false, false)),
            (tr(de, "Alle überspringen", "Skip all"), Click::Plain(false, true)),
        ];
        row(ui, items, &mut got);
        if let Some(p) = &mut job.pair {
            more_answers(ui, de, p, &mut got);
        }
    }
    match got {
        Some(Click::Plain(yes, all)) => job.answer(yes, all),
        Some(Click::Rule(over)) => job.answer_rule(over),
        Some(Click::Name(n)) => job.answer_name(&n),
        Some(Click::Add(a)) => job.answer_add(a),
        None => {}
    }
}

fn failed(ui: &mut egui::Ui, de: bool, job: &fsops::Job, path: &Path, got: &mut Option<Click>) {
    ui.label(tr(de, "Das ging nicht:", "This did not work:"));
    ui.add(egui::Label::new(path.text()).wrap());
    ui.add(egui::Label::new(own_words(&job.err_text, de)).wrap());
    let items = vec![
        (tr(de, "Wiederholen", "Retry"), Click::Plain(true, false)),
        (tr(de, "Überspringen", "Skip"), Click::Plain(false, false)),
        (tr(de, "Alle Fehler überspringen", "Skip all errors"), Click::Plain(false, true)),
    ];
    row(ui, items, got);
}

/// The answers beyond yes and no: rules for the rest of the job, another name, adding, comparing.
fn more_answers(ui: &mut egui::Ui, de: bool, p: &mut Pair, got: &mut Option<Click>) {
    ui.label(tr(de, "Für alle weiteren dieses Vorgangs:", "For all others of this run:"));
    let rules = vec![
        (tr(de, "Ältere ersetzen", "Replace older"), Click::Rule(3)),
        (tr(de, "Kleinere ersetzen", "Replace smaller"), Click::Rule(6)),
        (tr(de, "Größere ersetzen", "Replace bigger"), Click::Rule(7)),
        (tr(de, "Neue umbenennen", "Rename new"), Click::Rule(4)),
        (tr(de, "Vorhandene umbenennen", "Rename existing"), Click::Rule(5)),
    ];
    row(ui, rules, got);
    ui.horizontal(|ui| new_name(ui, de, p, got));
    ui.horizontal(|ui| add_on(ui, de, p, got));
}

/// The field for another name and its button.
fn new_name(ui: &mut egui::Ui, de: bool, p: &mut Pair, got: &mut Option<Click>) {
    ui.label(tr(de, "Neuer Name:", "New name:"));
    let color = p.bad.then_some(ui.visuals().error_fg_color);
    let te = ui.add(egui::TextEdit::singleline(&mut p.name).desired_width(240.0).text_color_opt(color));
    p.bad &= !te.changed();
    let enter = te.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
    if more::push(ui, tr(de, "Umbenennen", "Rename")) || enter {
        let n = p.name.trim();
        if n.is_empty() || n.contains(std::path::is_separator) || !attrdlg::ok_step(n) {
            p.bad = true;
        } else {
            *got = Some(Click::Name(n.to_string()));
        }
    }
}

/// Adding to the existing file, where it can grow, and the comparison.
fn add_on(ui: &mut egui::Ui, de: bool, p: &mut Pair, got: &mut Option<Click>) {
    if p.grows {
        if more::push(ui, tr(de, "Anhängen", "Append")) {
            *got = Some(Click::Add(fsops::APPEND));
        }
        // a copy that broke off
        if p.info[0].0 > 0 && p.info[0].0 < p.info[1].0 && more::push(ui, tr(de, "Rest ergänzen", "Add the rest")) {
            *got = Some(Click::Add(fsops::RESUME));
        }
    }
    p.compare(ui, de);
}

/// Whether work is under way that would be lost, in front or in the background.
pub fn working(app: &App) -> bool {
    let mut threads = app.busy.iter().chain(&app.x.checks_bg).chain(&app.x.ftp_bg);
    app.job.is_some() || !app.bg.is_empty() || threads.any(|b| !b.reads)
}

/// The window is to close while jobs are under way: it stays, and `leave` asks. A minimized one comes back for that.
pub fn hold(app: &mut App, ctx: &egui::Context) {
    // the new version is starting and this one closes by itself: nothing asks and nothing is vetoed
    if app.x.update.updater.replaced() || !working(app) {
        return;
    }
    let (close, small) = ctx.input(|i| (i.viewport().close_requested(), i.viewport().minimized));
    if close {
        ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        app.x.quit = true;
        if small == Some(true) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        }
    }
}

/// The program is to end while jobs are under way: that needs a yes, for it ends them as well.
pub fn leave(app: &mut App, ctx: &egui::Context) {
    if !app.x.quit || app.x.update.updater.replaced() {
        return;
    }
    let de = app.de;
    if !working(app) && !matches!(app.dlg, Dlg::None) {
        app.x.quit = false; // the jobs ended meanwhile, and one has something to say
        return;
    }
    let (mut end, mut stay) = (!working(app), false);
    let shown = more::modal(ctx, "quit").show(ctx, |ui| {
        ui.set_max_width(420.0);
        more::title(ui, tr(de, "Programm beenden", "Quit the program"));
        ui.label(tr(
            de,
            "Es laufen noch Dateivorgänge. Wirklich abbrechen und beenden? Was schon fertig ist, bleibt.",
            "File operations are still running. Really cancel them and quit? What is done already stays.",
        ));
        ui.horizontal(|ui| {
            end |= more::push(ui, tr(de, "Beenden", "Quit"));
            stay = more::push(ui, tr(de, "Weiterarbeiten", "Keep working"));
        });
    });
    app.x.quit = !(end || stay || shown.should_close());
    if end {
        app.job = None;
        app.bg.clear();
        let behind = app.x.checks_bg.drain(..).chain(app.x.ftp_bg.drain(..));
        Busy::end_all(app.busy.take().into_iter().chain(behind).collect());
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }
}
