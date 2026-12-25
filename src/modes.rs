//! Columns of the user's own, view modes, and the rules that pick a view mode by folder.
//! The settings pages keep them as lists of records (see `conf::Settings::recs`):
//! "cols":  title, then per column caption, width, right-aligned, field
//! "modes": title, view, order, descending, further orders, tab colour, background, background 2, commands, priority, tab symbol
//! "rules": title, view mode, then per sub-rule folder, file types
use super::{
    arrow, cmds, conf, ctl, egui, mech, more, pos2, rgb, sys, text, text_cut, tr, vec2, views, Align2, App, Cmd,
    Color32, Entry, HashMap, Opts, Panel, Path, Rect, Sense, Stroke, StrokeKind, TOOLS,
};
use crate::raw::{At, Raw};
use rust_bausteine::look;
use std::cmp::Ordering;

/// The switch that lets the rules pick a view mode for every folder.
pub const AUTO: &str = "automodus.bei_verzeichniswechsel_autom";

/// What a column of the user's own can show.
pub const FIELDS: &[(&str, &str)] = &[
    ("Größe", "Size"),
    ("Datum und Zeit", "Date and time"),
    ("Attribute", "Attributes"),
    ("Kommentar", "Comment"),
    ("Größe in Bytes", "Size in bytes"),
    ("Größe in kB", "Size in kB"),
    ("Größe in MB", "Size in MB"),
    ("Datum", "Date"),
    ("Zeit", "Time"),
    ("Erstellt", "Created"),
    ("Letzter Zugriff", "Last access"),
    ("Erweiterung", "Extension"),
    ("Name ohne Erweiterung", "Name without extension"),
    ("Voller Pfad", "Full path"),
    ("Länge des Namens", "Length of the name"),
    ("Länge des Pfads", "Length of the path"),
    ("Bildgröße", "Image size"),
    ("Programmversion", "Program version"),
    ("Ordner", "Folder"),
    ("Ziel des Links", "Target of the link"),
    #[cfg(all(unix, not(target_os = "macos")))]
    ("Besitzer", "Owner"),
    #[cfg(all(unix, not(target_os = "macos")))]
    ("Gruppe", "Group"),
];
/// The fields that cost a look into each file: width and height of a picture, the version of a program.
pub const DIMS: u8 = 16;
const VERSION: u8 = 17;
const LINK: u8 = 19;
const OWNER: u8 = 20;
const GROUP: u8 = 21;
/// A column with a text of its own that names fields in brackets.
pub const TEXT: u8 = 255;

/// The field a name in brackets stands for.
fn named(n: &str) -> Option<u8> {
    let n = n.to_lowercase();
    FIELDS.iter().position(|f| f.0.to_lowercase() == n || f.1.to_lowercase() == n).map(|k| k as u8)
}

/// A text with its fields filled in: "[Größe] vom [Datum]". Brackets around anything else stay.
pub fn fill(line: &str, field: impl Fn(u8) -> String) -> String {
    let (mut out, mut rest) = (String::new(), line);
    while let Some((head, tail)) = rest.split_once('[') {
        out += head;
        match tail.split_once(']').and_then(|(n, after)| Some((named(n)?, after))) {
            Some((f, after)) => {
                out += &field(f);
                rest = after;
            }
            None => {
                out.push('[');
                rest = tail;
            }
        }
    }
    out + rest
}

/// Whether the text has the field `f` in it.
pub fn names(text: &str, f: u8) -> bool {
    let hit = std::cell::Cell::new(false);
    fill(text, |k| {
        hit.set(hit.get() || k == f);
        String::new()
    });
    hit.get()
}

/// The further orders a view mode can name, as written in its field: a minus in front turns one round.
pub const ORDERS: [&str; 4] = ["name", "ext", "size", "date"];

#[derive(Clone, PartialEq)]
pub struct Col {
    pub cap: String,
    pub width: f32,
    pub right: bool,
    pub field: u8,
    /// what the column shows with `TEXT` as its field
    pub text: String,
}

impl Col {
    fn asks(&self, f: u8) -> bool {
        self.field == f || (self.field == TEXT && names(&self.text, f))
    }

    /// The field that decides the order; of a text the first one in it.
    fn order(&self) -> u8 {
        if self.field != TEXT {
            return self.field;
        }
        let first = std::cell::Cell::new(None);
        fill(&self.text, |k| {
            first.set(first.get().or(Some(k)));
            String::new()
        });
        first.get().unwrap_or(12)
    }
}

/// The order of a panel as the settings file keeps it: "2-,1+".
pub fn order_text(p: &Panel) -> String {
    let one = |o: &(u8, bool)| format!("{}{}", o.0, if o.1 { '-' } else { '+' });
    std::iter::once(&p.sort).chain(&p.x.more).map(one).collect::<Vec<_>>().join(",")
}

pub fn order_read(p: &mut Panel, v: &str) {
    let one = |t: &str| Some((t.get(..t.len() - 1)?.parse::<u8>().ok().filter(|m| *m < 40)?, t.ends_with('-')));
    let mut all = v.split(',').filter(|t| t.len() > 1).filter_map(one).take(8);
    if let Some(first) = all.next() {
        (p.sort, p.x.more) = (first, all.collect());
    }
}

#[derive(Clone, Default, PartialEq)]
pub struct Mode {
    pub title: String,
    /// 0 unchanged, 1 brief, 2 full, 3 comments, 4 thumbnails, 5 the folder tree, 6.. = a set of columns
    pub view: usize,
    /// 0 unchanged, then name, extension, size, date, unsorted
    pub sort: u8,
    pub desc: bool,
    /// orders that decide between rows the first order leaves equal
    pub more: Vec<(u8, bool)>,
    pub tab: Option<Color32>,
    pub back: Option<Color32>,
    pub back2: Option<Color32>,
    /// commands run when the mode is put on, between commas
    pub cmds: String,
    /// the tab colour shows on the open tab too
    pub prio: bool,
    /// 0 = none, else the number of a button picture plus one
    pub icon: u8,
}

#[derive(Clone, Default, PartialEq)]
pub struct Rule {
    pub mode: usize,
    /// folder pattern and file types; one sub-rule that fits is enough
    pub subs: Vec<(String, String)>,
}

