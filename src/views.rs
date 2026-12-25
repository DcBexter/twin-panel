//! The list styles besides the full one, the folder tree, the quick view, and the parts all lists share.
use super::{
    ctl, dnd, drive_caption, drive_name, egui, icon, icon_at, modes, more, mpsc, pos2, rgb, text, text_cut, thumbs, tr,
    vec2, Align2, App, Arc, Cmd, Color32, Duration, Entry, FontId, HashMap, Key, Mutex, Opts, Panel, Path, PathBuf,
    Rect, Sense, Stroke, StrokeKind, Tree, RED, ROW,
};
use crate::more::Tip as _;
use crate::raw::{At, Raw};
use egui::Role;
use rust_bausteine::look;
use std::fmt::Debug;
use std::hash::Hash;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// File types shown as pictures (thumbnails, viewer).
pub const PIC_EXT: [&str; 15] =
    ["png", "jpg", "jpeg", "gif", "bmp", "webp", "tif", "tiff", "ico", "tga", "qoi", "pnm", "pbm", "pgm", "ppm"];

thread_local! {
    /// The list rows drawn since they were last asked for: where each is and where its name ends.
    static ROWS: std::cell::RefCell<Vec<(Rect, f32)>> = const { std::cell::RefCell::new(Vec::new()) };
    /// A scroll bar has the mouse.
    static BAR_HELD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// The last press came from a finger, not from the mouse.
    static TOUCH: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub fn touch_set(t: bool) {
    TOUCH.set(t)
}

pub fn rows_take() -> Vec<(Rect, f32)> {
    ROWS.take()
}

pub fn bar_held() -> bool {
    BAR_HELD.take()
}

/// What a scroll bar covers: `vis` shown units out of `total`.
pub struct Extent {
    pub total: usize,
    pub vis: usize,
    pub horizontal: bool,
}

/// A scroll bar drawn into `track`; `pos` is the first of the shown units.
pub fn scrollbar(
    ui: &egui::Ui,
    p: &egui::Painter,
    track: Rect,
    key: impl Hash + Debug,
    pos: &mut usize,
    Extent { total, vis, horizontal }: Extent,
) {
    if total <= vis {
        return;
    }
    let span = total - vis;
    let (start, len) = if horizontal { (track.left(), track.width()) } else { (track.top(), track.height()) };
    let th = (len * vis as f32 / total as f32).max(20.0).min(len);
    let resp = ctl(ui, track, key, Sense::click_and_drag(), Role::ScrollBar, "");
    if resp.is_pointer_button_down_on() {
        BAR_HELD.set(true);
    }
    if let Some(v) = bar_pick(&resp, horizontal, (start, len, th), span) {
        *pos = v;
    }
    *pos = (*pos).min(span);
    p.rect_filled(track, 0.0, more::pal().chrome);
    let off = (len - th) * *pos as f32 / span as f32;
    let thumb = bar_thumb(track, horizontal, start + off, th);
    let color = if resp.hovered() || resp.dragged() { rgb(166, 166, 166) } else { rgb(205, 205, 205) };
    p.rect_filled(thumb, 0.0, color);
}

/// The first unit the bar points at after a click or drag; `(start, len, th)` are the track's start and length and the thumb's length.
fn bar_pick(resp: &egui::Response, horizontal: bool, (start, len, th): (f32, f32, f32), span: usize) -> Option<usize> {
    if !(resp.clicked() || resp.dragged()) {
        return None;
    }
    let q = resp.interact_pointer_pos()?;
    let q = if horizontal { q.x } else { q.y };
    let f = ((q - start - th / 2.0) / (len - th).max(1.0)).clamp(0.0, 1.0);
    Some((f * span as f32).round() as usize)
}

/// The thumb at `at` along the track, across the track's width.
fn bar_thumb(track: Rect, horizontal: bool, at: f32, th: f32) -> Rect {
    if horizontal {
        Rect::from_min_size(pos2(at, track.top() + 2.0), vec2(th, track.height() - 4.0))
    } else {
        Rect::from_min_size(pos2(track.left() + 2.0, at), vec2(track.width() - 4.0, th))
    }
}

/// Wheel steps over `area` since the last frame, in units of `unit` points (one notch = 3 rows of the full list).
pub fn wheel(ui: &egui::Ui, on: bool, area: Rect, scroll: &mut f32, unit: f32) -> isize {
    if !on || !ui.rect_contains_pointer(area) {
        return 0;
    }
    *scroll -= ui.input(|i| i.smooth_scroll_delta.y);
    let n = ((*scroll / unit * 100.0).round() / 100.0).trunc();
    *scroll -= n * unit;
    n as isize
}

/// What a click on a list row means: (mark it, open it). The right button marks when the settings say so,
/// otherwise Ctrl+click; a click on the icon `pic` can mark too, and one click can be enough to open.
pub fn clicked(ui: &egui::Ui, resp: &egui::Response, opts: &Opts, pic: Rect, name: &str) -> Option<(bool, bool)> {
    // ponytail: where the name ends is estimated from its length, not measured; a picture cell counts as a whole
    let grab =
        if pic == Rect::NOTHING { resp.rect.right() } else { pic.right() + 8.0 + name.chars().count() as f32 * 6.2 };
    ROWS.with_borrow_mut(|r| r.push((resp.rect, grab)));
    let ctrl = ui.input(|i| i.modifiers.ctrl || i.modifiers.command);
    let on_pic = opts.icons
        && opts.icon_marks
        && (!opts.touch_only || TOUCH.get())
        && resp.interact_pointer_pos().is_some_and(|q| pic.contains(q));
    let mark = if opts.rmb { resp.secondary_clicked() } else { resp.clicked() && ctrl } || (resp.clicked() && on_pic);
    let open = resp.double_clicked() || (opts.single_click && resp.clicked() && !mark);
    (resp.clicked() || resp.secondary_clicked() || resp.double_clicked()).then_some((mark, open))
}

pub fn dir_label(name: &str, opts: &Opts) -> String {
    // estimated: with both switches the separator stands inside the brackets
    let sep = if opts.slash && name != ".." { std::path::MAIN_SEPARATOR_STR } else { "" };
    if opts.brackets {
        format!("[{name}{sep}]")
    } else {
        format!("{name}{sep}")
    }
}

/// A row's icon; hidden and system files are paler or carry a red mark when the settings say so.
pub fn row_icon(p: &egui::Painter, b: Rect, e: &Entry, opts: &Opts, back: Color32, place: u8) {
    if !opts.icons {
        return;
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    let themed = !more::has_lib() && super::theme::draw(p, b, e, &opts.m, place);
    #[cfg(any(windows, target_os = "macos"))]
    let themed = false;
    if !themed {
        icon_at(p, b, more::row_pic(e, &opts.m, place), b.width() / 16.0);
    }
    more::overlay(p, b, e, &opts.m);
    if (e.hidden || e.sys) && e.name != ".." {
        if opts.dim_hidden {
            p.rect_filled(b, 0.0, back.gamma_multiply(0.5));
        }
        if opts.bang_hidden {
            text(p, b.left() + 1.0, b.center().y - 1.0, Align2::LEFT_CENTER, "!", RED);
        }
    }
}

/// One button per drive in `band`, the one of `cur` pressed; returns the drive that was chosen.
pub fn drive_buttons(
    ui: &egui::Ui,
    p: &egui::Painter,
    key: usize,
    band: Rect,
    drives: &[PathBuf],
    cur: &str,
    opts: &Opts,
) -> Option<PathBuf> {
    let black = more::pal().ink;
    let mut x = band.left() + 1.0;
    let mut chosen = None;
    for (n, d) in drives.iter().enumerate() {
        let name = drive_name(d);
        let caption = drive_caption(&name);
        let w = p.layout_no_wrap(caption.clone(), more::font(), black).size().x + 26.0;
        let reserve = if n + 1 == drives.len() { 43.0 } else { 68.0 };
        if x + w > band.right() - reserve {
            let b = Rect::from_min_size(pos2(x, band.top() + 1.0), vec2(24.0, band.height() - 2.0));
            other_drives(ui, p, key, b, &drives[n..], &mut chosen);
            break;
        }
        let b = Rect::from_min_size(pos2(x, band.top() + 1.0), vec2(w, band.height() - 2.0));
        let resp = ctl(ui, b, ("drivebtn", key, n), Sense::click(), Role::Button, &name);
        dnd::zone(b, dnd::Zone::Drive(d.clone()));
        drive_btn_paint(p, b, name == cur || resp.hovered(), &caption, opts);
        if caption != name {
            resp.clone().tip(&name);
        }
        super::drivelist::right_click(&resp, key, d);
        if resp.clicked() {
            chosen = Some(d.clone());
        }
        x += w + 1.0;
    }
    chosen
}

/// Paints one drive button: its frame (lit when it is the current or hovered drive), its icon and its caption.
fn drive_btn_paint(p: &egui::Painter, b: Rect, lit: bool, caption: &str, opts: &Opts) {
    let black = more::pal().ink;
    if lit {
        p.rect(b, 2.0, more::pal().hot, Stroke::new(1.0, more::pal().hot_edge), StrokeKind::Inside);
    } else if !opts.flat {
        p.rect_stroke(b, 2.0, Stroke::new(1.0, more::pal().edge), StrokeKind::Inside);
    }
    icon(p, drive_icon(b), if opts.m.drive_icons { 25 } else { 31 });
    text(p, b.left() + 21.0, b.center().y - 1.0, Align2::LEFT_CENTER, caption, black);
}

/// The place of the icon in a drive button or the drive box.
pub fn drive_icon(b: Rect) -> Rect {
    Rect::from_min_size(b.min + vec2(3.0, ((b.height() - 16.0) / 2.0).floor()), vec2(16.0, 16.0))
}

/// The "…" button for the drives that do not fit; its menu picks one of `rest` into `chosen`.
fn other_drives(ui: &egui::Ui, p: &egui::Painter, key: usize, b: Rect, rest: &[PathBuf], chosen: &mut Option<PathBuf>) {
    let black = more::pal().ink;
    let more_btn = ctl(ui, b, ("other_drives", key), Sense::click(), Role::Button, "…");
    text(p, b.center().x, b.center().y, Align2::CENTER_CENTER, "…", black);
    egui::Popup::menu(&more_btn).show(|ui| {
        look::menu_rows(ui, Some(more_btn.rect), |ui| {
            for root in rest {
                let resp = ui.button(drive_name(root));
                if resp.clicked() {
                    *chosen = Some(root.clone());
                }
                if resp.clicked() || super::drivelist::right_click(&resp, key, root) {
                    ui.close();
                }
            }
        })
    });
}

/// The buttons for the drive's root and the parent folder, at the right end of `band`.
pub fn nav_buttons(ui: &egui::Ui, p: &egui::Painter, key: usize, band: Rect, todo: &mut Vec<Cmd>) {
    p.vline(band.right() - 42.5, (band.top() + 2.0)..=(band.bottom() - 2.0), Stroke::new(1.0, more::pal().edge));
    let root_text = if cfg!(windows) { "\\" } else { "/" };
    for (n, (s, cmd)) in [(root_text, Cmd::Root), ("..", Cmd::Parent)].into_iter().enumerate() {
        let b = Rect::from_min_size(
            pos2(band.right() - 41.0 + n as f32 * 20.0, band.top() + 1.0),
            vec2(20.0, band.height() - 2.0),
        );
        let resp = ctl(ui, b, ("nav", key, n), Sense::click(), Role::Button, s);
        if resp.hovered() {
            p.rect(b, 2.0, more::pal().hot, Stroke::new(1.0, more::pal().hot_edge), StrokeKind::Inside);
        }
        text(p, b.center().x, b.center().y, Align2::CENTER_CENTER, s, more::pal().ink);
        if resp.clicked() {
            todo.push(cmd);
        }
    }
}

type Thumb = (PathBuf, u32, i64);

/// What is kept for a file: its small picture (with the size of the whole one when the lines below
/// ask for it), or the first lines of its text.
#[derive(Clone)]
pub enum Kept {
    Pic(egui::TextureHandle, Option<(u32, u32)>),
    Text(String),
}

/// The pass of the window that asked for a picture last. It also tells apart two orders for the same picture.
type Seen = Arc<AtomicU64>;
/// A picture to make: the file, its size and its time, the settings (None for the quick view) and when it was in view.
type Job = (Thumb, Option<Arc<thumbs::Conf>>, Seen);
/// A made picture; None = it went out of view before its turn came.
type Done = (Thumb, Option<thumbs::Got>, Seen);

/// The passes of the window so far: what is in view was asked for in this one or the one before.
fn pass(ctx: &egui::Context) -> u64 {
    ctx.cumulative_pass_nr_for(egui::ViewportId::ROOT)
}

fn in_view(seen: &Seen, now: u64) -> bool {
    seen.load(Relaxed) + 1 >= now
}

/// Small pictures of files, made in threads of their own.
#[derive(Default)]
pub struct Pics {
    map: HashMap<Thumb, (Option<Kept>, Seen)>,
    tx: Option<mpsc::Sender<Job>>,
    rx: Option<mpsc::Receiver<Done>>,
    pending: usize,
    /// the settings the kept pictures were made with
    conf: Arc<thumbs::Conf>,
}

impl Pics {
    /// The picture of `path`, at most `size` points wide and high; None while it is being made or when there is none.
    /// `conf`: the thumbnail settings (the list); without them only the picture formats read here count (the quick view).
    pub fn get(
        &mut self,
        ctx: &egui::Context,
        path: &Path,
        size: u32,
        mtime: i64,
        conf: Option<&thumbs::Conf>,
    ) -> Option<Kept> {
        self.take_done(ctx);
        if let Some(c) = conf.filter(|c| **c != *self.conf) {
            self.conf = Arc::new(c.clone());
            self.map.clear();
        }
        if self.pending > 0 {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        let key = (path.to_path_buf(), size, mtime);
        let now = pass(ctx);
        if let Some((t, seen)) = self.map.get(&key) {
            seen.store(now, Relaxed);
            return t.clone();
        }
        // ponytail: all that is out of view is dropped once 500 pictures are kept; a least-recently-used list if folders get bigger
        if self.map.len() > 500 {
            self.map.retain(|_, (_, seen)| in_view(seen, now));
        }
        if self.tx.is_none() {
            let (tx, rx) = spawn_maker(ctx.clone());
            (self.tx, self.rx) = (Some(tx), Some(rx));
        }
        let seen = Arc::new(AtomicU64::new(now));
        let job = (key.clone(), conf.map(|_| self.conf.clone()), seen.clone());
        if self.tx.as_ref().is_some_and(|tx| tx.send(job).is_ok()) {
            self.pending += 1;
        }
        self.map.insert(key, (None, seen));
        None
    }

    /// Takes in the pictures made since the last frame. One that is no longer waited for is not kept: the settings
    /// changed meanwhile, or it was dropped or forgotten.
    fn take_done(&mut self, ctx: &egui::Context) {
        let Some(rx) = &self.rx else {
            return;
        };
        while let Ok((key, got, seen)) = rx.try_recv() {
            self.pending = self.pending.saturating_sub(1);
            if !self.map.get(&key).is_some_and(|k| Arc::ptr_eq(&k.1, &seen)) {
                continue;
            }
            let Some(got) = got else {
                // asked for again when it is in view
                self.map.remove(&key);
                continue;
            };
            let kept = match got {
                thumbs::Got::Pic(im, dims) => {
                    Some(Kept::Pic(ctx.load_texture(key.0.display().to_string(), im, Default::default()), dims))
                }
                thumbs::Got::Text(t) => Some(Kept::Text(t)),
                thumbs::Got::None => None,
            };
            self.map.insert(key, (kept, seen));
        }
    }

    /// The pictures of these files are made anew when they are asked for again.
    pub fn forget(&mut self, paths: &[PathBuf]) {
        self.map.retain(|k, _| !paths.contains(&k.0));
    }
}

/// So many pictures are made at a time; a photo takes a hundred megabytes while it is read.
const MAKERS: usize = 3;

/// The pictures still to make: those that came in since the last look, and the others with the next one at the end.
type Line = Mutex<(mpsc::Receiver<Job>, Vec<Job>)>;

/// The next picture to make; it waits for one. What was asked for last comes first. None = nobody asks any more.
fn next_job(line: &Line) -> Option<Job> {
    let (jobs, todo) = &mut *line.lock().unwrap_or_else(|e| e.into_inner());
    let new: Vec<Job> = jobs.try_iter().collect();
    todo.extend(new.into_iter().rev());
    todo.pop().or_else(|| jobs.recv().ok())
}

/// The threads that make pictures: jobs come in, the made pictures go out.
fn spawn_maker(ctx: egui::Context) -> (mpsc::Sender<Job>, mpsc::Receiver<Done>) {
    let (tx, jobs) = mpsc::channel::<Job>();
    let (out, rx) = mpsc::channel();
    let line = Arc::new(Mutex::new((jobs, Vec::new())));
    // one core stays free
    for _ in 0..std::thread::available_parallelism().map_or(1, |n| (n.get() - 1).clamp(1, MAKERS)) {
        let (line, out, ctx): (Arc<Line>, _, _) = (line.clone(), out.clone(), ctx.clone());
        std::thread::spawn(move || {
            while let Some((key, conf, seen)) = next_job(&line) {
                // a broken picture must not end the thread
                let make = || thumbs::make(&key.0, key.1, conf.as_deref());
                // what was scrolled past or left is not made
                let look = in_view(&seen, pass(&ctx));
                let got = look.then(|| std::panic::catch_unwind(make).unwrap_or(thumbs::Got::None));
                if out.send((key, got, seen)).is_err() {
                    break;
                }
            }
        });
    }
    (tx, rx)
}

fn unit_uv() -> Rect {
    Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0))
}

/// The cell grid of an alternative list: cell size, cells per line and per column, and whether a scroll bar is needed.
#[derive(Clone, Copy)]
struct Grid {
    mode: u8,
    list: Rect,
    cw: f32,
    ch: f32,
    cols: usize,
    lines: usize,
    bar: bool,
}

impl Grid {
    /// The cell of entry `n` while the first shown entry is `top`.
    fn cell(&self, n: usize, top: usize) -> Rect {
        let k = n - top;
        let (cx, cy) = if self.mode == 1 { (k / self.lines, k % self.lines) } else { (k % self.cols, k / self.cols) };
        Rect::from_min_size(
            pos2(self.list.left() + cx as f32 * self.cw, self.list.top() + cy as f32 * self.ch),
            vec2(self.cw, self.ch),
        )
    }
}

fn fit_count(space: f32, one: f32) -> usize {
    ((space / one).floor() as usize).max(1)
}

/// The brief style: cells as wide as the longest name, filled column by column.
fn brief_cells(pan: &Panel, list: Rect, opts: &Opts) -> (f32, f32, usize, usize, bool) {
    let rh = opts.m.row;
    let len = pan.entries.len();
    let longest = pan.entries.longest_name();
    // ponytail: column width from the longest name's character count, not from measured text
    let cw = (longest as f32 * 6.2 * opts.m.wide + 10.0 + opts.m.name_dx).clamp(100.0, list.width().max(100.0));
    // estimated: the settings' limit is taken as points
    let cw = opts.brief_max.map_or(cw, |m| cw.min(m));
    let cols = fit_count(list.width(), cw);
    let bar = len > fit_count(list.height(), rh) * cols;
    let per = fit_count(list.height() - if bar { 17.0 } else { 0.0 }, rh);
    (cw, rh, cols, per, bar)
}

/// The thumbnail style: a picture cell with room for the lines below it.
fn thumb_cells(len: usize, list: Rect, opts: &Opts, below: f32) -> (f32, f32, usize, usize, bool) {
    let (tw, th) = opts.thumb;
    let ch = th + 22.0 + below;
    let (cols, lines) = (fit_count(list.width() - 17.0, tw + 16.0), fit_count(list.height(), ch));
    (tw + 16.0, ch, cols, lines, len > cols * lines)
}

/// The one-line style: full-width lines, one column.
fn line_cells(len: usize, list: Rect, rh: f32) -> (f32, f32, usize, usize, bool) {
    let lines = fit_count(list.height(), rh);
    let bar = len > lines;
    (list.width() - if bar { 17.0 } else { 0.0 }, rh, 1, lines, bar)
}

fn alt_grid(mode: u8, pan: &Panel, list: Rect, opts: &Opts, below: f32) -> Grid {
    let (cw, ch, cols, lines, bar) = match mode {
        1 => brief_cells(pan, list, opts),
        3 => thumb_cells(pan.entries.len(), list, opts, below),
        _ => line_cells(pan.entries.len(), list, opts.m.row),
    };
    Grid { mode, list, cw, ch, cols, lines, bar }
}

/// What the rows of an alternative list share: the painters, the list and the settings they are drawn with.
struct AltCx<'a> {
    ui: &'a egui::Ui,
    p: egui::Painter,
    pl: egui::Painter,
    i: usize,
    split: f32,
    mode: u8,
    active: bool,
    de: bool,
    opts: &'a Opts,
    place: u8,
    plain: bool,
    below: f32,
}

