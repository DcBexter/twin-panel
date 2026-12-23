//! The window that compares two files by content ("Inhalte vergleichen"): the lines side by side with
//! the differences marked, a binary view, editing with a safe save, and a set of options.
use super::{form, sys, tr, App, Dlg, Path, PathBuf};
use crate::more;
use crate::place::Place;
use crate::tools::{self, CmpOpts, DiffRow};
use eframe::egui::{self, text::LayoutJob, Color32, FontId, Sense, Stroke, StrokeKind};
use std::fs;
use std::io::{self, Read};
use std::sync::{atomic::Ordering, mpsc};
use std::time::Duration;

// ponytail: text and binary mode read the first 4 MB of each file; a longer file compares that part only and cannot be saved. Upgrade: page the rows from disk.
const CAP: usize = 4 * 1024 * 1024;
/// Bytes per row of the binary view.
const HEX: usize = 16;
// ponytail: lines longer than this are cut on the screen (layout cost); the file keeps them. Upgrade: a horizontal scroll bar per pane.
const SHOWN: usize = 2000;
const ENC: [&str; 4] = ["ANSI", "DOS/ASCII", "UTF-8", "UTF-16"];
const NUMS: [&str; 21] = [
    "0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11", "12", "13", "14", "15", "16", "17", "18", "19", "20",
];
const HIST: [&str; 2] = ["cmp.left", "cmp.right"];

/// One file as it was read: the bytes (the saved state), how they decode, and whether its text can be written back as it is.
#[derive(Clone, Default)]
struct Side {
    raw: Vec<u8>,
    size: u64,
    /// 0 ANSI, 1 DOS, 2 UTF-8, 3 UTF-16; a byte order mark decides over the chosen one
    enc: u8,
    bom: Vec<u8>,
    crlf: bool,
    nl_end: bool,
    editable: bool,
}

/// Splits decoded text into lines: (lines, CR LF line ends, the last line has its end).
fn split(text: &str) -> (Vec<String>, bool, bool) {
    let crlf = text.find('\n').is_some_and(|i| text[..i].ends_with('\r'));
    let nl_end = text.ends_with('\n');
    let mut v: Vec<String> = text.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l).to_string()).collect();
    if nl_end || text.is_empty() {
        v.pop();
    }
    (v, crlf, nl_end)
}

/// The bytes of the lines in the file's form; None = a character the encoding cannot hold.
fn encode(lines: &[String], s: &Side) -> Option<Vec<u8>> {
    let eol = if s.crlf { "\r\n" } else { "\n" };
    let mut t = lines.join(eol);
    if s.nl_end && !lines.is_empty() {
        t.push_str(eol);
    }
    let body = match s.enc {
        0 => tools::plain_enc(&t, false)?,
        1 => tools::plain_enc(&t, true)?,
        2 => t.into_bytes(),
        _ if s.bom == [0xFE, 0xFF] => t.encode_utf16().flat_map(u16::to_be_bytes).collect(),
        _ => t.encode_utf16().flat_map(u16::to_le_bytes).collect(),
    };
    Some([s.bom.as_slice(), &body].concat())
}

fn decode(enc: u8, bom: &[u8], b: &[u8]) -> String {
    match enc {
        0 => sys::decode(0, b).unwrap_or_else(|| tools::plain_dec(b, false)),
        1 => sys::decode(437, b).unwrap_or_else(|| tools::plain_dec(b, true)),
        2 => String::from_utf8_lossy(b).into_owned(),
        _ => {
            let be = bom == [0xFE, 0xFF];
            let u: Vec<u16> = b
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| if be { u16::from_be_bytes([c[0], c[1]]) } else { u16::from_le_bytes([c[0], c[1]]) })
                .collect();
            String::from_utf16_lossy(&u)
        }
    }
}

/// The encoding a byte order mark names (it wins over the chosen one), and the mark itself.
fn sniff(raw: &[u8], chosen: u8) -> (u8, Vec<u8>) {
    if raw.starts_with(&[0xEF, 0xBB, 0xBF]) {
        (2, raw[..3].to_vec())
    } else if raw.starts_with(&[0xFF, 0xFE]) {
        (3, vec![0xFF, 0xFE])
    } else if raw.starts_with(&[0xFE, 0xFF]) {
        (3, vec![0xFE, 0xFF])
    } else {
        (chosen, vec![])
    }
}

/// Reads the first `CAP` bytes of a file; returns the state and the lines the text mode compares.
fn read_side(path: &Path, enc: u8) -> io::Result<(Side, Vec<String>)> {
    let size = fs::metadata(path)?.len();
    let mut raw = Vec::new();
    fs::File::open(path)?.take(CAP as u64).read_to_end(&mut raw)?;
    let (enc, bom) = sniff(&raw, enc);
    let (lines, crlf, nl_end) = split(&decode(enc, &bom, &raw[bom.len()..]));
    let mut s = Side { raw, size, enc, bom, crlf, nl_end, editable: false };
    // a file is editable only when writing its lines back gives its bytes again
    s.editable = size <= CAP as u64 && encode(&lines, &s).is_some_and(|b| b == s.raw);
    Ok((s, lines))
}