#[derive(Clone, Default, PartialEq)]
pub struct Views {
    pub sets: Vec<(String, Vec<Col>)>,
    /// the first one is the default mode
    pub modes: Vec<Mode>,
    pub rules: Vec<Rule>,
    pub auto: bool,
}

fn orders(s: &str) -> Vec<(u8, bool)> {
    s.split([',', ';', ' '])
        .filter_map(|t| {
            let t = t.trim().to_lowercase();
            let (desc, name) = match t.strip_prefix('-') {
                Some(n) => (true, n.to_string()),
                None => (false, t),
            };
            ORDERS.iter().position(|o| *o == name).map(|n| (n as u8, desc))
        })
        .take(4)
        .collect()
}

pub fn parse(s: &conf::Settings) -> Views {
    let txt = |r: &[String], n: usize| r.get(n).cloned().unwrap_or_default();
    let num = |r: &[String], n: usize| r.get(n).and_then(|v| v.parse::<usize>().ok()).unwrap_or(0);
    let col = |c: &[String]| Col {
        cap: c[0].clone(),
        width: c[1].trim().parse::<f32>().unwrap_or(80.0).clamp(10.0, 1000.0),
        right: c[2] == "1",
        field: c[3].parse::<usize>().map_or(TEXT, |f| f.min(FIELDS.len() - 1) as u8),
        text: c[3].clone(),
    };
    let sets = s
        .recs("cols")
        .iter()
        .map(|r| (r[0].clone(), r[1..].as_chunks::<4>().0.iter().take(20).map(|c| col(c)).collect()))
        .collect();
    let mut modes: Vec<Mode> = s
        .recs("modes")
        .iter()
        .map(|r| Mode {
            title: r[0].clone(),
            view: num(r, 1),
            sort: num(r, 2).min(5) as u8,
            desc: txt(r, 3) == "1",
            more: orders(&txt(r, 4)),
            tab: conf::parse_color(&txt(r, 5)),
            back: conf::parse_color(&txt(r, 6)),
            back2: conf::parse_color(&txt(r, 7)),
            cmds: txt(r, 8),
            prio: txt(r, 9) == "1",
            icon: num(r, 10).min(255) as u8,
        })
        .collect();
    if modes.is_empty() {
        modes.push(Mode::default());
    }
    let rules = s
        .recs("rules")
        .iter()
        .map(|r| Rule {
            mode: num(r, 1),
            subs: r
                .get(2..)
                .unwrap_or(&[])
                .chunks(2)
                .map(|c| (c[0].trim().to_string(), c.get(1).map(|t| t.trim().to_string()).unwrap_or_default()))
                .filter(|s| !s.0.is_empty() || !s.1.is_empty())
                .collect(),
        })
        .collect();
    Views { sets, modes, rules, auto: s.on(AUTO) }
}

/// The pictures a tab can carry: nothing, then the pictures of the button bar.
pub fn tab_icons(de: bool) -> Vec<(u8, String)> {
    let mut v = vec![(0, tr(de, "Kein Symbol", "No symbol").to_string())];
    for t in TOOLS.iter().filter(|t| t.0 != 255) {
        if !v.iter().any(|i| i.0 == t.0 + 1) {
            v.push((t.0 + 1, tr(de, t.2, t.3).to_string()));
        }
    }
    v
}

fn stamp(t: std::io::Result<std::time::SystemTime>) -> i64 {
    t.ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs() as i64)
}

/// The rows in view, or all of them, as names whose field was not looked up yet.
fn missing(pan: &Panel, all: bool, known: impl Fn(&str) -> bool) -> Vec<String> {
    if pan.remote.is_some() || pan.zip.is_some() {
        return vec![];
    }
    let len = pan.entries.len();
    let range = if all { 0..len } else { pan.top.min(len)..(pan.top + pan.rows + 1).min(len) };
    pan.entries[range].iter().filter(|e| !known(&e.name)).map(|e| e.name.clone()).collect()
}

/// Created and last-access times, owner and group, read once per folder: for the rows in view, or for all of them.
pub fn load_times(pan: &mut Panel, all: bool) {
    for n in missing(pan, all, |n| pan.x.times.contains_key(n)) {
        let t = details(&pan.dir.at(&n));
        pan.x.times.insert(n, t);
    }
}

type Times = HashMap<String, [i64; 4]>;

/// Created, last access, owner and group of one file.
fn details(path: &Path) -> [i64; 4] {
    let Ok(m) = std::fs::metadata(path) else { return [0; 4] };
    #[cfg(unix)]
    let (uid, gid) = (std::os::unix::fs::MetadataExt::uid(&m), std::os::unix::fs::MetadataExt::gid(&m));
    #[cfg(not(unix))]
    let (uid, gid) = (0, 0);
    [stamp(m.created()), stamp(m.accessed()), uid.into(), gid.into()]
}

/// The same for whatever the columns ask for.
/// ponytail: read on the spot like the times; a slow network folder makes the first look at a page wait
fn load_fields(pan: &mut Panel, all: bool, asks: impl Fn(u8) -> bool) {
    if [9, 10, OWNER, GROUP].into_iter().any(&asks) {
        load_times(pan, all);
    }
    if asks(DIMS) {
        for n in missing(pan, all, |n| pan.x.dims.contains_key(n)) {
            let ext = mech::split_name(&n).1.to_lowercase();
            let pic = views::PIC_EXT.contains(&ext.as_str());
            let d = pic.then(|| image::image_dimensions(pan.dir.at(&n)).ok()).flatten().unwrap_or_default();
            pan.x.dims.insert(n, d);
        }
    }
    if asks(VERSION) {
        for n in missing(pan, all, |n| pan.x.versions.contains_key(n)) {
            let found = sys::version_strings(&pan.dir.at(&n)).into_iter().find(|v| v.0 == "FileVersion");
            pan.x.versions.insert(n, found.map_or(String::new(), |v| v.1));
        }
    }
}

fn local(t: i64) -> Option<chrono::DateTime<chrono::Local>> {
    use chrono::TimeZone;
    chrono::Local.timestamp_opt(t, 0).single()
}