/// The scroll bar of an alternative list: under the list in the brief style, at its right edge otherwise.
fn alt_bar(cx: &AltCx, list: Rect, at: &mut usize, total: usize, vis: usize) {
    let track = if cx.mode == 1 {
        Rect::from_min_max(pos2(list.left(), list.bottom() - 17.0), list.max)
    } else {
        Rect::from_min_max(pos2(list.right() - 17.0, list.top()), list.max)
    };
    scrollbar(cx.ui, &cx.p, track, ("scroll", cx.i), at, Extent { total, vis, horizontal: cx.mode == 1 });
}

/// The column header: the name sorts, the comments style has a second column.
fn alt_header(cx: &AltCx, head: Rect, pan: &Panel, todo: &mut Vec<Cmd>) {
    let p = &cx.p;
    let black = more::pal().ink;
    p.rect_filled(head, 0.0, more::pal().paper);
    let b = Rect::from_min_max(head.min, pos2(cx.split, head.bottom() - 1.0));
    let resp = ctl(cx.ui, b, ("col", cx.i, 0u8), Sense::click(), Role::ColumnHeader, "Name");
    let sorted = pan.sort.0 == 0;
    if (sorted && cx.active) || resp.hovered() {
        p.rect_filled(b, 0.0, if sorted { more::pal().sorted } else { more::pal().hot });
    }
    let tx = b.left() + 2.0 + crate::modes::sort_mark(p, b.min, pan, 0);
    let y = head.top() + 10.0 + (cx.opts.m.fat / 2.0).floor();
    text(&p.with_clip_rect(b), tx, y, Align2::LEFT_CENTER, "Name", black);
    if cx.opts.m.raised {
        more::raise(p, b);
    }
    crate::modes::sort_clicks(cx.ui, &resp, cx.de, 0, pan, todo);
    if cx.mode == 2 {
        p.vline(cx.split - 0.5, (head.top() + 1.0)..=(head.bottom() - 2.0), Stroke::new(1.0, more::pal().soft));
        text(p, cx.split + 2.0, y, Align2::LEFT_CENTER, tr(cx.de, "Kommentar", "Comment"), black);
        crate::modes::edge((cx.ui, cx.i, cx.de), head, cx.split, (4, more::TAB_UNIT), todo);
    }
    p.hline(head.x_range(), head.bottom() - 0.5, Stroke::new(1.0, more::pal().edge));
}