/// Writes through a file beside the target and renames it over, so a failure leaves the old file whole.
fn write_safe(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let tmp = path.with_file_name(format!("{name}.cmp-tmp"));
    if let Err(e) = fs::write(&tmp, bytes) {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    fs::rename(&tmp, path).inspect_err(|_| {
        let _ = fs::remove_file(&tmp);
    })
}

/// Whether two rows differ under the options.
fn differs(r: &DiffRow, o: &CmpOpts) -> bool {
    match (&r.l, &r.r) {
        // without the case and space options a key is the line itself: nothing to copy
        (Some(a), Some(b)) if !o.ignore_case && !o.ignore_spaces => a != b,
        (Some(a), Some(b)) => tools::key(a, o) != tools::key(b, o),
        (None, None) => false,
        _ => true,
    }
}

fn cell(r: &DiffRow, s: usize) -> &Option<String> {
    if s == 0 {
        &r.l
    } else {
        &r.r
    }
}

fn cell_mut(r: &mut DiffRow, s: usize) -> &mut Option<String> {
    if s == 0 {
        &mut r.l
    } else {
        &mut r.r
    }
}

/// Runs of differing rows as (first, end) pairs.
fn blocks(diff: &[bool]) -> Vec<(usize, usize)> {
    let mut v = vec![];
    let mut k = 0;
    while k < diff.len() {
        if diff[k] {
            let s = k;
            while k < diff.len() && diff[k] {
                k += 1;
            }
            v.push((s, k));
        } else {
            k += 1;
        }
    }
    v
}

/// The rows to show: all of them, or with "only differences" the differing blocks and `extra` rows around them.
/// None = a gap between two shown parts.
fn view(n: usize, blocks: &[(usize, usize)], extra: Option<usize>) -> Vec<Option<usize>> {
    let Some(x) = extra else {
        return (0..n).map(Some).collect();
    };
    let mut keep = vec![false; n];
    for &(s, e) in blocks {
        keep[s.saturating_sub(x)..(e + x).min(n)].fill(true);
    }
    let mut v = vec![];
    let mut last: Option<usize> = None;
    for (k, &kept) in keep.iter().enumerate() {
        if kept {
            if last.is_some_and(|l| l + 1 != k) {
                v.push(None);
            }
            v.push(Some(k));
            last = Some(k);
        }
    }
    v
}

/// The first block after the cursor (or the last one before it).
fn next_block(blocks: &[(usize, usize)], cur: usize, forward: bool) -> Option<usize> {
    if forward {
        blocks.iter().find(|b| b.0 > cur).map(|b| b.0)
    } else {
        blocks.iter().rev().find(|b| b.0 < cur).map(|b| b.0)
    }
}

/// The line numbers (per side) that the row at `c` pairs, when both sides have a line there.
fn sync_pair(rows: &[DiffRow], c: usize) -> Option<(usize, usize)> {
    let r = rows.get(c)?;
    if r.l.is_none() || r.r.is_none() {
        return None;
    }
    let n = |s: usize| rows[..c].iter().filter(|r| cell(r, s).is_some()).count();
    Some((n(0), n(1)))
}

/// Adds a sync pair; pairs that would cross it are dropped, so the list stays in order on both sides.
fn add_sync(syncs: &mut Vec<(usize, usize)>, p: (usize, usize)) {
    syncs.retain(|q| q.0 != p.0 && q.1 != p.1);
    syncs.push(p);
    syncs.sort();
    let mut keep: Vec<(usize, usize)> = vec![];
    for q in syncs.drain(..) {
        if keep.last().is_none_or(|l| q.1 > l.1) {
            keep.push(q);
        }
    }
    *syncs = keep;
}

/// Copies the rows `s..e` from side `from` to the other side; returns what was there before, for undo.
fn copy_block(rows: &mut [DiffRow], (s, e): (usize, usize), from: usize) -> Vec<(usize, usize, Option<String>)> {
    let to = 1 - from;
    let mut old = vec![];
    for (k, r) in rows.iter_mut().enumerate().take(e).skip(s) {
        let v = cell(r, from).clone();
        old.push((k, to, std::mem::replace(cell_mut(r, to), v)));
    }
    old
}

/// The next (or previous) row whose text on one side holds `text`, from `from` and wrapping round.
fn find_row(lines: &[Option<String>], from: usize, forward: bool, text: &str, ic: bool) -> Option<usize> {
    let want = if ic { text.to_lowercase() } else { text.to_string() };
    let hit = |k: usize| {
        lines[k].as_ref().is_some_and(|l| if ic { l.to_lowercase().contains(&want) } else { l.contains(&want) })
    };
    let n = lines.len();
    if n == 0 || want.is_empty() {
        return None;
    }
    if forward {
        (1..=n).map(|d| (from + d) % n).find(|&k| hit(k))
    } else {
        (1..=n).map(|d| (from + n - d % n) % n).find(|&k| hit(k))
    }
}

/// Rows of 16 bytes differ where a byte differs or one side has no byte there.
fn hex_diff(a: &[u8], b: &[u8]) -> Vec<bool> {
    (0..a.len().max(b.len()).div_ceil(HEX)).map(|k| (k * HEX..(k + 1) * HEX).any(|i| a.get(i) != b.get(i))).collect()
}

/// The characters at which two texts differ: the part between their common start and end.
fn diff_span(a: &[char], b: &[char]) -> (std::ops::Range<usize>, std::ops::Range<usize>) {
    let pre = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let suf = a[pre..].iter().rev().zip(b[pre..].iter().rev()).take_while(|(x, y)| x == y).count();
    (pre..a.len() - suf, pre..b.len() - suf)
}

/// What the search sees of row `k` on one side: the text, or the characters of a binary row.
fn line_of(rows: &[DiffRow], raw: &[u8], binary: bool, k: usize, s: usize) -> Option<String> {
    if binary {
        let chunk = raw.get(k * HEX..((k + 1) * HEX).min(raw.len()))?;
        return Some(chunk.iter().map(|&b| hex_char(b)).collect());
    }
    cell(rows.get(k)?, s).clone()
}

fn hex_char(b: u8) -> char {
    if (32..127).contains(&b) {
        b as char
    } else {
        '.'
    }
}

/// The line number in front of a text, "3:" (none for a filler row).
fn num(n: usize) -> String {
    if n > 0 {
        format!("{n}:")
    } else {
        String::new()
    }
}

#[derive(Clone, Copy)]
struct Pal {
    same: Color32,
    same_back: Option<Color32>,
    diff: Color32,
    diff_back: Color32,
}

/// The colours of equal and differing lines: the settings' other colours 13 and 14 (text, background) and 9 and 15 when set.
fn pal(ui: &egui::Ui) -> Pal {
    let dark = ui.visuals().dark_mode;
    Pal {
        same: more::other(13).unwrap_or(ui.visuals().text_color()),
        same_back: more::other(14),
        diff: more::other(9).unwrap_or(if dark {
            Color32::from_rgb(255, 120, 120)
        } else {
            Color32::from_rgb(190, 0, 0)
        }),
        diff_back: more::other(15).unwrap_or(if dark { Color32::from_gray(70) } else { Color32::from_gray(222) }),
    }
}

fn push(j: &mut LayoutJob, s: &str, font: &FontId, ink: Color32, back: Option<Color32>) {
    j.append(
        s,
        0.0,
        egui::TextFormat {
            font_id: font.clone(),
            color: ink,
            background: back.unwrap_or(Color32::TRANSPARENT),
            ..Default::default()
        },
    );
}

/// A line of text with the characters `marks` drawn in the difference colours.
fn text_job(prefix: &str, text: &str, marks: std::ops::Range<usize>, font: &FontId, p: Pal) -> LayoutJob {
    let mut j = LayoutJob::default();
    j.wrap.max_width = f32::INFINITY;
    push(&mut j, prefix, font, p.same, None);
    let chars: Vec<char> = text.chars().take(SHOWN).collect();
    let (a, b) = (marks.start.min(chars.len()), marks.end.min(chars.len()));
    let part = |c: &[char]| c.iter().collect::<String>().replace('\t', "    ");
    push(&mut j, &part(&chars[..a]), font, p.same, p.same_back);
    push(&mut j, &part(&chars[a..b]), font, p.diff, Some(p.diff_back));
    push(&mut j, &part(&chars[b..]), font, p.same, p.same_back);
    j
}

/// One row of the binary view: offset, the bytes (differing ones marked), the characters.
fn hex_job(raw: &[u8], other: &[u8], k: usize, font: &FontId, p: Pal) -> LayoutJob {
    let mut j = LayoutJob::default();
    j.wrap.max_width = f32::INFINITY;
    let off = k * HEX;
    push(&mut j, &format!("{off:08X}  "), font, p.same, None);
    for i in off..off + HEX {
        let d = raw.get(i) != other.get(i);
        let (ink, back) = if d { (p.diff, Some(p.diff_back)) } else { (p.same, None) };
        match raw.get(i) {
            Some(b) => push(&mut j, &format!("{b:02X} "), font, ink, back),
            None => push(&mut j, "   ", font, p.same, None),
        }
    }
    push(&mut j, " ", font, p.same, None);
    for i in off..off + HEX {
        let d = raw.get(i) != other.get(i);
        let (ink, back) = if d { (p.diff, Some(p.diff_back)) } else { (p.same, None) };
        if let Some(b) = raw.get(i) {
            push(&mut j, &hex_char(*b).to_string(), font, ink, back);
        }
    }
    j
}
/// What the window is asked to do once unsaved changes are settled.
#[derive(Clone, Copy, PartialEq)]
enum Pending {
    Close,
    Reload,
}

/// The file list behind ">>": a folder's files; a folder can be changed with the folder tree.
struct Chooser {
    side: usize,
    dir: PathBuf,
    files: Vec<String>,
    sel: Option<usize>,
}

impl Chooser {
    fn open(side: usize, dir: PathBuf) -> Chooser {
        let mut files: Vec<String> = fs::read_dir(&dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.path().is_file())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        files.sort_by_key(|f| f.to_lowercase());
        Chooser { side, dir, files, sel: None }
    }
}

/// The input of a comparison thread: the files, or the lines and sides the window holds.
enum Src {
    Disk([PathBuf; 2], [u8; 2]),
    Mem([Side; 2], Vec<DiffRow>),
}

/// What a comparison hands back.
struct Loaded {
    sides: [Side; 2],
    rows: Vec<DiffRow>,
    same: bool,
}

fn work(src: Src, o: CmpOpts, syncs: &[(usize, usize)], stop: &tools::Stop) -> io::Result<Loaded> {
    let (sides, lines): ([Side; 2], [Vec<String>; 2]) = match src {
        Src::Disk(p, enc) => {
            let (s0, l0) = read_side(&p[0], enc[0])?;
            let (s1, l1) = read_side(&p[1], enc[1])?;
            ([s0, s1], [l0, l1])
        }
        Src::Mem(sides, rows) => (sides, [0, 1].map(|s| rows.iter().filter_map(|r| cell(r, s).clone()).collect())),
    };
    let same = lines[0] == lines[1] && sides.iter().all(|s| s.size <= CAP as u64);
    let rows = tools::diff_lines(&lines[0], &lines[1], &o, syncs, stop)?;
    Ok(Loaded { sides, rows, same })
}

/// The window's state. The rows are the model: each holds the line of the left and of the right file, None where a side has no line.
pub struct Cmp {
    pub(crate) paths: [String; 2],
    /// the files the last comparison read; saving writes to these
    src: [PathBuf; 2],
    sides: [Side; 2],
    pub(crate) rows: Vec<DiffRow>,
    loaded: bool,
    same: bool,
    /// the next result starts at the first difference (set by a comparison of the files, not by an edit)
    fresh: bool,
    /// per row (per 16 bytes in binary mode): differs
    diff: Vec<bool>,
    blocks: Vec<(usize, usize)>,
    /// line number per side and row (0 = no line)
    nums: [Vec<usize>; 2],
    /// the rows shown (None = a gap)
    view: Vec<Option<usize>>,
    dirty: [bool; 2],
    enc: [u8; 2],
    /// "Groß und klein unterscheiden", "Tell capitals from small letters", "Häufige Zeilen nicht zum Ausrichten nehmen"
    case: bool,
    spaces: bool,
    often: bool,
    only: bool,
    extra: usize,
    binary: bool,
    edit: bool,
    vertical: bool,
    /// font family (0 fixed ANSI, 1 fixed DOS, 2 variable) and size in points
    font: (usize, f32),
    font_ui: Option<(usize, f32)>,
    syncs: Vec<(usize, usize)>,
    cur: usize,
    side: usize,
    /// scroll position of the panes, in points
    scroll: f32,
    /// a row to scroll to in the next frame
    want: Option<usize>,
    /// side and text of the search bar
    find: Option<(usize, String)>,
    undo: Vec<Vec<(usize, usize, Option<String>)>>,
    /// the cell a run of typing goes into (one undo step per run)
    typing: Option<(usize, usize)>,
    work: Option<(mpsc::Receiver<io::Result<Loaded>>, tools::Stop)>,
    pub(crate) status: String,
    ask: Option<Pending>,
    chooser: Option<Chooser>,
    pick: form::Pick,
    close_req: bool,
}

impl Cmp {
    fn new(app: &App) -> Cmp {
        let s = &app.set;
        let flag = |k: &str, d: bool| match s.free(k) {
            "" => d,
            v => v == "1",
        };
        let font = s
            .free("cmp.font")
            .split_once('\t')
            .and_then(|(f, p)| {
                Some((f.parse::<usize>().ok()?.min(2), p.parse::<f32>().ok().filter(|p| (4.0..=72.0).contains(p))?))
            })
            .unwrap_or((0, 9.0));
        Cmp {
            paths: [String::new(), String::new()],
            src: Default::default(),
            sides: Default::default(),
            rows: vec![],
            loaded: false,
            same: false,
            fresh: false,
            diff: vec![],
            blocks: vec![],
            nums: Default::default(),
            view: vec![],
            dirty: [false; 2],
            enc: [0; 2],
            case: flag("cmp.case", false),
            spaces: flag("cmp.spaces", true),
            often: flag("cmp.often", true),
            only: false,
            extra: s.free("cmp.extra").parse().ok().filter(|n| *n <= 20).unwrap_or(2),
            binary: false,
            edit: false,
            vertical: flag("cmp.layout", false),
            font,
            font_ui: None,
            syncs: vec![],
            cur: 0,
            side: 0,
            scroll: 0.0,
            want: None,
            find: None,
            undo: vec![],
            typing: None,
            work: None,
            status: String::new(),
            ask: None,
            chooser: None,
            pick: form::Pick::default(),
            close_req: false,
        }
    }

    fn opts(&self) -> CmpOpts {
        CmpOpts { ignore_case: !self.case, ignore_spaces: self.spaces, ignore_often: self.often }
    }

    /// The lines of one side (the rows that have a line there).
    fn lines(&self, s: usize) -> Vec<String> {
        self.rows.iter().filter_map(|r| cell(r, s).clone()).collect()
    }

    fn is_dirty(&self, s: usize) -> bool {
        let side = &self.sides[s];
        self.loaded && !self.binary && side.editable && encode(&self.lines(s), side).is_none_or(|b| b != side.raw)
    }

    /// Number of rows the panes show: text rows, or 16-byte rows in binary mode.
    fn row_count(&self) -> usize {
        if self.binary {
            self.sides[0].raw.len().max(self.sides[1].raw.len()).div_ceil(HEX)
        } else {
            self.rows.len()
        }
    }

    /// Recomputes what the panes show from the rows: differences, blocks, line numbers, the visible rows.
    fn rebuild(&mut self) {
        let diff = if self.binary {
            hex_diff(&self.sides[0].raw, &self.sides[1].raw)
        } else {
            let o = self.opts();
            self.rows.iter().map(|r| differs(r, &o)).collect()
        };
        let rows = &self.rows;
        self.nums = [0, 1].map(|s| {
            let mut c = 0;
            rows.iter()
                .map(|r| {
                    if cell(r, s).is_some() {
                        c += 1;
                        c
                    } else {
                        0
                    }
                })
                .collect()
        });
        self.blocks = blocks(&diff);
        self.diff = diff;
        self.dirty = [0, 1].map(|s| self.is_dirty(s));
        let n = self.row_count();
        self.view = view(n, &self.blocks, self.only.then_some(self.extra));
        self.cur = self.cur.min(n.saturating_sub(1));
    }

    fn count_text(&self, de: bool) -> String {
        if self.same {
            return tr(de, "Die beiden Dateien haben den gleichen Inhalt!", "The two files have the same content!")
                .into();
        }
        format!("{} {}", self.blocks.len(), tr(de, "Abweichung(en)", "difference(s)"))
    }

    /// Starts a comparison in a thread; the window polls for the result. A running one is stopped first.
    fn spawn(&mut self, src: Src) {
        if let Some((_, stop)) = &self.work {
            stop.store(true, Ordering::Relaxed);
        }
        let (tx, rx) = mpsc::channel();
        let stop = tools::Stop::default();
        let (s2, o, syncs) = (stop.clone(), self.opts(), self.syncs.clone());
        std::thread::spawn(move || {
            let _ = tx.send(work(src, o, &syncs, &s2));
        });
        self.work = Some((rx, stop));
    }

    fn poll(&mut self, de: bool) {
        let got = match &self.work {
            Some((rx, _)) => rx.try_recv(),
            None => return,
        };
        match got {
            Err(mpsc::TryRecvError::Empty) => {}
            Ok(Ok(l)) => {
                self.work = None;
                self.sides = l.sides;
                self.rows = l.rows;
                self.loaded = true;
                self.same = l.same;
                self.undo.clear();
                self.typing = None;
                self.rebuild();
                if std::mem::take(&mut self.fresh) {
                    self.cur = self.blocks.first().map_or(0, |b| b.0);
                    self.want = Some(self.cur);
                }
                self.status = self.count_text(de);
            }
            Ok(Err(e)) => {
                self.work = None;
                self.status = if e.kind() == io::ErrorKind::Interrupted {
                    tr(de, "Abgebrochen", "Cancelled").into()
                } else {
                    e.to_string()
                };
            }
            Err(mpsc::TryRecvError::Disconnected) => self.work = None,
        }
    }

    /// Compares the two files named in the fields, read from disk. Unsaved edits are the caller's question.
    fn compare(&mut self, app: &mut App) {
        let de = app.de;
        let paths: [String; 2] = [self.paths[0].trim().to_string(), self.paths[1].trim().to_string()];
        if paths.iter().any(|p| p.is_empty()) {
            self.status = tr(de, "Bitte zwei Dateien angeben.", "Please give two files.").into();
            return;
        }
        if let Some(p) = paths.iter().find(|p| !Path::new(p).is_file()) {
            self.status = format!("{} {p}", tr(de, "Keine Datei:", "No file:"));
            return;
        }
        for (s, p) in paths.iter().enumerate() {
            form::remember(&mut app.set, HIST[s], p);
        }
        self.paths = paths;
        self.src = [PathBuf::from(&self.paths[0]), PathBuf::from(&self.paths[1])];
        self.syncs.clear();
        self.undo.clear();
        self.typing = None;
        self.fresh = true;
        self.status = tr(de, "Vergleiche ...", "Comparing ...").into();
        self.spawn(Src::Disk(self.src.clone(), self.enc));
        app.save_conf();
    }

    /// One of the three boxes changed: it is kept, and the rows are compared again.
    fn options_changed(&mut self, app: &mut App) {
        app.set.set_free("cmp.case", if self.case { "1" } else { "0" });
        app.set.set_free("cmp.spaces", if self.spaces { "1" } else { "0" });
        app.set.set_free("cmp.often", if self.often { "1" } else { "0" });
        app.save_conf();
        if self.loaded && self.work.is_none() {
            self.spawn(Src::Mem(self.sides.clone(), self.rows.clone()));
        }
    }

    fn persist(&self, app: &mut App) {
        app.set.set_free("cmp.extra", &self.extra.to_string());
        app.set.set_free("cmp.layout", if self.vertical { "1" } else { "0" });
        app.set.set_free("cmp.font", &format!("{}\t{}", self.font.0, self.font.1));
        app.save_conf();
    }

    /// Asks first when there are unsaved changes; true = go ahead.
    fn guard(&mut self, p: Pending) -> bool {
        if self.dirty.iter().any(|d| *d) {
            self.ask = Some(p);
            false
        } else {
            true
        }
    }

    /// Writes every changed side. False = something failed (the error is shown).
    fn save(&mut self, app: &mut App) -> bool {
        let de = app.de;
        for s in 0..2 {
            if !self.dirty[s] {
                continue;
            }
            let Some(bytes) = encode(&self.lines(s), &self.sides[s]) else {
                app.error(tr(
                    de,
                    "Ein Zeichen ist in dieser Codierung nicht darstellbar. Nichts gespeichert.",
                    "A character cannot be written in this encoding. Nothing was saved.",
                ));
                return false;
            };
            if let Err(e) = write_safe(&self.src[s], &bytes) {
                app.error(e);
                return false;
            }
            self.sides[s].size = bytes.len() as u64;
            self.sides[s].raw = bytes;
        }
        self.typing = None;
        self.rebuild();
        self.status = tr(de, "Gespeichert.", "Saved.").into();
        true
    }

    /// Records the value a cell had before an edit; a run of typing in one cell is one undo step.
    fn remember(&mut self, k: usize, s: usize, before: Option<String>) {
        if self.typing != Some((k, s)) {
            self.undo.push(vec![(k, s, before)]);
        }
        self.typing = Some((k, s));
    }

    fn undo_last(&mut self) {
        let Some(group) = self.undo.pop() else { return };
        for (k, s, old) in group {
            *cell_mut(&mut self.rows[k], s) = old;
        }
        self.typing = None;
        self.rebuild();
    }

    /// Moves the cursor to the next or previous difference.
    fn jump(&mut self, de: bool, forward: bool) {
        match next_block(&self.blocks, self.cur, forward) {
            Some(k) => {
                self.cur = k;
                self.want = Some(k);
            }
            None => self.status = tr(de, "Kein weiterer Unterschied.", "No further difference.").into(),
        }
    }

    /// "Sync: 1": the rows under the cursor on both sides become a pair that the comparison keeps.
    fn sync(&mut self, de: bool) {
        let Some(p) = sync_pair(&self.rows, self.cur) else {
            self.status = tr(
                de,
                "Bitte eine Zeile wählen, die auf beiden Seiten Text hat.",
                "Please pick a row with text on both sides.",
            )
            .into();
            return;
        };
        add_sync(&mut self.syncs, p);
        self.undo.clear();
        self.typing = None;
        self.spawn(Src::Mem(self.sides.clone(), self.rows.clone()));
    }

    fn set_enc(&mut self, app: &mut App, s: usize, e: u8) {
        if self.enc[s] == e {
            return;
        }
        self.enc[s] = e;
        if self.loaded && self.guard(Pending::Reload) {
            self.compare(app);
        }
    }

    /// Finds the next row whose text on `side` holds `text`, from the cursor; moves the cursor there.
    fn search(&mut self, de: bool, side: usize, text: &str) {
        let lines: Vec<Option<String>> =
            (0..self.row_count()).map(|k| line_of(&self.rows, &self.sides[side].raw, self.binary, k, side)).collect();
        match find_row(&lines, self.cur, true, text, !self.case) {
            Some(k) => {
                self.cur = k;
                self.side = side;
                self.want = Some(k);
            }
            None => self.status = tr(de, "Nicht gefunden.", "Not found.").into(),
        }
    }

    fn font_id(&self) -> FontId {
        let mut f = more::view_font(self.font.0);
        f.size = more::px(self.font.1);
        f
    }

    /// Opens the file list for side `s`, in the folder its field names (else the active panel's folder).
    fn chooser_at(&mut self, app: &App, s: usize) {
        let typed = Path::new(self.paths[s].trim());
        let dir = if typed.is_file() {
            typed.parent().map(Path::to_path_buf).unwrap_or_default()
        } else if typed.is_dir() {
            typed.to_path_buf()
        } else {
            app.panels[app.active].dir.clone()
        };
        self.chooser = Some(Chooser::open(s, dir));
    }

    fn view_pos(&self, k: usize) -> usize {
        self.view.iter().position(|v| *v == Some(k)).unwrap_or(0)
    }
}

/// Opens the window from the panels (the command "Vergleichen nach Inhalt").
pub fn start(app: &mut App) {
    let pair = pick_pair(app, app.active);
    let mut w = Cmp::new(app);
    if let Some((l, r)) = pair {
        w.paths = [l.display().to_string(), r.display().to_string()];
        w.compare(app);
    }
    app.tool(w);
}

/// Opens the comparison of two files that another window chose; that one waits behind it.
pub fn open_places(app: &mut App, l: (Place, String), r: (Place, String)) {
    let mut w = Cmp::new(app);
    w.paths = [l.0.text(app, &l.1), r.0.text(app, &r.1)];
    w.compare(app);
    app.over_tool(Dlg::Tool(Box::new(w)));
}

/// The two files a comparison from the panels starts with: two marked files, else the cursor file and the
/// file of the same name (or the cursor file) in the other panel. Local folders only.
fn pick_pair(app: &App, a: usize) -> Option<(PathBuf, PathBuf)> {
    let p = &app.panels[a];
    let dir = p.dir.clone();
    let marked: Vec<PathBuf> =
        p.entries.iter().filter(|e| e.selected && !e.is_dir).map(|e| dir.join(&e.name)).collect();
    if let [l, r] = marked.as_slice() {
        return Some((l.clone(), r.clone()));
    }
    let file = p.cur().filter(|e| !e.is_dir).map(|e| dir.join(&e.name)).filter(|f| f.is_file())?;
    let q = &app.panels[1 - a];
    if q.zip.is_some() || q.remote.is_some() {
        return None;
    }
    let odir = q.dir.clone();
    let twin = file.file_name().map(|n| odir.join(n)).filter(|t| t.is_file() && *t != file);
    let ocur = q.cur().filter(|e| !e.is_dir).map(|e| odir.join(&e.name));
    Some((file.clone(), twin.or(ocur)?))
}
/// The files of the folder: a click picks one, a double click takes it.
fn chooser_list(ui: &mut egui::Ui, c: &mut Chooser, done: &mut Option<PathBuf>) {
    egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
        for (i, f) in c.files.iter().enumerate() {
            let r = ui.selectable_label(c.sel == Some(i), f.as_str());
            if r.clicked() {
                c.sel = Some(i);
            }
            if r.double_clicked() {
                *done = Some(c.dir.join(f));
            }
        }
    });
}