/// The owner or the group of a file.
fn owner(times: &Times, e: &Entry, f: u8) -> String {
    #[cfg(all(unix, not(target_os = "macos")))]
    return times
        .get(&e.name)
        .map_or(String::new(), |t| super::rights::name_of(f == GROUP, t[2 + usize::from(f == GROUP)] as u32));
    #[cfg(any(windows, target_os = "macos"))]
    {
        let _ = (times, e, f);
        String::new()
    }
}

/// What column field `f` shows for a row.
pub fn field_text(e: &Entry, f: u8, pan: &Panel, o: &Opts) -> String {
    let (notes, times) = (&pan.notes, &pan.x.times);
    let date = |t: i64, d: &str| mech::date_text(t, d, &o.fmt);
    let part = |s: String, n: usize| s.splitn(2, ' ').nth(n).unwrap_or("").to_string();
    let sized = !e.is_dir || e.sized;
    let (stem, ext) = if e.is_dir { (e.shown(), "") } else { mech::split_name(e.shown()) };
    let path = || pan.dir.at(&e.name).text();
    match f {
        0 if !sized => "<DIR>".into(),
        0 => mech::size_text(e.size, o.size_fmt, &o.fmt),
        4..=6 if !sized => String::new(),
        4 => mech::thousands(e.size, &o.fmt),
        5 => mech::thousands(e.size.div_ceil(1024), &o.fmt) + " k",
        6 => format!("{:.1} M", e.size as f64 / 1048576.0).replace('.', &o.fmt.decimal.to_string()),
        1 => date(e.mtime, &e.date),
        7 => part(date(e.mtime, &e.date), 0),
        8 => part(date(e.mtime, &e.date), 1),
        2 => e.attr.clone(),
        3 => notes.get(&e.name).cloned().unwrap_or_default(),
        9 | 10 => {
            let t = times.get(&e.name).map_or(0, |t| t[f as usize - 9]);
            let plain = local(t).map(|d| d.format("%d.%m.%Y %H:%M").to_string()).unwrap_or_default();
            if t == 0 {
                String::new()
            } else {
                date(t, &plain)
            }
        }
        11 => ext.into(),
        12 => stem.into(),
        13 => path(),
        14 => e.name.chars().count().to_string(),
        15 => path().chars().count().to_string(),
        DIMS => pan.x.dims.get(&e.name).filter(|d| d.0 > 0).map_or(String::new(), |d| format!("{} x {}", d.0, d.1)),
        VERSION => pan.x.versions.get(&e.name).cloned().unwrap_or_default(),
        LINK => e.link.clone(),
        OWNER | GROUP => owner(times, e, f),
        _ => pan.dir.at(&e.name).parent().map_or(String::new(), |p| p.text()),
    }
}

/// Order by what a column shows; only the column's own value decides, so that further orders can break a tie.
fn field_cmp(a: &Entry, b: &Entry, f: u8, notes: &HashMap<String, String>, x: &cmds::PanelX, method: u8) -> Ordering {
    use chrono::Timelike;
    let (an, ae) = mech::split_name(&a.name);
    let (bn, be) = mech::split_name(&b.name);
    let note = |e: &Entry| notes.get(&e.name).map_or("", String::as_str);
    let time = |e: &Entry| x.times.get(&e.name).map_or(0, |t| t[(f as usize).saturating_sub(9).min(1)]);
    let clock = |e: &Entry| local(e.mtime).map(|d| d.num_seconds_from_midnight());
    match f {
        0 | 4..=6 => a.size.cmp(&b.size),
        1 | 7 => a.mtime.cmp(&b.mtime),
        8 => clock(a).cmp(&clock(b)),
        2 => a.attr.cmp(&b.attr),
        3 => mech::ci(note(a), note(b), method),
        9 | 10 => time(a).cmp(&time(b)),
        11 => mech::ci(ae, be, method),
        DIMS => {
            let area = |e: &Entry| x.dims.get(&e.name).map_or(0, |d| d.0 as u64 * d.1 as u64);
            area(a).cmp(&area(b))
        }
        VERSION => {
            let nums = |e: &Entry| -> Vec<u64> {
                let v = x.versions.get(&e.name).map_or("", String::as_str);
                v.split(|c: char| !c.is_ascii_digit()).filter_map(|n| n.parse().ok()).collect()
            };
            nums(a).cmp(&nums(b))
        }
        // files of a branch carry their folder in the name
        18 => Path::new(&a.name).parent().cmp(&Path::new(&b.name).parent()),
        LINK => a.link.cmp(&b.link),
        OWNER | GROUP => owner(&x.times, a, f).cmp(&owner(&x.times, b, f)),
        14 | 15 => a.name.chars().count().cmp(&b.name.chars().count()),
        _ => mech::ci(an, bn, method),
    }
}

/// The order turned around when `down`.
fn rev(o: Ordering, down: bool) -> Ordering {
    if down {
        o.reverse()
    } else {
        o
    }
}

/// The column a further order goes by when it is none of the user's own.
fn stock_field(m: u8) -> u8 {
    [12, 11, 0, 1][if m >= 10 { 0 } else { m.min(3) as usize }]
}

/// Sorts a panel's rows: by its own order or a column of the user's own, then by the further orders
/// chosen for the panel, or else those of its view mode.
pub fn sort(pan: &mut Panel) {
    let (m, d) = pan.sort;
    let lo = pan.list.clone();
    let (method, like) = (lo.method, lo.dirs_like);
    let set = (pan.mode == 4).then(|| lo.views.sets.get(pan.x.cols)).flatten();
    let field_of = |m: u8| set.filter(|_| m >= 10).and_then(|s| s.1.get(m as usize - 10)).map(Col::order);
    let field = field_of(m);
    let base = if m >= 10 { 0 } else { m };
    let more = match lo.views.modes.get(pan.x.vmode) {
        Some(v) if pan.x.more.is_empty() => v.more.clone(),
        _ => pan.x.more.clone(),
    };
    load_fields(pan, true, |f| std::iter::once(m).chain(more.iter().map(|k| k.0)).any(|m| field_of(m) == Some(f)));
    let (notes, x) = (&pan.notes, &pan.x);
    pan.entries.sort_by(|a, b| {
        let plain = || mech::sort_cmp(a, b, base, d, method, like);
        if a.is_dir || b.is_dir || base == 4 || (field.is_none() && more.is_empty()) {
            return plain();
        }
        let by = |m: u8| match field_of(m) {
            Some(f) => field_cmp(a, b, f, notes, x, method),
            None => field_cmp(a, b, stock_field(m), notes, x, method),
        };
        let mut o = rev(by(m), d);
        for (k, kd) in &more {
            o = o.then_with(|| rev(by(*k), *kd));
        }
        o.then_with(plain)
    });
}