/// One row as it is drawn and clicked: its cell, its colours and its label.
struct Row<'a> {
    c: Rect,
    e: &'a Entry,
    resp: egui::Response,
    pic: Rect,
    fill: Color32,
    color: Color32,
    label: String,
}

/// Draws one entry of an alternative list. Returns the click on it: (entry, mark it, open it).
fn alt_row(cx: &AltCx, grid: &Grid, pan: &Panel, pics: &mut Pics, n: usize, e: &Entry) -> Option<(usize, bool, bool)> {
    let opts = cx.opts;
    let rh = opts.m.row;
    let c = grid.cell(n, pan.top);
    let resp = ctl(cx.ui, c, ("row", cx.i, n), Sense::click(), Role::ListBoxOption, &e.name);
    // the pictures of the thumbnail style are no icons to mark with
    let pic = Rect::from_min_size(
        pos2(c.left() + 3.0, c.top() + ((rh - opts.m.icon) / 2.0).floor().max(0.0)),
        vec2(opts.m.icon, opts.m.icon),
    );
    let hit = clicked(cx.ui, &resp, opts, if cx.mode == 3 { Rect::NOTHING } else { pic }, &e.name)
        .map(|(mark, open)| (n, mark, open));
    let cur = cx.active && n == pan.cursor;
    let (fill, color) = more::row_colors(opts, n, e, cur && opts.look.inv_cursor);
    if fill != opts.look.back {
        cx.pl.rect_filled(c, 0.0, fill);
    }
    let label = if e.is_dir { dir_label(e.shown(), opts) } else { e.shown().to_string() };
    let row = Row { c, e, resp, pic, fill, color, label };
    if cx.mode == 3 {
        thumb_cell(cx, pan, pics, &row);
    } else {
        name_cell(cx, pan, row);
    }
    if cur && !opts.look.inv_cursor {
        cx.pl.rect_stroke(c, 0.0, Stroke::new(1.0, opts.look.cursor.unwrap_or(rgb(96, 96, 96))), StrokeKind::Inside);
    }
    hit
}