/// Take the picked file, or cancel the chooser.
fn chooser_buttons(ui: &mut egui::Ui, de: bool, c: &mut Chooser, done: &mut Option<PathBuf>, close: &mut bool) {
    ui.horizontal(|ui| {
        if ui.add_enabled(c.sel.is_some(), egui::Button::new(tr(de, "Übernehmen", "Take"))).clicked() {
            *done = c.sel.map(|i| c.dir.join(&c.files[i]));
        }
        if ui.button(tr(de, "Abbrechen", "Cancel")).clicked() {
            *close = true;
        }
    });
}

/// What `Cmp::area` draws in: the pane's place and size, the side and the file's own colours.
struct AreaSpec<'a> {
    id: &'a str,
    both: bool,
    side: usize,
    h: f32,
    font: &'a FontId,
    rh: f32,
    p: Pal,
}

/// The rows as the panes show them, borrowed from the comparison.
struct Grid<'a> {
    view: &'a [Option<usize>],
    nums: &'a [Vec<usize>; 2],
    diff: &'a [bool],
    rows: &'a [DiffRow],
    files: &'a [Side; 2],
    editing: bool,
    editable: [bool; 2],
    binary: bool,
    cur: usize,
    cur_side: usize,
    font: &'a FontId,
    p: Pal,
    w: f32,
}