/// What the rows of a user's column list share: the painters, the geometry and the settings they are drawn with.
struct ColsCx<'a> {
    ui: &'a egui::Ui,
    p: egui::Painter,
    i: usize,
    list: Rect,
    cr: f32,
    rh: f32,
    cols: &'a [Col],
    xs: Vec<f32>,
    name_end: f32,
    name_x: f32,
    active: bool,
    de: bool,
    opts: &'a Opts,
    place: u8,
}

/// The left edge of each column when the columns end at `cr`, and where the name ends.
fn cols_geometry(cols: &[Col], left: f32, cr: f32) -> (Vec<f32>, f32) {
    let total: f32 = cols.iter().map(|c| c.width).sum();
    let mut x = (cr - total).max(left + 80.0);
    let mut xs = vec![];
    for c in cols {
        xs.push(x);
        x += c.width;
    }
    let name_end = xs.first().copied().unwrap_or(cr);
    (xs, name_end)
}

/// The arrow of a column the list is sorted by, with the place among the further orders; how wide it is.
pub fn sort_mark(p: &egui::Painter, at: egui::Pos2, pan: &Panel, mode: u8) -> f32 {
    if pan.sort.0 == mode {
        arrow(p, at + vec2(5.5, 9.0), pan.sort.1);
        return 8.0;
    }
    let Some(n) = pan.x.more.iter().position(|m| m.0 == mode) else { return 0.0 };
    arrow(p, at + vec2(5.5, 9.0), pan.x.more[n].1);
    text(p, at.x + 11.0, at.y + 10.0, Align2::LEFT_CENTER, &(n + 2).to_string(), more::pal().ink);
    18.0
}

/// The mouse on a column title: a click sorts by it, with Ctrl it becomes a further order; the right button has a menu.
pub fn sort_clicks(ui: &egui::Ui, resp: &egui::Response, de: bool, mode: u8, pan: &Panel, todo: &mut Vec<Cmd>) {
    if resp.clicked() {
        let more = ui.input(|i| i.modifiers.command);
        todo.push(if more { Cmd::X(cmds::X::SortMore(mode)) } else { Cmd::Sort(mode) });
    }
    look::context_menu(resp, |ui| {
        let rows = [
            (true, tr(de, "Danach sortieren", "Sort by this"), Cmd::Sort(mode)),
            (
                pan.sort.0 != mode,
                tr(de, "Als weitere Reihenfolge (Strg+Klick)", "As a further order (Ctrl+click)"),
                Cmd::X(cmds::X::SortMore(mode)),
            ),
            (
                !pan.x.more.is_empty(),
                tr(de, "Weitere Reihenfolgen entfernen", "Remove the further orders"),
                Cmd::X(cmds::X::SortMore(99)),
            ),
            (true, tr(de, "Benutzerdefinierte Spalten...", "Custom columns..."), Cmd::X(cmds::X::View(0))),
            (pan.mode == 4, tr(de, "Diese Spalten ändern...", "Change these columns..."), Cmd::X(cmds::X::ColsEdit)),
        ];
        for (_, label, cmd) in rows.into_iter().filter(|r| r.0) {
            if ui.button(label).clicked() {
                todo.push(cmd);
                ui.close();
            }
        }
    });
}

/// The column header: the name, then the user's columns; a click sorts by that column.
fn cols_header(cx: &ColsCx, head: Rect, pan: &Panel, todo: &mut Vec<Cmd>) {
    let p = &cx.p;
    p.rect_filled(head, 0.0, more::pal().paper);
    let name = (0u8, head.left(), cx.name_end, "Name".to_string());
    let own = cx
        .cols
        .iter()
        .enumerate()
        .map(|(k, c)| (10 + k as u8, cx.xs[k], (cx.xs[k] + c.width).min(head.right()), c.cap.clone()));
    for (mode, x0, x1, cap) in std::iter::once(name).chain(own).filter(|c| c.1 < head.right()) {
        let b = Rect::from_min_max(pos2(x0, head.top()), pos2(x1, head.bottom() - 1.0));
        let resp = ctl(cx.ui, b, ("col", cx.i, mode), Sense::click(), egui::Role::ColumnHeader, &cap);
        let sorted = pan.sort.0 == mode;
        if (sorted && cx.active) || resp.hovered() {
            p.rect_filled(b, 0.0, if sorted { more::pal().sorted } else { more::pal().hot });
        }
        sort_clicks(cx.ui, &resp, cx.de, mode, pan, todo);
        p.vline(x1.floor() - 0.5, (head.top() + 1.0)..=(head.bottom() - 2.0), Stroke::new(1.0, more::pal().soft));
        if cx.opts.m.raised {
            more::raise(p, b);
        }
        let tx = x0 + 2.0 + sort_mark(p, pos2(x0, head.top()), pan, mode);
        text(
            &p.with_clip_rect(b),
            tx,
            head.top() + 10.0 + (cx.opts.m.fat / 2.0).floor(),
            Align2::LEFT_CENTER,
            &cap,
            more::pal().ink,
        );
    }
    for (k, x) in cx.xs.iter().enumerate().filter(|x| *x.1 < head.right()) {
        edge((cx.ui, cx.i, cx.de), head, *x, (10 + k as u8, 1.0), todo);
    }
    p.hline(head.x_range(), head.bottom() - 0.5, Stroke::new(1.0, more::pal().edge));
}