/// A thumbnail cell: the picture or the first lines of the file, then its name and the lines the settings ask for.
fn thumb_cell(cx: &AltCx, pan: &Panel, pics: &mut Pics, r: &Row) {
    let opts = cx.opts;
    let (tw, th) = opts.thumb;
    let pl = &cx.pl;
    let frame = Rect::from_min_size(pos2(r.c.left() + 8.0, r.c.top() + 2.0), vec2(tw, th));
    let kept = if cx.plain && !r.e.is_dir && thumbs::wanted(&opts.th, &r.e.name) {
        pics.get(cx.ui.ctx(), &pan.dir.at(&r.e.name), thumbs::size(opts), r.e.mtime, Some(&opts.th))
    } else {
        None
    };
    let dims = match kept {
        Some(Kept::Pic(t, d)) => {
            let s = t.resolution_vec2();
            let k = (tw / s.x.max(1.0)).min(th / s.y.max(1.0)).min(1.0);
            pl.image(t.id(), Rect::from_center_size(frame.center(), s * k), unit_uv(), Color32::WHITE);
            d
        }
        // the first lines of a text, as a sheet of paper
        Some(Kept::Text(s)) => {
            // look: a sheet of paper
            pl.rect(frame, 0.0, Color32::WHITE, Stroke::new(1.0, more::pal().soft), StrokeKind::Inside);
            pl.with_clip_rect(frame.shrink(2.0)).text(
                frame.min + vec2(3.0, 2.0),
                Align2::LEFT_TOP,
                s,
                FontId::monospace(7.0),
                // look: a sheet of paper
                Color32::BLACK,
            );
            None
        }
        None => {
            row_icon(pl, Rect::from_center_size(frame.center(), vec2(16.0, 16.0)), r.e, opts, r.fill, cx.place);
            None
        }
    };
    let clip =
        Rect::from_min_max(pos2(r.c.left() + 2.0, frame.bottom()), pos2(r.c.right() - 2.0, frame.bottom() + 20.0));
    text_cut(pl, clip, (clip.left() + 1.0, clip.center().y), &r.label, r.color);
    if cx.below > 0.0 {
        let field = |f: u8| modes::field_text(r.e, f, pan, opts);
        let under =
            pl.with_clip_rect(Rect::from_min_max(pos2(clip.left(), clip.bottom()), pos2(clip.right(), r.c.bottom())));
        for (k, l) in thumbs::lines(&opts.th, &r.e.name, dims, field).iter().enumerate() {
            text(&under, clip.left() + 1.0, clip.bottom() + k as f32 * 14.0 + 6.0, Align2::LEFT_CENTER, l, r.color);
        }
    }
}