/// The cells of one line side by side, one per side shown; a click on a cell picks it.
fn line_cells(ui: &mut egui::Ui, g: &Grid, k: usize, sides: &[usize], rh: f32, picked: &mut AreaOut) {
    ui.horizontal(|ui| {
        for &s in sides {
            let (rect, resp) = ui.allocate_exact_size(egui::vec2(g.w, rh), Sense::click());
            if resp.clicked() {
                picked.0 = Some((k, s));
            }
            draw_cell(ui, g, k, s, rect, picked);
        }
    });
}

/// A cell being edited: a field in which the text is typed; the focus and the change are reported.
fn edit_cell(
    ui: &mut egui::Ui,
    g: &Grid,
    (k, s): (usize, usize),
    ink: Color32,
    rect: egui::Rect,
    picked: &mut AreaOut,
) {
    let before = cell(&g.rows[k], s).clone();
    let mut tmp = before.clone().unwrap_or_default();
    let te = egui::TextEdit::singleline(&mut tmp)
        .font(g.font.clone())
        .text_color(ink)
        .frame(egui::Frame::NONE)
        .desired_width(g.w)
        .id_salt((k, s));
    let r = ui.put(rect, te);
    if r.gained_focus() {
        picked.0 = Some((k, s));
    }
    if r.changed() {
        picked.1 = Some((k, s, before, tmp));
    }
}

/// One cell of a pane: the hex or text it shows, the field to type in when editing, and the cursor's frame.
/// `picked` gets the cell clicked (set by the caller) or focused, and the edit made.
fn draw_cell(ui: &mut egui::Ui, g: &Grid, k: usize, s: usize, rect: egui::Rect, picked: &mut AreaOut) {
    let p = g.p;
    if g.binary {
        let job = hex_job(&g.files[s].raw, &g.files[1 - s].raw, k, g.font, p);
        let galley = ui.fonts_mut(|f| f.layout_job(job));
        ui.painter().with_clip_rect(rect).galley(rect.min, galley, p.same);
    } else {
        let (ink, back) = if g.diff[k] { (p.diff, Some(p.diff_back)) } else { (p.same, p.same_back) };
        if let Some(b) = back {
            ui.painter().rect_filled(rect, 0.0, b);
        }
        if g.editing && g.editable[s] {
            edit_cell(ui, g, (k, s), ink, rect, picked);
        } else {
            let text = cell(&g.rows[k], s).as_deref().unwrap_or("");
            let pal = Pal { same: ink, same_back: None, ..p };
            let job = text_job(&num(g.nums[s][k]), text, 0..0, g.font, pal);
            let galley = ui.fonts_mut(|f| f.layout_job(job));
            ui.painter().with_clip_rect(rect).galley(rect.min, galley, ink);
        }
    }
    if k == g.cur && s == g.cur_side {
        ui.painter().rect_stroke(rect.shrink(0.5), 0.0, Stroke::new(1.0, p.same), StrokeKind::Inside);
    }
}

/// The cell clicked and the edit made, see `Cmp::area`.
type AreaOut = (Option<(usize, usize)>, Option<(usize, usize, Option<String>, String)>);