/// The left edge of a column title at `x`, which the mouse can move; one step of the column's setting is `unit` wide.
pub fn edge((ui, i, de): (&egui::Ui, usize, bool), head: Rect, x: f32, (col, unit): (u8, f32), todo: &mut Vec<Cmd>) {
    let b = Rect::from_min_max(pos2(x - 3.0, head.top()), pos2(x + 3.0, head.bottom()));
    let label = tr(de, "Spaltenbreite", "Column width");
    let resp = ctl(ui, b, ("edge", i, col), Sense::drag(), egui::Role::Splitter, label);
    if resp.hovered() || resp.dragged() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
    }
    let by = |n: i16| Cmd::X(cmds::X::Widen(i as u8, col, n));
    if let Some(at) = resp.interact_pointer_pos().filter(|_| resp.dragged()) {
        // the pointer against the edge itself: what a limit held back is not made up for on the way back
        let n = ((at.x - x) / unit).trunc();
        if n != 0.0 {
            todo.push(by(n as i16));
        }
    }
    if resp.drag_stopped() {
        todo.push(by(0));
    }
}

/// The user's columns of one entry, each in its cell of `row` from the right edge leftwards; `cy` is the text's middle.
fn cols_cells(cx: &ColsCx, pan: &Panel, e: &Entry, row: Rect, cy: f32, color: Color32) {
    for (k, c) in cx.cols.iter().enumerate() {
        let cell = Rect::from_min_max(pos2(cx.xs[k], row.top()), pos2((cx.xs[k] + c.width).min(cx.cr), row.bottom()));
        if cell.width() < 4.0 {
            break;
        }
        let field = |f: u8| field_text(e, f, pan, cx.opts);
        let s = if c.field == TEXT { fill(&c.text, field) } else { field(c.field) };
        let (x, to) =
            if c.right { (cell.right() - 4.0, Align2::RIGHT_CENTER) } else { (cell.left() + 2.0, Align2::LEFT_CENTER) };
        text(&cx.p.with_clip_rect(cell), x, cy, to, &s, color);
    }
}

/// One entry of the list: its row, its name and its columns. Returns the click on it: (entry, mark it, open it).
fn cols_row(cx: &ColsCx, pan: &Panel, n: usize, e: &Entry) -> Option<(usize, bool, bool)> {
    let opts = cx.opts;
    let rh = cx.rh;
    let look = &opts.look;
    let y = cx.list.top() + (n - pan.top) as f32 * rh;
    let row = Rect::from_min_max(pos2(cx.list.left(), y), pos2(cx.cr, y + rh));
    let resp = ctl(cx.ui, row, ("row", cx.i, n), Sense::click(), egui::Role::ListBoxOption, &e.name);
    let pic = Rect::from_min_size(
        pos2(cx.list.left() + 3.0, y + ((rh - opts.m.icon) / 2.0).floor()),
        vec2(opts.m.icon, opts.m.icon),
    );
    let hit = views::clicked(cx.ui, &resp, opts, pic, &e.name).map(|(mark, open)| (n, mark, open));
    let cur = cx.active && n == pan.cursor;
    let (fill, color) = more::row_colors(opts, n, e, cur && look.inv_cursor);
    if fill != look.back {
        cx.p.rect_filled(row, 0.0, fill);
    }
    views::row_icon(&cx.p, pic, e, opts, fill, cx.place);
    let cy = y + rh / 2.0 - 1.0;
    let label = if e.is_dir { views::dir_label(e.shown(), opts) } else { e.shown().to_string() };
    let clip = Rect::from_min_max(pos2(cx.name_x - 1.0, y), pos2(cx.name_end - 4.0, y + rh));
    text_cut(&cx.p, clip, (cx.name_x, cy), &label, color);
    if resp.hovered() {
        if let Some(t) = more::tip(e, pan, opts, true) {
            more::hint(resp, &t);
        }
    }
    cols_cells(cx, pan, e, row, cy, color);
    if cur && !look.inv_cursor {
        cx.p.rect_stroke(row, 0.0, Stroke::new(1.0, look.cursor.unwrap_or(rgb(96, 96, 96))), StrokeKind::Inside);
    }
    hit
}

/// The list with the user's own columns: the name gets the room the columns leave.
/// Returns like the full list: the row the mouse chose (row, mark it, open it) and where the cursor's name is written.
pub fn cols_list(
    &views::ListCx { ui, painter, i, head, list, active, de, idle, opts }: &views::ListCx,
    pan: &mut Panel,
    todo: &mut Vec<Cmd>,
) -> (Option<(usize, bool, bool)>, Option<Rect>) {
    let lo = pan.list.clone();
    let Some((_, cols)) = lo.views.sets.get(pan.x.cols) else {
        return (None, None);
    };
    let rh = opts.m.row;
    let place = more::place(pan);
    let rows = (list.height() / rh).floor().max(1.0) as usize;
    let len = pan.entries.len();
    pan.rows = rows;
    pan.top = pan.top.min(len.saturating_sub(rows));
    let cr = list.right() - if len > rows { 17.0 } else { 0.0 };
    let (xs, name_end) = cols_geometry(cols, list.left(), cr);
    load_fields(pan, false, |f| cols.iter().any(|c| c.asks(f)));
    let name_x = list.left() + opts.m.name_dx;
    let cx = ColsCx { ui, p: painter.clone(), i, list, cr, rh, cols, xs, name_end, name_x, active, de, opts, place };

    if let Some(head) = head {
        cols_header(&cx, head, pan, todo);
    }

    cx.p.rect_filled(list, 0.0, opts.look.back);
    cx.p.hline(list.x_range(), list.bottom() + 0.5, Stroke::new(1.0, more::pal().soft));
    let side = if i == 0 { tr(de, "LINKS ", "LEFT ") } else { tr(de, "RECHTS ", "RIGHT ") };
    ctl(ui, list, ("list", i), Sense::hover(), egui::Role::ListBox, side);
    let mut hit = None;
    for (n, e) in pan.entries.iter().enumerate().skip(pan.top).take(rows) {
        if let Some(h) = cols_row(&cx, pan, n, e) {
            hit = Some(h);
        }
    }

    let n = views::wheel(ui, idle, list, &mut pan.scroll, rh);
    pan.top = (pan.top as isize + n).clamp(0, len.saturating_sub(rows) as isize) as usize;
    if len > rows {
        let track = Rect::from_min_max(pos2(cr, list.top()), list.max);
        views::scrollbar(
            ui,
            &cx.p,
            track,
            ("scroll", i),
            &mut pan.top,
            views::Extent { total: len, vis: rows, horizontal: false },
        );
    }
    let y = list.top() + pan.cursor.saturating_sub(pan.top) as f32 * rh;
    let name = Rect::from_min_max(pos2(name_x, y - 2.0), pos2(name_end.max(list.left() + 120.0), y + rh + 2.0));
    (hit, Some(name))
}