/// A name in the brief and comments styles, with the note of the comments style and the hint when it is cut.
fn name_cell(cx: &AltCx, pan: &Panel, r: Row) {
    let opts = cx.opts;
    let pl = &cx.pl;
    let name_dx = opts.m.name_dx;
    let cy = r.c.top() + opts.m.row / 2.0 - 1.0;
    row_icon(pl, r.pic, r.e, opts, r.fill, cx.place);
    let name_end = if cx.mode == 2 { cx.split - 4.0 } else { r.c.right() - 4.0 };
    let clip = Rect::from_min_max(pos2(r.c.left() + name_dx - 1.0, r.c.top()), pos2(name_end, r.c.bottom()));
    text_cut(pl, clip, (r.c.left() + name_dx, cy), &r.label, r.color);
    if cx.mode == 2 {
        if let Some(note) = pan.notes.get(&r.e.name) {
            let clip = Rect::from_min_max(pos2(cx.split, r.c.top()), r.c.max);
            text_cut(pl, clip, (cx.split + 2.0, cy), note, r.color);
        }
    }
    if r.resp.hovered() {
        let cut = pl.layout_no_wrap(r.label.clone(), more::font(), r.color).size().x > clip.width() - 1.0;
        if let Some(t) = more::tip(r.e, pan, opts, cut) {
            more::hint(r.resp, &t);
        }
    }
}