impl Cmp {
    /// The rows of the pane(s): side by side (`both`), or the one pane `side`. Returns the cell clicked and the edit made.
    fn area(&mut self, ui: &mut egui::Ui, spec: AreaSpec) -> AreaOut {
        let AreaSpec { id, both, side, h, font, rh, p } = spec;
        let w_all = ui.available_width();
        let w = if both { (w_all - 6.0) / 2.0 } else { w_all };
        if let Some(k) = self.want.take() {
            self.scroll = self.view_pos(k) as f32 * rh;
        }
        let editing = self.edit && !self.binary && self.work.is_none();
        let editable = [self.sides[0].editable, self.sides[1].editable];
        let sides: Vec<usize> = if both { vec![0, 1] } else { vec![side] };
        let g = Grid {
            view: &self.view,
            nums: &self.nums,
            diff: &self.diff,
            rows: &self.rows,
            files: &self.sides,
            editing,
            editable,
            binary: self.binary,
            cur: self.cur,
            cur_side: self.side,
            font,
            p,
            w,
        };
        let mut picked: AreaOut = (None, None);
        let out = egui::ScrollArea::vertical()
            .id_salt(id)
            .auto_shrink([false, false])
            .max_height(h)
            .min_scrolled_height(h)
            .vertical_scroll_offset(self.scroll)
            .show_rows(ui, rh, g.view.len(), |ui, range| {
                for v in range {
                    let Some(k) = g.view[v] else {
                        let (r, _) = ui.allocate_exact_size(egui::vec2(w_all, rh / 2.0), Sense::hover());
                        ui.painter().hline(r.x_range(), r.center().y, Stroke::new(1.0, p.diff_back));
                        continue;
                    };
                    line_cells(ui, &g, k, &sides, rh, &mut picked);
                }
            });
        self.scroll = out.state.clamped_offset().y;
        let line = ui.visuals().widgets.noninteractive.bg_stroke;
        ui.painter().rect_stroke(out.inner_rect, 0.0, line, StrokeKind::Outside);
        if both {
            ui.painter().vline(out.inner_rect.center().x, out.inner_rect.y_range(), line);
        }
        picked
    }

    /// The two lines under the cursor, one above the other, with the differing characters marked.
    fn strip(&self, ui: &mut egui::Ui, font: &FontId, rh: f32, p: Pal) {
        let w = ui.available_width();
        let k = self.cur;
        for s in 0..2 {
            let (rect, _) = ui.allocate_exact_size(egui::vec2(w, rh), Sense::hover());
            if self.binary {
                let g = ui.fonts_mut(|f| f.layout_job(hex_job(&self.sides[s].raw, &self.sides[1 - s].raw, k, font, p)));
                ui.painter().with_clip_rect(rect).galley(rect.min, g, p.same);
                continue;
            }
            let Some(r) = self.rows.get(k) else { continue };
            let text = cell(r, s).as_deref().unwrap_or("");
            let marks = match (&r.l, &r.r) {
                _ if !self.diff.get(k).copied().unwrap_or(false) => 0..0,
                (Some(a), Some(b)) => {
                    let (x, y): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
                    let (mx, my) = diff_span(&x, &y);
                    if s == 0 {
                        mx
                    } else {
                        my
                    }
                }
                _ => 0..text.chars().count(),
            };
            let g = ui.fonts_mut(|f| {
                f.layout_job(text_job(&num(self.nums[s].get(k).copied().unwrap_or(0)), text, marks, font, p))
            });
            ui.painter().with_clip_rect(rect).galley(rect.min, g, p.same);
        }
    }
}

impl form::Tool for Cmp {
    fn show(&mut self, app: &mut App, ctx: &egui::Context, enter: bool) -> bool {
        let de = app.de;
        self.poll(de);
        if self.work.is_some() {
            ctx.request_repaint_after(Duration::from_millis(50));
        }
        if self.pick.is_open() {
            if let Some(dir) = self.pick.show(app, ctx, enter) {
                if let Some(c) = self.chooser.as_mut() {
                    *c = Chooser::open(c.side, dir);
                }
            }
        }
        let sub = self.chooser.is_some() || self.pick.is_open() || self.ask.is_some() || self.font_ui.is_some();
        let enter = enter && !sub;
        let width = ctx.content_rect().width().min(960.0) - 20.0;
        let esc = form::window(ctx, "cmp", tr(de, "Inhalte vergleichen", "Compare contents"), width, |ui| {
            self.body(ui, app, enter)
        });
        let mut keep = true;
        if ((esc && !sub) || std::mem::take(&mut self.close_req)) && self.guard(Pending::Close) {
            keep = false;
        }
        self.chooser_ui(app, ctx);
        if let Some(p) = self.ask {
            keep = self.question(app, ctx, p) && keep;
        }
        self.font_window(app, ctx);
        keep
    }
}

impl Cmp {
    /// The question before losing unsaved changes; false = the window closes now.
    fn question(&mut self, app: &mut App, ctx: &egui::Context, p: Pending) -> bool {
        let de = app.de;
        let mut choice = None;
        let esc = form::window(ctx, "cmp-ask", tr(de, "Änderungen", "Changes"), 420.0, |ui| {
            ui.label(tr(de, "Es gibt ungespeicherte Änderungen. Speichern?", "There are unsaved changes. Save them?"));
            ui.horizontal(|ui| {
                if ui.button(tr(de, "Speichern", "Save")).clicked() {
                    choice = Some(0);
                }
                if ui.button(tr(de, "Verwerfen", "Discard")).clicked() {
                    choice = Some(1);
                }
                if ui.button(tr(de, "Abbrechen", "Cancel")).clicked() {
                    choice = Some(2);
                }
            });
        });
        let Some(c) = choice.or(esc.then_some(2)) else {
            return true;
        };
        self.ask = None;
        match c {
            0 if !self.save(app) => true,
            0 | 1 => match p {
                Pending::Close => false,
                Pending::Reload => {
                    self.compare(app);
                    true
                }
            },
            _ => true,
        }
    }

    /// The file list behind ">>"; a chosen file goes into its field.
    fn chooser_ui(&mut self, app: &mut App, ctx: &egui::Context) {
        let de = app.de;
        let Some(mut c) = self.chooser.take() else { return };
        let (mut done, mut close, mut to_pick) = (None, false, false);
        let esc = form::window(ctx, "cmp-file", tr(de, "Datei wählen", "Choose a file"), 520.0, |ui| {
            ui.horizontal(|ui| {
                ui.label(c.dir.display().to_string());
                if ui.button(tr(de, "Ordner...", "Folder...")).clicked() {
                    to_pick = true;
                }
            });
            chooser_list(ui, &mut c, &mut done);
            chooser_buttons(ui, de, &mut c, &mut done, &mut close);
        });
        if let Some(p) = done {
            self.paths[c.side] = p.display().to_string();
        } else if to_pick {
            self.pick.open(app, &c.dir);
            self.chooser = Some(c);
        } else if !(close || esc) {
            self.chooser = Some(c);
        }
    }

    fn font_window(&mut self, app: &mut App, ctx: &egui::Context) {
        let de = app.de;
        let Some((mut fam, mut pt)) = self.font_ui else { return };
        let names = [
            tr(de, "Festbreite (ANSI)", "Fixed width (ANSI)"),
            tr(de, "Festbreite (DOS)", "Fixed width (DOS)"),
            tr(de, "Variabel", "Variable"),
        ];
        let mut out = None;
        let esc = form::window(ctx, "cmp-font", tr(de, "Schriftart", "Font"), 360.0, |ui| {
            for (i, n) in names.iter().enumerate() {
                ui.selectable_value(&mut fam, i, *n);
            }
            ui.horizontal(|ui| {
                ui.label(tr(de, "Größe in Punkt:", "Size in points:"));
                ui.add(egui::DragValue::new(&mut pt).range(4.0..=72.0).speed(0.2));
            });
            ui.horizontal(|ui| {
                if ui.button("   OK   ").clicked() {
                    out = Some(Some((fam, pt)));
                }
                if ui.button(tr(de, "Standard", "Default")).clicked() {
                    out = Some(Some((0, 9.0)));
                }
                if ui.button(tr(de, "Abbrechen", "Cancel")).clicked() {
                    out = Some(None);
                }
            });
        });
        match out {
            Some(Some(f)) => {
                self.font = f;
                self.font_ui = None;
                self.persist(app);
            }
            Some(None) => self.font_ui = None,
            None if esc => self.font_ui = None,
            None => self.font_ui = Some((fam, pt)),
        }
    }