/// A folder fits a rule's pattern: the folder itself or, with a star at the end, anything below it.
fn dir_fits(pat: &str, dir: &Path) -> bool {
    let d = dir.text();
    let sep = std::path::MAIN_SEPARATOR;
    let with = format!("{}{sep}", d.trim_end_matches(sep));
    pat.is_empty() || mech::wild_one(pat, &d) || mech::wild_one(pat, &with)
}

/// Yes when one of the answers is, else open (None) when one is, else no.
fn first_yes(answers: impl Iterator<Item = Option<bool>>) -> Option<bool> {
    let mut open = false;
    for a in answers {
        match a {
            Some(true) => return a,
            None => open = true,
            _ => {}
        }
    }
    (!open).then_some(false)
}

/// Whether the folder of a panel is the one of a sub-rule and holds a file of its types; None = not known yet.
fn rule_fits((dir, types): &(String, String), p: &Panel, lo: &super::ListOpts) -> Option<bool> {
    if !dir_fits(dir, &p.dir) {
        return Some(false);
    }
    if types.is_empty() {
        return Some(true);
    }
    let Ok(mut f) = super::find::Filter::with(&lo.saved, types, false) else { return Some(false) };
    first_yes(p.entries.iter().filter(|e| !e.is_dir).map(|e| f.look(e, Some(&p.dir), &lo.looks)))
}

impl App {
    /// The mouse moved the left edge of column `col` of side `a` by `by` steps; 0 = it let go. A column of the user's
    /// own takes the room from its left neighbour; the full list and the comments have their places in the settings.
    pub fn widen(&mut self, a: usize, col: u8, by: i16) {
        if by == 0 {
            return self.save_conf();
        }
        match (col as usize).checked_sub(10) {
            Some(own) => self.widen_own(a, own, by),
            None => self.widen_full(a, col, by),
        }
        self.opts_changed();
    }

    /// Column `k` of the user's own columns that side `a` shows.
    fn widen_own(&mut self, a: usize, k: usize, by: i16) {
        let (mut sets, n) = (self.set.recs("cols"), self.panels[a].x.cols);
        let Some(r) = sets.get_mut(n).filter(|r| r.len() > 4 * k + 4) else { return };
        let wide = |r: &[String], k: usize| r[4 * k + 2].trim().parse::<f32>().unwrap_or(80.0);
        // neither this column nor the one before it gets narrower than its limit
        let most = wide(r, k) - 10.0;
        let least = if k > 0 { 10.0 - wide(r, k - 1) } else { -900.0 };
        let by = (by as f32).min(most).max(least);
        r[4 * k + 2] = format!("{:.0}", wide(r, k) - by);
        if k > 0 {
            r[4 * k - 2] = format!("{:.0}", wide(r, k - 1) + by);
        }
        self.set.set_recs("cols", &sets);
    }

    /// The full list: 1 the sizes, 3 the dates, 9 the attributes; any other the comments.
    fn widen_full(&mut self, a: usize, col: u8, by: i16) {
        let at = |s: &conf::Settings, k: &str| s.num(k, 0, 5000) as i32;
        let [ext, size, date, attr] = more::STOPS;
        // from here on the columns are the user's own: they start from where a bigger font had put them
        let list = self.x.rects[a].filter(|_| col != 4 && !self.opts.m.stops_own);
        let now = list.map(|r| more::stops_now(&self.opts, r.width()));
        let s = &mut self.set;
        for (k, v) in more::STOPS.iter().zip(now.into_iter().flatten()) {
            s.set(k, format!("{v:.0}"));
        }
        let (keys, lo, hi): (&[&str], i32, i32) = match col {
            1 => (&[ext], 20, at(s, size) - 15),
            // the sizes end at the date and go with it
            3 => (&[date, size], at(s, ext) + 40, at(s, attr) - 20),
            9 => (&[attr], at(s, date) + 20, 2000),
            _ => (&["format.tab_kommentar"], 30, 2000),
        };
        let was = at(s, keys[0]);
        let by = (was + by as i32).min(hi).max(lo) - was;
        for k in keys {
            let to = at(s, k) + by;
            s.set(k, to.to_string());
        }
    }

    /// Another list style for side `i`; an order by one of the user's columns goes with them.
    fn style_set(&mut self, i: usize, mode: u8, cols: usize) {
        let p = &mut self.panels[i];
        if (p.mode, p.x.cols) != (mode, cols) || p.tree.is_some() {
            // the cursor's row becomes the first one: it is on screen in every style
            (p.mode, p.tree, p.grid, p.top) = (mode, None, (0, 0, 0), p.cursor);
            p.x.cols = cols;
            if p.sort.0 >= 10 {
                p.sort = (0, false);
            }
            p.x.more.retain(|m| m.0 < 10);
        }
        self.rename = None;
    }

    /// Side `i` shows the folder tree in place of its list.
    pub fn tree_set(&mut self, i: usize) {
        let p = &mut self.panels[i];
        if p.tree.is_none() && p.zip.is_none() {
            p.branch = false;
            p.tree = Some(super::Tree::new(&p.dir, self.hidden));
        }
    }

    /// The set of columns `k` on side `i`.
    pub fn cols_set(&mut self, i: usize, k: usize) {
        if k >= self.panels[i].list.views.sets.len() {
            let de = self.de;
            return self.info(
                tr(de, "Hinweis", "Note"),
                tr(
                    de,
                    "Diese benutzerdefinierten Spalten gibt es nicht. Angelegt werden sie unter Konfigurieren - Einstellungen - Spalten.",
                    "There are no such custom columns. They are made under Configuration - Options - User-defined columns.",
                ),
            );
        }
        self.style_set(i, 4, k);
        self.reload();
        self.save_conf();
    }