/// The box where the cursor's name is written, in the cell `c`.
fn cursor_name_box(cx: &AltCx, c: Rect) -> Rect {
    let th = cx.opts.thumb.1;
    let name_dx = cx.opts.m.name_dx;
    match cx.mode {
        3 => Rect::from_min_max(pos2(c.left() + 2.0, c.top() + th + 1.0), pos2(c.right() - 2.0, c.top() + th + 22.0)),
        2 => Rect::from_min_max(pos2(c.left() + name_dx, c.top() - 2.0), pos2(cx.split, c.bottom() + 2.0)),
        _ => Rect::from_min_max(pos2(c.left() + name_dx, c.top() - 2.0), pos2(c.right(), c.bottom() + 2.0)),
    }
}

/// Where and how a list is drawn; `head` is where the column header goes when it is shown.
pub struct ListCx<'a> {
    pub ui: &'a egui::Ui,
    pub painter: &'a egui::Painter,
    pub i: usize,
    pub head: Option<Rect>,
    pub list: Rect,
    pub active: bool,
    pub de: bool,
    pub idle: bool,
    pub opts: &'a Opts,
}

/// The brief (1), comments (2) and thumbnail (3) lists.
/// Returns like the full list: the row the mouse chose (row, mark it, open it) and where the cursor's name is written.
pub fn alt_list(
    &ListCx { ui, painter, i, head, list, active, de, idle, opts }: &ListCx,
    pan: &mut Panel,
    pics: &mut Pics,
    todo: &mut Vec<Cmd>,
) -> (Option<(usize, bool, bool)>, Option<Rect>) {
    let mode = pan.mode;
    let split = if mode == 2 { more::comment_x(opts, list) } else { list.right() };
    let p = painter.clone();
    let cx = AltCx {
        ui,
        pl: p.with_clip_rect(list),
        p,
        i,
        split,
        mode,
        active,
        de,
        opts,
        place: more::place(pan),
        plain: pan.remote.is_none() && pan.zip.is_none(),
        below: thumbs::rows(&opts.th) as f32 * 14.0,
    };

    if let Some(head) = head {
        alt_header(&cx, head, pan, todo);
    }
    cx.p.rect_filled(list, 0.0, opts.look.back);
    cx.p.hline(list.x_range(), list.bottom() + 0.5, Stroke::new(1.0, more::pal().soft));
    ctl(
        ui,
        list,
        ("list", i),
        Sense::hover(),
        Role::ListBox,
        if i == 0 { tr(de, "LINKS ", "LEFT ") } else { tr(de, "RECHTS ", "RIGHT ") },
    );

    let len = pan.entries.len();
    let grid = alt_grid(mode, pan, list, opts, cx.below);
    // the brief style fills column by column and scrolls sideways, the others line by line
    let unit = if mode == 1 { grid.lines } else { grid.cols };
    pan.rows = grid.cols * grid.lines;
    pan.grid = match mode {
        1 => (1, grid.lines, grid.lines),
        3 => (grid.cols, 1, grid.cols),
        _ => (1, 0, 1),
    };
    let max_top = len.saturating_sub(pan.rows).div_ceil(unit) * unit;
    pan.top = (pan.top / unit * unit).min(max_top);

    let mut hit = None;
    for (n, e) in pan.entries.iter().enumerate().skip(pan.top).take(pan.rows) {
        hit = alt_row(&cx, &grid, pan, pics, n, e).or(hit);
    }

    // one wheel notch: three lines of text, or one column, or one line of pictures
    let notch = if mode == 2 { opts.m.row } else { 3.0 * opts.m.row };
    let n = wheel(ui, idle, list, &mut pan.scroll, notch);
    let mut at = ((pan.top / unit) as isize + n).clamp(0, (max_top / unit) as isize) as usize;
    if grid.bar {
        alt_bar(&cx, list, &mut at, len.div_ceil(unit), pan.rows / unit);
    }
    pan.top = at * unit;

    let shown = pan.cursor >= pan.top && pan.cursor < pan.top + pan.rows;
    let name = shown.then(|| cursor_name_box(&cx, grid.cell(pan.cursor, pan.top)));
    (hit, name)
}