    /// The window's content: the fields and buttons, the panes, the strip, the status line.
    fn body(&mut self, ui: &mut egui::Ui, app: &mut App, enter: bool) {
        let de = app.de;
        ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
        let fw = (ui.available_width() - 62.0) / 2.0;
        self.path_row(ui, app, fw);
        let idle = self.work.is_none();
        let shown = self.loaded && !self.blocks.is_empty();
        if enter && self.paths.iter().all(|p| !p.trim().is_empty()) && self.guard(Pending::Reload) {
            self.compare(app);
        }
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                self.action_row(ui, app, shown);
                self.option_row(ui, app, idle);
            });
            ui.vertical(|ui| {
                let before = (self.case, self.spaces, self.often);
                ui.checkbox(&mut self.case, tr(de, "Groß und klein unterscheiden", "Tell capitals from small letters"));
                ui.checkbox(
                    &mut self.spaces,
                    tr(de, "Mehrere Leerzeichen wie eins behandeln", "Treat several spaces like one"),
                );
                ui.checkbox(
                    &mut self.often,
                    tr(de, "Häufige Zeilen nicht zum Ausrichten nehmen", "Do not align by frequent lines"),
                );
                if before != (self.case, self.spaces, self.often) {
                    self.options_changed(app);
                }
            });
        });
        self.panes(ui);
        self.find_bar(ui, app);
        self.status_row(ui, app);
    }

    /// The two file fields with their choosers.
    fn path_row(&mut self, ui: &mut egui::Ui, app: &mut App, fw: f32) {
        let de = app.de;
        let (hl, hr) = (form::history(&app.set, HIST[0]), form::history(&app.set, HIST[1]));
        let choose = tr(de, "Datei wählen", "Choose a file");
        ui.horizontal(|ui| {
            form::field(ui, "cmp-left", &mut self.paths[0], &hl, fw);
            if ui.add_sized([25.0, 21.0], egui::Button::new(">>")).on_hover_text(choose).clicked() {
                self.chooser_at(app, 0);
            }
            form::field(ui, "cmp-right", &mut self.paths[1], &hr, fw);
            if ui.add_sized([25.0, 21.0], egui::Button::new(">>")).on_hover_text(choose).clicked() {
                self.chooser_at(app, 1);
            }
        });
    }

    /// Compare, the jumps between differences, the font, the search buttons and the binary switch.
    fn action_row(&mut self, ui: &mut egui::Ui, app: &mut App, shown: bool) {
        let de = app.de;
        ui.horizontal(|ui| {
            if ui.button(tr(de, "Vergleichen", "Compare")).clicked() && self.guard(Pending::Reload) {
                self.compare(app);
            }
            if ui.add_enabled(shown, egui::Button::new(tr(de, "Nächste Abweichung", "Next difference"))).clicked() {
                self.jump(de, true);
            }
            if ui.add_enabled(shown, egui::Button::new(tr(de, "Vorige Abweichung", "Previous difference"))).clicked() {
                self.jump(de, false);
            }
            if ui.button(tr(de, "Schriftart", "Font")).clicked() {
                self.font_ui = Some(self.font);
            }
            self.search_buttons(ui, de);
            let mut bin = self.binary;
            if ui.checkbox(&mut bin, tr(de, "Binär", "Binary")).changed() {
                self.binary = bin;
                self.edit &= !bin;
                self.rebuild();
            }
        });
    }

    /// One search button per pane; it opens the search bar for that pane.
    fn search_buttons(&mut self, ui: &mut egui::Ui, de: bool) {
        for s in 0..2 {
            let (icon, tip) = if s == 0 {
                ("🔍", tr(de, "Im linken Fenster suchen", "Search the left pane"))
            } else {
                ("🔎", tr(de, "Im rechten Fenster suchen", "Search the right pane"))
            };
            if ui.add_sized([25.0, 21.0], egui::Button::new(icon)).on_hover_text(tip).clicked() {
                let text = self.find.take().map(|f| f.1).unwrap_or_default();
                self.find = Some((s, text));
            }
        }
    }

    /// The edit mode, the extra-lines choice, the pairing of lines, the layout, saving and the encodings.
    fn option_row(&mut self, ui: &mut egui::Ui, app: &mut App, idle: bool) {
        let de = app.de;
        ui.horizontal(|ui| {
            let on = self.loaded && !self.binary;
            if ui.add_enabled(on, egui::Button::new(tr(de, "Editiermodus", "Edit mode")).selected(self.edit)).clicked()
            {
                self.edit = !self.edit;
            }
            if ui
                .checkbox(
                    &mut self.only,
                    tr(de, "Gleiches ausblenden, Zeilen drumherum:", "Hide what is equal, lines around it:"),
                )
                .changed()
            {
                self.rebuild();
            }
            ui.add_enabled_ui(self.only, |ui| {
                let mut i = self.extra;
                if form::combo(ui, "cmp-extra", &mut i, &NUMS, 45.0) {
                    self.extra = i;
                    self.rebuild();
                    self.persist(app);
                }
            });
            self.pane_tools(ui, app, de, idle);
        });
    }

    /// Pairing of the lines, the layout, saving and the encodings of both panes.
    fn pane_tools(&mut self, ui: &mut egui::Ui, app: &mut App, de: bool, idle: bool) {
        ui.horizontal(|ui| {
            let tip = tr(
                de,
                "Die Zeilen unter dem Cursor beider Fenster paaren",
                "Pair the lines under the cursor of both panes",
            );
            if ui.add_enabled(self.loaded && idle, egui::Button::new("Sync: 1")).on_hover_text(tip).clicked() {
                self.sync(de);
            }
            let tip = tr(de, "Nebeneinander / untereinander", "Side by side / one above the other");
            if ui.button("⇆").on_hover_text(tip).clicked() {
                self.vertical = !self.vertical;
                self.persist(app);
            }
            let unsaved = idle && self.dirty.iter().any(|d| *d);
            let tip = tr(de, "Geänderte Dateien speichern", "Save the changed files");
            if ui.add_enabled(unsaved, egui::Button::new("💾")).on_hover_text(tip).clicked() {
                self.save(app);
            }
            self.encoding_menu(ui, app, de);
        });
    }

    /// The encodings of both panes, as one menu button.
    fn encoding_menu(&mut self, ui: &mut egui::Ui, app: &mut App, de: bool) {
        let label = format!("{}<->{}", ENC[self.enc[0] as usize], ENC[self.enc[1] as usize]);
        ui.menu_button(label, |ui| {
            for s in 0..2 {
                ui.label(tr(de, if s == 0 { "Links" } else { "Rechts" }, if s == 0 { "Left" } else { "Right" }));
                self.encoding_entries(ui, app, s);
            }
        });
    }

    /// The encodings to pick for side `s`; a pick sets it at once.
    fn encoding_entries(&mut self, ui: &mut egui::Ui, app: &mut App, s: usize) {
        for e in 0..4u8 {
            if ui.selectable_label(self.enc[s] == e, ENC[e as usize]).clicked() {
                self.set_enc(app, s, e);
                ui.close();
            }
        }
    }

    fn panes(&mut self, ui: &mut egui::Ui) {
        let font = self.font_id();
        let rh = ui.fonts_mut(|f| f.row_height(&font)) + 2.0;
        let p = pal(ui);
        let screen = ui.ctx().content_rect().height();
        let h = (screen * 0.85 - 170.0 - if self.find.is_some() { 30.0 } else { 0.0 }).max(120.0);
        let area_h = (h - (2.0 * rh + 8.0)).max(60.0);
        let (hit, edit) = if self.vertical {
            let each = (area_h - 6.0) / 2.0;
            let (a, b) = self.area(ui, AreaSpec { id: "cmp-p0", both: false, side: 0, h: each, font: &font, rh, p });
            ui.separator();
            let (c, d) = self.area(ui, AreaSpec { id: "cmp-p1", both: false, side: 1, h: each, font: &font, rh, p });
            (a.or(c), b.or(d))
        } else {
            self.area(ui, AreaSpec { id: "cmp-rows", both: true, side: 0, h: area_h, font: &font, rh, p })
        };
        if let Some((k, s)) = hit {
            self.cur = k;
            self.side = s;
        }
        if let Some((k, s, before, now)) = edit {
            *cell_mut(&mut self.rows[k], s) = Some(now);
            self.remember(k, s, before);
            self.rebuild();
        }
        ui.separator();
        self.strip(ui, &font, rh, p);
    }

    fn find_bar(&mut self, ui: &mut egui::Ui, app: &mut App) {
        let de = app.de;
        let Some((side, mut text)) = self.find.take() else {
            return;
        };
        let (mut go, mut close) = (false, false);
        ui.horizontal(|ui| {
            let which = if side == 0 { tr(de, "linken", "left") } else { tr(de, "rechten", "right") };
            ui.label(format!("{} {which} {}:", tr(de, "Suchen im", "Search the"), tr(de, "Fenster", "pane")));
            let te = ui.add(egui::TextEdit::singleline(&mut text).desired_width(300.0));
            if te.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                go = true;
            }
            if ui.button(tr(de, "Weitersuchen", "Find next")).clicked() {
                go = true;
            }
            if ui.button(tr(de, "Suche beenden", "Close search")).clicked() {
                close = true;
            }
        });
        if go && !text.is_empty() {
            self.search(de, side, &text);
        }
        if !close {
            self.find = Some((side, text));
        }
    }

    fn status_row(&mut self, ui: &mut egui::Ui, app: &mut App) {
        let de = app.de;
        let idle = self.work.is_none();
        let (mut copy_from, mut undo, mut stop, mut close) = (None, false, false, false);
        ui.horizontal(|ui| {
            ui.label(if self.status.is_empty() { tr(de, "Bereit", "Ready").to_string() } else { self.status.clone() });
            if !idle {
                ui.add(egui::ProgressBar::new(0.0).animate(true).desired_width(160.0));
                stop = ui.button(tr(de, "Abbrechen", "Cancel")).clicked();
            }
            if self.edit && !self.binary {
                (copy_from, undo) = self.edit_buttons(ui, de, idle);
            }
            close = ui.button(tr(de, "Schließen", "Close")).clicked();
        });
        if stop {
            if let Some((_, s)) = &self.work {
                s.store(true, Ordering::Relaxed);
            }
        }
        if undo {
            self.undo_last();
        }
        if let Some(from) = copy_from {
            self.copy_cursor_block(de, from);
        }
        if close {
            self.close_req = true;
        }
    }

    /// Block to the right or left, and undo; returns the side a block is copied from, and whether to undo.
    fn edit_buttons(&self, ui: &mut egui::Ui, de: bool, idle: bool) -> (Option<usize>, bool) {
        let mut copy_from = None;
        if ui
            .add_enabled(idle && self.loaded, egui::Button::new(tr(de, "Block nach rechts", "Block to the right")))
            .clicked()
        {
            copy_from = Some(0);
        }
        if ui
            .add_enabled(idle && self.loaded, egui::Button::new(tr(de, "Block nach links", "Block to the left")))
            .clicked()
        {
            copy_from = Some(1);
        }
        let undo =
            ui.add_enabled(idle && !self.undo.is_empty(), egui::Button::new(tr(de, "Rückgängig", "Undo"))).clicked();
        (copy_from, undo)
    }

    /// Copies the difference block under the cursor from side `from` to the other one.
    fn copy_cursor_block(&mut self, de: bool, from: usize) {
        match self.blocks.iter().find(|b| b.0 <= self.cur && self.cur < b.1).copied() {
            Some(b) => {
                let old = copy_block(&mut self.rows, b, from);
                self.undo.push(old);
                self.typing = None;
                self.rebuild();
            }
            None => {
                self.status =
                    tr(de, "Der Cursor steht auf keinem Unterschied.", "The cursor is not on a difference.").into()
            }
        }
    }
}