    /// Puts view mode `n` on side `i`: its list style, order, colours, and the commands it starts.
    pub fn mode_set(&mut self, i: usize, n: usize) {
        let lo = self.panels[i].list.clone();
        let Some(m) = lo.views.modes.get(n) else { return };
        self.panels[i].x.vmode = n;
        match m.view {
            1 => self.style_set(i, 1, 0),
            2 => self.style_set(i, 0, 0),
            3 => self.style_set(i, 2, 0),
            4 => self.style_set(i, 3, 0),
            5 => self.tree_set(i),
            k if k >= 6 && k - 6 < lo.views.sets.len() => self.style_set(i, 4, k - 6),
            _ => {}
        }
        if m.sort > 0 {
            self.panels[i].sort = (m.sort - 1, m.desc);
            self.panels[i].x.more.clear();
        }
        self.reload();
        // a mode's commands may put on modes in turn: more than eight rounds in a second is a loop
        let now = std::time::Instant::now();
        let runs = match self.x.mode_runs {
            Some((at, n)) if now.duration_since(at).as_secs() < 1 => (at, n.saturating_add(1)),
            _ => (now, 1),
        };
        self.x.mode_runs = Some(runs);
        if runs.1 <= 8 && i == self.active {
            for c in m.cmds.split(',').map(str::trim).filter(|c| !c.is_empty()).take(20) {
                self.command(c);
            }
        }
        self.save_conf();
    }

    /// Side `i` shows another folder: the first rule that fits puts its view mode on.
    pub fn mode_auto(&mut self, i: usize) {
        self.panels[i].x.mode_open = false;
        let lo = self.panels[i].list.clone();
        let p = &self.panels[i];
        if !lo.views.auto || p.zip.is_some() || p.remote.is_some() {
            return;
        }
        // estimated: of several sub-rules one that fits is enough
        let fits = |r: &Rule| first_yes(r.subs.iter().map(|s| rule_fits(s, p, &lo)));
        match lo.views.rules.iter().map(|r| (r.mode, fits(r))).find(|r| r.1 != Some(false)) {
            // the text of files decides, and it is still being read: `looks_frame` asks again
            Some((_, None)) => self.panels[i].x.mode_open = true,
            Some((n, _)) if n != p.x.vmode => self.mode_set(i, n),
            _ => {}
        }
    }

    /// The commands for columns of the user's own and for view modes.
    pub fn view_cmd(&mut self, x: cmds::X) {
        use cmds::X;
        let (a, de) = (self.active, self.de);
        let lo = self.panels[a].list.clone();
        let (sets, modes) = (lo.views.sets.len(), lo.views.modes.len());
        let cur = (self.panels[a].mode == 4).then_some(self.panels[a].x.cols);
        match x {
            X::View(0) => {
                let names = lo.views.sets.iter().map(|s| s.0.clone()).collect();
                self.cols_menu(de, names, sets);
            }
            // the next and the one before, round and round
            X::View(100) => self.cols_set(a, cur.map_or(0, |c| (c + 1) % sets.max(1))),
            X::View(101) => self.cols_set(a, cur.map_or(sets.saturating_sub(1), |c| (c + sets - 1) % sets.max(1))),
            // the left or the right side takes the columns of the active one
            X::View(k @ (102 | 103)) => {
                if let Some(c) = cur {
                    self.cols_set(k as usize - 102, c);
                }
            }
            X::View(k) => self.cols_set(a, k as usize - 1),
            X::VMode(100) => {
                let names = lo.views.modes.iter().skip(1).map(|m| m.title.clone()).collect();
                self.vmode_menu(de, names, modes);
            }
            X::VMode(101) => self.vmode_auto_toggle(a),
            X::VMode(n) if (n as usize) < modes => self.mode_set(a, n as usize),
            X::VMode(_) => self.info(
                tr(de, "Hinweis", "Note"),
                tr(
                    de,
                    "Diese Ansicht gibt es nicht. Angelegt wird sie unter Konfigurieren - Einstellungen - Ansichten.",
                    "There is no such view mode. It is made under Configuration - Options - View mode.",
                ),
            ),
            // column 1 is the name; 99 stands for the last one
            X::SortCol(n) => self.sort_col(a, n),
            // the values that cost a look at each file: created and last access
            X::Fields(2) => {}
            X::Fields(k) => self.fields_load(a, k),
            _ => {}
        }
    }

    /// The menu of the user's column sets, with the entry that opens their configuration.
    fn cols_menu(&mut self, de: bool, names: Vec<String>, sets: usize) {
        let mut items = names;
        items.push(tr(de, "Benutzerdefinierte Spalten konfigurieren...", "Configure custom columns...").into());
        self.choose(tr(de, "Benutzerdefinierte Spalten", "Custom columns"), items, move |app, k| {
            if k < sets {
                app.cols_set(app.active, k)
            } else {
                app.conf_open("spalten")
            }
        });
    }

    /// The menu of the view modes, with the entry that opens their configuration.
    fn vmode_menu(&mut self, de: bool, names: Vec<String>, modes: usize) {
        let mut items = vec![tr(de, "<Standard>", "<Default>").to_string()];
        items.extend(names);
        items.push(tr(de, "Ansichten einrichten...", "Configure view modes...").into());
        self.choose(tr(de, "Ansicht", "View mode"), items, move |app, k| {
            if k < modes {
                app.mode_set(app.active, k)
            } else {
                app.conf_open("modus")
            }
        });
    }

    /// Switches the automatic view mode on or off; switching it on applies the rules to side `a` now.
    pub fn vmode_auto_toggle(&mut self, a: usize) {
        self.x.unsaved.remove(AUTO);
        let on = !self.set.on(AUTO);
        self.set.set(AUTO, if on { "1" } else { "0" });
        self.opts_changed();
        self.save_conf();
        if on {
            self.mode_auto(a);
        }
    }

    /// Sorts side `a` by column `n`.
    fn sort_col(&mut self, a: usize, n: u8) {
        if let Some(m) = self.sort_mode(a, n) {
            self.sort_by(a, m);
        }
    }