/// One folder-tree row: its box, its top and height, and the indent `x` of its mark.
#[derive(Clone, Copy)]
struct TreeRow {
    row: Rect,
    y: f32,
    rh: f32,
    x: f32,
}

/// Draws one folder-tree row: the plus or minus box, the folder icon and the name.
fn tree_row_paint(pa: &egui::Painter, t: TreeRow, open: bool, name: &str, cur: bool) {
    let black = more::pal().ink;
    // the little box: minus = opened, plus = closed
    let mark = Rect::from_min_size(pos2(t.x, t.y + ((t.rh - 9.0) / 2.0).floor()), vec2(9.0, 9.0));
    pa.rect_stroke(mark, 0.0, Stroke::new(1.0, more::pal().edge), StrokeKind::Inside);
    let (mx, my) = (mark.center().x, mark.center().y);
    pa.hline((mark.left() + 2.0)..=(mark.right() - 2.0), my, Stroke::new(1.0, black));
    if !open {
        pa.vline(mx, (mark.top() + 2.0)..=(mark.bottom() - 2.0), Stroke::new(1.0, black));
    }
    icon(pa, Rect::from_min_size(pos2(t.x + 12.0, t.y + ((t.rh - 16.0) / 2.0).floor()), vec2(16.0, 16.0)), 23);
    text(&pa.with_clip_rect(t.row), t.x + 30.0, t.y + t.rh / 2.0 - 1.0, Align2::LEFT_CENTER, name, black);
    if cur {
        pa.rect_stroke(t.row, 0.0, Stroke::new(1.0, rgb(96, 96, 96)), StrokeKind::Inside);
    }
}

/// How a folder tree reacts: it has the focus, the wheel moves it, and the height of a row.
pub struct TreeCx {
    pub active: bool,
    pub wheel_on: bool,
    pub rh: f32,
}

/// The folder tree of a window, moved by its clicks and keys: the arrows and paging always; Home, End and Left/Right
/// only while no text is typed. The rows are as high as the font needs.
pub fn tree_box(ui: &egui::Ui, area: Rect, tree: &mut Tree, hidden: bool, typing: bool) {
    let rh = ui.fonts_mut(|f| f.row_height(&more::font())).ceil().max(ROW);
    let cx = TreeCx { active: true, wheel_on: true, rh };
    let (click, toggle) = tree_ui(ui, ui.painter(), ("tree", 9usize), area, tree, cx);
    if let Some(n) = click.or(toggle) {
        tree.cur = n;
    }
    if let Some(n) = toggle {
        tree.toggle(n, hidden);
    }
    let text_keys = [Key::Home, Key::End, Key::ArrowLeft, Key::ArrowRight];
    let moves = [Key::ArrowUp, Key::ArrowDown, Key::PageUp, Key::PageDown];
    for k in moves.into_iter().chain(text_keys.into_iter().filter(|_| !typing)) {
        if ui.input(|i| i.key_pressed(k)) {
            tree.key(k, hidden);
        }
    }
}