/// Waits (in the test rig) until the comparison in the window has its result.
#[cfg(test)]
pub fn settle(r: &mut crate::e2e::Rig) {
    let t = std::time::Instant::now();
    while form::state::<Cmp>(&mut r.app.dlg).is_some_and(|c| c.work.is_some()) {
        assert!(t.elapsed() < Duration::from_secs(20), "the comparison did not finish");
        std::thread::sleep(Duration::from_millis(5));
        r.run(vec![], crate::e2e::NONE);
    }
    r.settle();
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::e2e::*;
    use egui::Role;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    /// Rows as (left, right) text pairs, "-" for no line.
    fn pairs(rows: &[DiffRow]) -> Vec<(&str, &str)> {
        rows.iter().map(|r| (r.l.as_deref().unwrap_or("-"), r.r.as_deref().unwrap_or("-"))).collect()
    }

    fn diff(a: &[&str], b: &[&str], o: CmpOpts) -> Vec<DiffRow> {
        tools::diff_lines(&s(a), &s(b), &o, &[], &tools::Stop::default()).unwrap()
    }

    fn opts(ic: bool, sp: bool, of: bool) -> CmpOpts {
        CmpOpts { ignore_case: ic, ignore_spaces: sp, ignore_often: of }
    }

    fn blocks_of(rows: &[DiffRow], o: &CmpOpts) -> Vec<(usize, usize)> {
        blocks(&rows.iter().map(|r| differs(r, o)).collect::<Vec<_>>())
    }

    #[test]
    fn exact_compare_and_the_plain_diff() {
        let o = opts(false, false, false);
        let rows = diff(&["one", "two", "three", "four"], &["one", "TWO", "three", "extra", "four"], o);
        assert_eq!(
            pairs(&rows),
            [("one", "one"), ("two", "TWO"), ("three", "three"), ("-", "extra"), ("four", "four")]
        );
        assert_eq!(blocks_of(&rows, &o), [(1, 2), (3, 4)]);
        // a changed line is one row, not a deletion and an insertion
        let rows = diff(&["a", "x", "c"], &["a", "y", "c"], o);
        assert_eq!(pairs(&rows), [("a", "a"), ("x", "y"), ("c", "c")]);
        assert!(blocks_of(&diff(&["a", "b"], &["a", "b"], o), &o).is_empty());
        // the same row under the options: the fast path (exact) and the keyed one (case, spaces)
        let row = DiffRow { l: Some("A  b".into()), r: Some("a b".into()) };
        assert!(differs(&row, &o) && differs(&row, &opts(false, true, false)));
        assert!(!differs(&row, &opts(true, true, false)));
    }

    #[test]
    fn ignore_case_and_repeated_spaces() {
        let o = opts(false, false, false);
        assert_eq!(blocks_of(&diff(&["One"], &["one"], o), &o).len(), 1);
        let ic = opts(true, false, false);
        assert!(blocks_of(&diff(&["One"], &["one"], ic), &ic).is_empty());
        let sp = opts(false, true, false);
        assert!(blocks_of(&diff(&["a   b\t c"], &["a b c"], sp), &sp).is_empty());
        assert_eq!(blocks_of(&diff(&["a   b"], &["a b"], o), &o).len(), 1);
        // the rows keep the texts as they are
        assert_eq!(pairs(&diff(&["a   b"], &["a b"], sp)), [("a   b", "a b")]);
        assert_eq!(tools::key(" a \t b  ", &sp), " a b ");
    }

    #[test]
    fn often_lines_are_no_anchors() {
        // the empty last line of the left file is no anchor: the changed line and the lines after it stand as one block
        let a = ["one", "two", "three", "four", ""];
        let b = ["one", "two", ""];
        let on = opts(false, false, true);
        let rows = diff(&a, &b, on);
        assert_eq!(pairs(&rows), [("one", "one"), ("two", "two"), ("three", ""), ("four", "-"), ("", "-")]);
        assert_eq!(blocks_of(&rows, &on), [(2, 5)]);
        // with the option off the empty line is an anchor, and only "three" and "four" differ
        let off = opts(false, false, false);
        let rows = diff(&a, &b, off);
        assert_eq!(pairs(&rows), [("one", "one"), ("two", "two"), ("three", "-"), ("four", "-"), ("", "")]);
        assert_eq!(blocks_of(&rows, &off), [(2, 4)]);
        // a changed line between many empty lines keeps the empty lines equal
        let x = ["", "a", "", "b", "", "c", "", "d", "", "e"];
        let y = ["", "a", "", "b", "", "X", "", "d", "", "e"];
        let rows = diff(&x, &y, on);
        assert_eq!(blocks_of(&rows, &on), [(5, 6)]);
        assert_eq!(rows.len(), 10);
    }

    #[test]
    fn sync_pairs_split_the_comparison() {
        let (a, b) = (s(&["x", "a", "b", "y"]), s(&["a", "b", "x", "y"]));
        let o = opts(false, false, false);
        let plain = tools::diff_lines(&a, &b, &o, &[], &tools::Stop::default()).unwrap();
        assert_eq!(blocks_of(&plain, &o).len(), 2);
        // the pair "x" (left line 0, right line 2) splits the comparison: the parts before and after align on their own
        let synced = tools::diff_lines(&a, &b, &o, &[(0, 2)], &tools::Stop::default()).unwrap();
        assert_eq!(pairs(&synced), [("-", "a"), ("-", "b"), ("x", "x"), ("a", "-"), ("b", "-"), ("y", "y")]);
        assert_eq!(sync_pair(&synced, 2), Some((0, 2)));
        assert_eq!(sync_pair(&synced, 5), Some((3, 3)));
        assert_eq!(sync_pair(&synced, 0), None);
        let mut syncs = vec![];
        add_sync(&mut syncs, (0, 2));
        add_sync(&mut syncs, (3, 1));
        assert_eq!(syncs, [(0, 2)]);
        add_sync(&mut syncs, (3, 3));
        assert_eq!(syncs, [(0, 2), (3, 3)]);
    }

    #[test]
    fn view_with_extra_lines_and_gaps() {
        let o = opts(false, false, false);
        let rows =
            diff(&["1", "2", "3", "4", "5", "6", "7", "8", "9"], &["1", "2", "X", "4", "5", "6", "7", "Y", "9"], o);
        let b = blocks_of(&rows, &o);
        assert_eq!(b, [(2, 3), (7, 8)]);
        assert_eq!(view(rows.len(), &b, None).len(), 9);
        assert_eq!(view(rows.len(), &b, Some(0)), [Some(2), None, Some(7)]);
        assert_eq!(view(rows.len(), &b, Some(1)), [Some(1), Some(2), Some(3), None, Some(6), Some(7), Some(8)]);
        assert!(view(rows.len(), &blocks(&[false; 4]), Some(2)).is_empty());
    }

    #[test]
    fn navigation_steps_between_blocks() {
        let b = [(2, 3), (7, 8), (10, 12)];
        assert_eq!(next_block(&b, 0, true), Some(2));
        assert_eq!(next_block(&b, 2, true), Some(7));
        assert_eq!(next_block(&b, 9, true), Some(10));
        assert_eq!(next_block(&b, 10, true), None);
        assert_eq!(next_block(&b, 10, false), Some(7));
        assert_eq!(next_block(&b, 2, false), None);
        assert_eq!(next_block(&b, 9, false), Some(7));
    }

    #[test]
    fn binary_rows_and_their_differences() {
        let mut x: Vec<u8> = (0..40).collect();
        let mut y = x.clone();
        y[17] = 99;
        assert_eq!(hex_diff(&x, &y), [false, true, false]);
        // a longer file: its extra bytes differ
        y.extend([1, 2]);
        x.truncate(16);
        assert_eq!(hex_diff(&x, &y), [false, true, true]);
        assert!(hex_diff(&[], &[]).is_empty());
        let job = hex_job(&[65, 0, 66], &[65, 1], 0, &FontId::monospace(12.0), pal_for_test());
        assert!(job.text.starts_with("00000000  41 00 42"), "{}", job.text);
        assert_eq!((hex_char(65), hex_char(0)), ('A', '.'));
    }

    fn pal_for_test() -> Pal {
        Pal { same: Color32::BLACK, same_back: None, diff: Color32::RED, diff_back: Color32::GRAY }
    }

    #[test]
    fn the_differing_characters_are_marked() {
        let (a, b): (Vec<char>, Vec<char>) = ("3:three".chars().collect(), "3:".chars().collect());
        assert_eq!(diff_span(&a, &b), (2..7, 2..2));
        let (a, b): (Vec<char>, Vec<char>) = ("abXcd".chars().collect(), "abYcd".chars().collect());
        assert_eq!(diff_span(&a, &b), (2..3, 2..3));
    }

    #[test]
    fn copying_a_block_and_undoing_it() {
        let o = opts(false, false, false);
        let mut rows = diff(&["a", "x", "b"], &["a", "y", "z", "b"], o);
        let b = blocks_of(&rows, &o)[0];
        let old = copy_block(&mut rows, b, 0);
        // the right side now has the left lines of the block
        assert_eq!(rows.iter().filter_map(|r| r.r.clone()).collect::<Vec<_>>(), ["a", "x", "b"]);
        assert_eq!(old.len(), b.1 - b.0);
        // the undo group puts the old right side back
        for (k, s, v) in old {
            *cell_mut(&mut rows[k], s) = v;
        }
        assert_eq!(rows.iter().filter_map(|r| r.r.clone()).collect::<Vec<_>>(), ["a", "y", "z", "b"]);
        // and the other direction: the right block to the left
        let old = copy_block(&mut rows, (1, 3), 1);
        assert_eq!(rows.iter().filter_map(|r| r.l.clone()).collect::<Vec<_>>(), ["a", "y", "z", "b"]);
        assert_eq!(old.len(), 2);
    }

    #[test]
    fn search_finds_the_next_line_and_wraps() {
        let lines = vec![Some("alpha".to_string()), None, Some("Beta".to_string()), Some("beta two".to_string())];
        assert_eq!(find_row(&lines, 0, true, "beta", true), Some(2));
        assert_eq!(find_row(&lines, 2, true, "beta", true), Some(3));
        assert_eq!(find_row(&lines, 3, true, "alpha", true), Some(0));
        assert_eq!(find_row(&lines, 0, false, "beta", false), Some(3));
        assert_eq!(find_row(&lines, 0, true, "gamma", true), None);
    }

    #[test]
    fn reading_and_writing_keeps_the_bytes() {
        let dir = std::env::temp_dir().join(format!("twin-cmp-enc-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let cases: [(&str, &[u8], u8); 6] = [
            ("plain.txt", b"one\r\ntwo\r\n", 0),
            ("noend.txt", b"one\ntwo", 0),
            ("empty.txt", b"", 2),
            ("utf8.txt", "gr\u{fc}\u{df}e\n".as_bytes(), 2),
            ("bom8.txt", b"\xEF\xBB\xBFhi\n", 0),
            ("dos.txt", b"\x82x\n", 1),
        ];
        for (name, bytes, enc) in cases {
            let p = dir.join(name);
            fs::write(&p, bytes).unwrap();
            let (side, lines) = read_side(&p, enc).unwrap();
            assert!(side.editable, "{name}");
            assert_eq!(encode(&lines, &side).unwrap(), bytes, "{name}");
        }
        // UTF-16 with a big-endian mark: the byte order is kept
        let mut be = vec![0xFE, 0xFF];
        be.extend("ab\n".encode_utf16().flat_map(u16::to_be_bytes));
        let p = dir.join("be.txt");
        fs::write(&p, &be).unwrap();
        let (side, lines) = read_side(&p, 0).unwrap();
        assert_eq!((side.enc, lines.clone()), (3, vec!["ab".to_string()]));
        assert_eq!(encode(&lines, &side).unwrap(), be);
        // invalid UTF-8 is shown, but the file is read-only: writing it back would change it
        let p = dir.join("bad.txt");
        fs::write(&p, b"ok \xFF\n").unwrap();
        assert!(!read_side(&p, 2).unwrap().0.editable);
        // mixed line ends are read-only as well
        let p = dir.join("mixed.txt");
        fs::write(&p, b"a\r\nb\n").unwrap();
        assert!(!read_side(&p, 0).unwrap().0.editable);
        // a character the encoding cannot hold: no bytes for it
        let side = Side { enc: 1, editable: true, nl_end: true, ..Default::default() };
        assert!(encode(&s(&["\u{4e2d}"]), &side).is_none());
        // a file over the size ceiling is read-only
        let big = dir.join("big.txt");
        fs::write(&big, vec![b'a'; CAP + 1]).unwrap();
        let (side, _) = read_side(&big, 0).unwrap();
        assert!(!side.editable && side.size == CAP as u64 + 1);
        // the save goes through a file beside the target
        let target = dir.join("save.txt");
        fs::write(&target, b"old").unwrap();
        write_safe(&target, b"new").unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"new");
        assert!(!dir.join("save.txt.cmp-tmp").exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn decoding_follows_the_byte_order_mark_first() {
        assert_eq!(sniff(b"\xEF\xBB\xBFx", 0), (2, vec![0xEF, 0xBB, 0xBF]));
        assert_eq!(sniff(b"\xFF\xFEx\0", 0).0, 3);
        assert_eq!(sniff(b"x", 2), (2, vec![]));
        assert_eq!(decode(3, &[0xFF, 0xFE], &[b'a', 0, b'b', 0]), "ab");
        // without a mark UTF-16 is little endian
        assert_eq!(decode(3, &[], &[b'a', 0]), "a");
    }

    fn cmp_of(r: &mut Rig) -> &mut Cmp {
        form::state::<Cmp>(&mut r.app.dlg).expect("the comparison window is open")
    }

    #[test]
    fn the_window_opens_with_the_marked_files_and_compares_them() {
        let mut r = Rig::plain("cmp-open", &[("one.txt", "a\nb\nc\n"), ("two.txt", "a\nx\nc\n")]);
        r.mark(&["one.txt", "two.txt"]);
        r.menu("Dateien", "Vergleich nach Inhalt...");
        settle(&mut r);
        {
            let c = cmp_of(&mut r);
            assert_eq!(c.status, "1 Abweichung(en)");
            assert!(c.paths[0].ends_with("one.txt") && c.paths[1].ends_with("two.txt"));
            assert_eq!(c.cur, 1);
        }
        // the only difference is shown; going on says so
        r.click(Role::Button, "Nächste Abweichung", 0);
        assert_eq!(cmp_of(&mut r).status, "Kein weiterer Unterschied.");
        r.click(Role::Button, "Vorige Abweichung", 0);
        assert_eq!(cmp_of(&mut r).cur, 1);
        // only the differences, and the lines around them
        r.click(Role::CheckBox, "Gleiches ausblenden, Zeilen drumherum:", 0);
        assert_eq!(cmp_of(&mut r).view, [Some(0), Some(1), Some(2)]);
        // nothing changed: closing asks nothing
        r.click(Role::Button, "Schließen", 0);
        assert!(form::state::<Cmp>(&mut r.app.dlg).is_none());
    }

    #[test]
    fn nothing_suitable_opens_empty_fields() {
        let mut r = Rig::plain("cmp-empty", &[("one.txt", "a\n")]);
        // the cursor on the parent entry is no file: nothing to take
        r.on("..");
        r.menu("Dateien", "Vergleich nach Inhalt...");
        let c = cmp_of(&mut r);
        assert!(c.paths.iter().all(|p| p.is_empty()));
        assert!(!c.loaded);
    }

    #[test]
    fn identical_files_report_it() {
        let mut r = Rig::plain("cmp-same", &[("one.txt", "a\nb\n"), ("two.txt", "a\nb\n")]);
        r.mark(&["one.txt", "two.txt"]);
        r.menu("Dateien", "Vergleich nach Inhalt...");
        settle(&mut r);
        assert_eq!(cmp_of(&mut r).status, "Die beiden Dateien haben den gleichen Inhalt!");
    }
}