    /// The order that column `n` of side `a` stands for; 99 is the last column.
    pub fn sort_mode(&self, a: usize, n: u8) -> Option<u8> {
        let p = &self.panels[a];
        let own = (p.mode == 4).then(|| p.list.views.sets.get(p.x.cols).map_or(0, |s| s.1.len()));
        let max = own.map_or(4, |k| k + 1);
        let n = if n == 99 { max } else { n as usize };
        (1..=max).contains(&n).then(|| if own.is_some() && n > 1 { 8 + n as u8 } else { n as u8 - 1 })
    }

    /// Sorts side `a` by `m`, the other way round when it is sorted so already; further orders end.
    pub fn sort_by(&mut self, a: usize, m: u8) {
        let p = &mut self.panels[a];
        p.sort = mech::next_sort(p.sort, m);
        p.x.more.clear();
        p.resort(None);
    }

    /// Order `m` decides where the orders before it leave names equal: added, then turned round, then removed.
    /// `down` sets its direction instead. 99 removes them all.
    pub fn sort_more(&mut self, a: usize, m: u8, down: Option<bool>) {
        let p = &mut self.panels[a];
        let first = mech::next_sort((99, false), m).1;
        match p.x.more.iter().position(|o| o.0 == m) {
            _ if m == 99 => p.x.more.clear(),
            _ if m == p.sort.0 || m == 4 => return,
            Some(k) => match down {
                Some(d) => p.x.more[k].1 = d,
                None if p.x.more[k].1 == first => p.x.more[k].1 = !first,
                None => drop(p.x.more.remove(k)),
            },
            None => p.x.more.push((m, down.unwrap_or(first))),
        }
        p.resort(None);
    }

    /// Loads the times of side `a`: of all entries (0), or of the selected ones (1).
    fn fields_load(&mut self, a: usize, k: u8) {
        let p = &mut self.panels[a];
        if k == 0 {
            load_times(p, true);
        } else if p.remote.is_none() && p.zip.is_none() {
            for e in p.entries.iter().filter(|e| e.selected) {
                let t = details(&p.dir.at(&e.name));
                p.x.times.insert(e.name.clone(), t);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::*;

    #[test]
    fn records_become_columns_modes_and_rules() {
        let mut s = conf::Settings::default();
        let rec = |f: &[&str]| f.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        s.set_recs("cols", &[rec(&["Zeiten", "Erstellt", "120", "0", "9", "Bytes", "5", "1", "4", "half"])]);
        s.set_recs(
            "modes",
            &[
                rec(&["-"]),
                rec(&["Fotos", "6", "3", "1", "ext, -date bogus", "#ff0000", "3", "", "cm_SrcThumbs", "1", "4"]),
            ],
        );
        s.set_recs("rules", &[rec(&["Bilder", "1", "*\\fotos\\*", "*.jpg", "", ""]), rec(&["leer", "1", "", ""])]);
        s.set("automodus.bei_verzeichniswechsel_autom", "1");
        let v = parse(&s);
        assert_eq!(v.sets.len(), 1);
        let cols = &v.sets[0].1;
        assert_eq!((cols.len(), cols[0].field, cols[0].width, cols[1].width, cols[1].right), (2, 9, 120.0, 10.0, true));
        let m = &v.modes[1];
        assert_eq!((m.view, m.sort, m.desc, m.prio, m.icon), (6, 3, true, true, 4));
        assert_eq!(m.more, [(1, false), (3, true)]);
        assert_eq!((m.tab, m.back, m.back2), (Some(rgb(255, 0, 0)), Some(rgb(0, 128, 0)), None));
        assert_eq!((v.rules[0].subs.len(), v.rules[1].subs.len(), v.auto), (1, 0, true));
        assert!(parse(&conf::Settings::default()).modes.len() == 1);
        // what does not fit is dropped when the list is read back
        let mut t = conf::Settings::default();
        for (k, val) in s.free_lines() {
            t.set_free(k, val);
        }
        t.set_free("Bad Key", "x");
        t.set("automodus.bei_verzeichniswechsel_autom", "1");
        assert!(parse(&t) == v);
    }

    #[test]
    fn rows_order_by_own_columns_and_further_orders() {
        let e = |name: &str, size: u64, mtime: i64| Entry { name: name.into(), size, mtime, ..Default::default() };
        let mut s = conf::Settings::default();
        let rec = |f: &[&str]| f.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        s.set_recs("cols", &[rec(&["Set", "Länge", "50", "1", "14"])]);
        s.set_recs("modes", &[rec(&["-"]), rec(&["M", "0", "0", "0", "-size"])]);
        let mut p = Panel { list: Arc::new(ListOpts { views: parse(&s), ..Default::default() }), ..Default::default() };
        p.entries = vec![e("bb.txt", 1, 3), e("a.txt", 5, 2), e("cccc.md", 2, 1), e("d.txt", 9, 9)].into();
        let names = |p: &Panel| p.entries.iter().map(|e| e.name.clone()).collect::<Vec<_>>().join(" ");
        // by the length of the name, shortest first
        (p.mode, p.sort) = (4, (10, false));
        sort(&mut p);
        assert_eq!(names(&p), "a.txt d.txt bb.txt cccc.md");
        // by extension; the mode's further order puts the bigger file first among equals
        (p.mode, p.sort, p.x.vmode) = (0, (1, false), 1);
        sort(&mut p);
        assert_eq!(names(&p), "cccc.md d.txt a.txt bb.txt");
        assert_eq!(field_text(&p.entries[0], 12, &p, &conf::opts(&conf::Settings::default())), "cccc");
        // a text around fields, and an order that comes back from the settings file
        assert_eq!(fill("[Size] of [Datum] [x]", |f| format!("<{f}>")), "<0> of <7> [x]");
        assert!(super::names("a [bildgröße]", DIMS) && !super::names("[Datum]", DIMS));
        (p.sort, p.x.more) = ((2, true), vec![(1, false)]);
        let kept = order_text(&p);
        let mut q = Panel::default();
        order_read(&mut q, &kept);
        assert_eq!((kept.as_str(), q.sort, q.x.more), ("2-,1+", (2, true), vec![(1, false)]));
        assert!(
            dir_fits("*", Path::new("/a/b")) && dir_fits("", Path::new("/a")) && !dir_fits("*zzz*", Path::new("/a/b"))
        );
    }
}