/// The folder tree in `area`. Returns the row that was clicked and the row whose branch was opened or closed.
pub fn tree_ui(
    ui: &egui::Ui,
    p: &egui::Painter,
    key: impl Hash + Debug + Copy,
    area: Rect,
    tree: &mut Tree,
    TreeCx { active, wheel_on, rh }: TreeCx,
) -> (Option<usize>, Option<usize>) {
    p.rect_filled(area, 0.0, more::pal().paper);
    let vis = ((area.height() / rh).floor() as usize).max(1);
    let len = tree.rows.len();
    // a new tree does not know its height yet: bring the cursor into view on the first draw
    let first = tree.vis == 0;
    tree.vis = vis;
    if first {
        tree.reveal();
    }
    tree.top = tree.top.min(len.saturating_sub(vis));
    let right = area.right() - if len > vis { 17.0 } else { 0.0 };
    ctl(ui, area, (key, "tree"), Sense::hover(), Role::Tree, "");
    let (mut click, mut toggle) = (None, None);
    let pa = p.with_clip_rect(area);
    for (n, (path, depth, open)) in tree.rows.iter().enumerate().skip(tree.top).take(vis) {
        let y = area.top() + (n - tree.top) as f32 * rh;
        let row = Rect::from_min_max(pos2(area.left(), y), pos2(right, y + rh));
        let name = match path.file_name() {
            Some(f) => f.text(),
            None => path.text(),
        };
        let resp = ctl(ui, row, (key, "row", n), Sense::click(), Role::TreeItem, &name);
        dnd::zone(row, dnd::Zone::Dir(path.clone()));
        let x = area.left() + 3.0 + *depth as f32 * 14.0;
        tree_row_paint(&pa, TreeRow { row, y, rh, x }, *open, &name, active && n == tree.cur);
        let on_mark = resp.interact_pointer_pos().is_some_and(|q| q.x >= x - 2.0 && q.x < x + 12.0);
        if resp.double_clicked() || (resp.clicked() && on_mark) {
            toggle = Some(n);
        } else if resp.clicked() {
            click = Some(n);
        }
    }
    let n = wheel(ui, wheel_on, area, &mut tree.scroll, rh);
    tree.top = (tree.top as isize + n).clamp(0, len.saturating_sub(vis) as isize) as usize;
    if len > vis {
        let track = Rect::from_min_max(pos2(right, area.top()), area.max);
        scrollbar(ui, p, track, (key, "scroll"), &mut tree.top, Extent { total: len, vis, horizontal: false });
    }
    (click, toggle)
}

impl App {
    /// Once a frame, after the lists were drawn: whether a finger or the mouse was used last.
    pub fn touch_frame(&mut self, ctx: &egui::Context) {
        // a finger or the mouse: what pressed last
        let touch = ctx.input(|i| {
            let began = |e: &egui::Event| matches!(e, egui::Event::Touch { phase: egui::TouchPhase::Start, .. });
            let pressed = |e: &egui::Event| matches!(e, egui::Event::PointerButton { pressed: true, .. });
            if i.events.iter().any(began) {
                Some(true)
            } else {
                i.events.iter().any(pressed).then_some(false)
            }
        });
        if let Some(t) = touch {
            touch_set(t);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One pass of the window in which `names` are in view; how many of them are kept or waited for already.
    fn show(ctx: &egui::Context, pics: &mut Pics, names: &[PathBuf]) -> usize {
        let mut known = 0;
        let mut out = ctx.run_ui(Default::default(), |ui| {
            for n in names {
                known += pics.map.contains_key(&(n.clone(), 64, 0)) as usize;
                pics.get(ui.ctx(), n, 64, 0, None);
            }
        });
        out.textures_delta.clear();
        known
    }

    #[test]
    fn only_thumbnails_in_view_are_made_and_kept() {
        let dir = std::env::temp_dir().join(format!("twin-panel-pics-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // big enough to keep the threads busy while the rest is asked for and left
        let big: Vec<PathBuf> = (0..MAKERS).map(|n| dir.join(format!("big{n}.png"))).collect();
        image::RgbImage::new(5000, 5000).save(&big[0]).unwrap();
        for b in &big[1..] {
            std::fs::copy(&big[0], b).unwrap();
        }
        let names = |a: usize, b: usize| (a..b).map(|n| dir.join(format!("{n}.png"))).collect::<Vec<_>>();
        let (ctx, mut pics) = (egui::Context::default(), Pics::default());
        show(&ctx, &mut pics, &big);
        show(&ctx, &mut pics, &names(0, 50));
        for _ in 0..3 {
            show(&ctx, &mut pics, &[]);
        }
        let t = std::time::Instant::now();
        while pics.pending > 0 {
            assert!(t.elapsed() < Duration::from_secs(60));
            std::thread::sleep(Duration::from_millis(5));
            pics.take_done(&ctx);
        }
        // a thread that began late may have made a few
        assert!(pics.map.len() < 25, "{} of a folder that was left", pics.map.len());

        // what is in view stays, however much is scrolled past beside it
        let view = names(0, 10);
        show(&ctx, &mut pics, &view);
        for n in 1..20 {
            let mut all = view.clone();
            all.extend(names(n * 100, n * 100 + 100));
            assert_eq!(show(&ctx, &mut pics, &all), 10);
            assert!(pics.map.len() <= 611, "{}", pics.map.len());
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
