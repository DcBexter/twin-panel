//! The window that compares two files by content ("Inhalte vergleichen"): the lines side by side with
//! the differences marked, a binary view, editing with a safe save, and a set of options.
use super::{find, form, fsops, ftpdlg, own_words, pack, sys, tr, App, Dlg, Path, PathBuf};
use crate::more;
use crate::more::Tip as _;
use crate::place::{at, Place};
use crate::raw::{self, Raw};
use crate::tools::{self, CmpOpts, DiffRow};
use eframe::egui::{self, text::LayoutJob, Color32, FontId, Sense, Stroke, StrokeKind};
use rust_bausteine::look;
use std::fs;
use std::io::{self, Read, Seek, Write};
use std::sync::{atomic::Ordering, mpsc, Arc};
use std::time::Duration;

// ponytail: the text mode reads the first 64 MB of a file, a longer one cannot be edited; the binary mode compares all
// of it, page by page. Two such files with short lines take four seconds and 1 GB: more needs rows without texts of their own
const CAP: u64 = if cfg!(test) { 1 << 20 } else { 64 << 20 };
/// Bytes per row of the binary view.
const HEX: usize = 16;
/// Characters of a line that are laid out from the left edge on: more than any window shows.
const SHOWN: usize = 1000;
/// A piece of a file read for the binary view.
const PAGE: u64 = 256 << 10;
// ponytail: a file with more places that differ shows the rest as one
const RUNS: usize = 1_000_000;
// The encodings are code pages; these have a number of their own.
const AUTO: u32 = u32::MAX;
const UTF8: u32 = 65001;
const U16LE: u32 = 1200;
const U16BE: u32 = 1201;
const NUMS: [&str; 21] = [
    "0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11", "12", "13", "14", "15", "16", "17", "18", "19", "20",
];
const HIST: [&str; 2] = ["cmp.left", "cmp.right"];
/// The settings of the further options.
const MORE: [&str; 3] = ["cmp.nospaces", "cmp.noblank", "cmp.lineends"];

/// The encodings to choose from, with their names.
fn encodings(de: bool) -> impl Iterator<Item = (u32, &'static str)> {
    let own = [(AUTO, tr(de, "Selbst erkennen", "Detect")), (U16LE, "UTF-16"), (U16BE, "UTF-16 BE")];
    own.into_iter().chain(ftpdlg::CODES.iter().filter_map(move |c| Some((c.2?, tr(de, c.0, c.1)))))
}

fn enc_name(enc: u32, de: bool) -> &'static str {
    match enc {
        AUTO => "Auto",
        0 => "ANSI",
        1 => "DOS",
        _ => encodings(de).find(|e| e.0 == enc).map_or("?", |e| e.1.split(' ').next().unwrap_or(e.1)),
    }
}

/// One file as it was read: the bytes (the saved state), how they decode, and whether its text can be written back as it is.
#[derive(Clone, Default)]
struct Side {
    raw: Arc<Vec<u8>>,
    size: u64,
    /// the code page; a byte order mark decides over the chosen one
    enc: u32,
    bom: Vec<u8>,
    /// how lines end: all with CR LF, all with LF, or None = mixed (then each line keeps its own end)
    crlf: Option<bool>,
    nl_end: bool,
    editable: bool,
}

/// Splits decoded text into lines: (lines, line ends, the last line has its end). A line keeps the CR of a CR LF.
fn split(text: &str) -> (Vec<String>, Option<bool>, bool) {
    let nl_end = text.ends_with('\n');
    let mut v: Vec<String> = text.split('\n').map(str::to_string).collect();
    if nl_end || text.is_empty() {
        v.pop();
    }
    let ended = &v[..v.len() - usize::from(!nl_end && !v.is_empty())];
    let cr = ended.iter().filter(|l| l.ends_with('\r')).count();
    let odd = !nl_end && v.last().is_some_and(|l| l.ends_with('\r'));
    let crlf = match cr {
        _ if odd || ended.is_empty() => None,
        0 => Some(false),
        n => (n == ended.len()).then_some(true),
    };
    (v, crlf, nl_end)
}

/// The bytes of the lines in the file's form; None = a character the encoding cannot hold.
fn encode(lines: &[String], s: &Side) -> Option<Vec<u8>> {
    // lines put into an empty file end like lines
    let nl_end = s.nl_end || s.raw.is_empty();
    let mut t = String::new();
    for (i, l) in lines.iter().enumerate() {
        let last = i + 1 == lines.len() && !nl_end;
        match s.crlf {
            None => t += l,
            Some(cr) => {
                t += l.strip_suffix('\r').unwrap_or(l);
                t += if cr && !last { "\r" } else { "" };
            }
        }
        t += if last { "" } else { "\n" };
    }
    let body = match s.enc {
        UTF8 => t.into_bytes(),
        U16BE => t.encode_utf16().flat_map(u16::to_be_bytes).collect(),
        U16LE => t.encode_utf16().flat_map(u16::to_le_bytes).collect(),
        _ if t.is_empty() => Vec::new(),
        // the system may put a similar character for one the set has not: only what reads the same again counts
        cp => {
            [sys::encode(cp, &t), tools::plain_enc(&t, dos(cp))].into_iter().flatten().find(|b| decode(cp, b) == t)?
        }
    };
    Some([s.bom.as_slice(), &body].concat())
}

fn dos(cp: u32) -> bool {
    matches!(cp, 1 | 437 | 850)
}

fn decode(enc: u32, b: &[u8]) -> String {
    let wide = |f: fn([u8; 2]) -> u16| {
        String::from_utf16_lossy(&b.as_chunks::<2>().0.iter().map(|&c| f(c)).collect::<Vec<_>>())
    };
    match enc {
        UTF8 => String::from_utf8_lossy(b).into_owned(),
        U16LE => wide(u16::from_le_bytes),
        U16BE => wide(u16::from_be_bytes),
        cp => sys::decode(cp, b).unwrap_or_else(|| tools::plain_dec(b, dos(cp))),
    }
}

/// The encoding of a file: its byte order mark wins over the chosen one, and the mark itself.
/// Without both the bytes tell: valid UTF-8, zeros in every other place, else the ANSI set.
fn sniff(raw: &[u8], chosen: u32) -> (u32, Vec<u8>) {
    let marks: [(&[u8], u32); 3] = [(&[0xEF, 0xBB, 0xBF], UTF8), (&[0xFF, 0xFE], U16LE), (&[0xFE, 0xFF], U16BE)];
    if let Some((m, enc)) = marks.into_iter().find(|(m, _)| raw.starts_with(m)) {
        return (enc, m.to_vec());
    }
    if chosen != AUTO {
        return (chosen, vec![]);
    }
    let head = &raw[..raw.len().min(4096)];
    let zeros = |odd: usize| head.iter().skip(odd).step_by(2).filter(|b| **b == 0).count() * 4 > head.len();
    let enc = match std::str::from_utf8(raw) {
        _ if zeros(1) && !zeros(0) => U16LE,
        _ if zeros(0) && !zeros(1) => U16BE,
        Ok(_) => UTF8,
        // the part that was read ends within a character
        Err(e) if e.error_len().is_none() => UTF8,
        Err(_) => 0,
    };
    (enc, vec![])
}

/// The beginning of a file as text, in whatever encoding its bytes tell; None = it is no text.
pub fn head_text(b: &[u8]) -> Option<String> {
    let (enc, bom) = sniff(b, AUTO);
    let text = decode(enc, &b[bom.len()..]);
    (!text.is_empty() && !text.contains('\0')).then_some(text)
}

/// Reads the first `CAP` bytes of a file.
fn read_side(path: &Path, enc: u32, stop: &tools::Stop) -> io::Result<Side> {
    let f = fs::File::open(path)?;
    let size = f.metadata()?.len();
    let mut raw = Vec::new();
    pack::Halt(f, stop).take(CAP).read_to_end(&mut raw)?;
    let (enc, bom) = sniff(&raw, enc);
    Ok(Side { raw: Arc::new(raw), size, enc, bom, ..Default::default() })
}

impl Side {
    /// The lines the text mode compares; says how they end and whether they can be edited.
    fn lines(&mut self) -> Vec<String> {
        let (lines, crlf, nl_end) = split(&decode(self.enc, &self.raw[self.bom.len()..]));
        (self.crlf, self.nl_end) = (crlf, nl_end);
        // a file is editable only when writing its lines back gives its bytes again
        self.editable = self.size <= CAP && encode(&lines, self).is_some_and(|b| b == *self.raw);
        lines
    }

    /// Whether the bytes are no text: a zero where none belongs.
    fn no_text(&self) -> bool {
        !matches!(self.enc, U16LE | U16BE) && self.raw[..self.raw.len().min(8192)].contains(&0)
    }
}

/// Writes through a file beside the target and renames it over, so a failure leaves the old file whole.
/// The new one keeps the rights of the old one; a link stays a link.
fn write_safe(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let path = fs::canonicalize(path)?;
    if fs::metadata(&path)?.permissions().readonly() {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, format!("{}: read-only", path.display())));
    }
    let dir = path.parent().unwrap_or(&path);
    let mut tmp = tempfile::Builder::new().prefix(".twin-").tempfile_in(dir)?;
    tmp.write_all(bytes)?;
    tmp.as_file().sync_all()?;
    let tmp = tmp.into_temp_path();
    sys::copy_acl(&path, &tmp)?;
    fsops::persist(tmp, &path)
}

/// Whether two rows differ under the options.
fn differs(r: &DiffRow, o: &CmpOpts) -> bool {
    match (&r.l, &r.r) {
        (Some(a), Some(b)) => a != b && tools::key(a, o) != tools::key(b, o),
        (None, None) => false,
        (Some(a), None) | (None, Some(a)) => !(o.ignore_blank && tools::blank(a)),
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

/// Part of what the panes show: the rows `s..e`, the first of them at the place `at`. Between two parts
/// one place shows the gap.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Part {
    at: usize,
    s: usize,
    e: usize,
}

/// The rows to show: all of them, or with "only differences" the differing blocks and `extra` rows around them.
fn view(n: usize, blocks: &[(usize, usize)], extra: Option<usize>) -> Vec<Part> {
    let Some(x) = extra else {
        return if n > 0 { vec![Part { at: 0, s: 0, e: n }] } else { vec![] };
    };
    let mut v: Vec<Part> = vec![];
    for &(s, e) in blocks {
        let (s, e) = (s.saturating_sub(x), (e + x).min(n));
        match v.last_mut() {
            Some(l) if l.e >= s => l.e = l.e.max(e),
            l => {
                let at = l.map_or(0, |l| l.at + l.e - l.s + 1);
                v.push(Part { at, s, e });
            }
        }
    }
    v
}

fn view_len(v: &[Part]) -> usize {
    v.last().map_or(0, |l| l.at + l.e - l.s)
}

/// The row at a place of the view; None = a gap.
fn view_row(v: &[Part], pos: usize) -> Option<usize> {
    let p = v[..v.partition_point(|p| p.at <= pos)].last()?;
    Some(p.s + pos - p.at).filter(|k| *k < p.e)
}

/// The place where the row `k` stands, or the next one shown.
fn view_pos(v: &[Part], k: usize) -> usize {
    v.iter().find(|p| k < p.e).map_or(view_len(v).saturating_sub(1), |p| p.at + k.saturating_sub(p.s))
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

/// Copies the rows `s..e` from side `from` to the other side, with the line ends of that file when it has
/// one kind (`crlf`); returns what was there before, for undo.
fn copy_block(
    rows: &mut [DiffRow],
    (s, e): (usize, usize),
    from: usize,
    crlf: Option<bool>,
) -> Vec<(usize, usize, Option<String>)> {
    let to = 1 - from;
    let mut old = vec![];
    for (k, r) in rows.iter_mut().enumerate().take(e).skip(s) {
        let v = cell(r, from).as_deref().map(|l| with_end(l, crlf));
        old.push((k, to, std::mem::replace(cell_mut(r, to), v)));
    }
    old
}

/// The line with the end its file wants; None = as it is.
fn with_end(l: &str, crlf: Option<bool>) -> String {
    match crlf {
        None => l.into(),
        Some(cr) => l.strip_suffix('\r').unwrap_or(l).to_string() + if cr { "\r" } else { "" },
    }
}

/// The next of `n` rows whose text (from `line`) holds `text`, from `from` and wrapping round.
fn find_row<'a>(n: usize, from: usize, text: &str, ic: bool, line: impl Fn(usize) -> Option<&'a str>) -> Option<usize> {
    let want = if ic { text.to_lowercase() } else { text.to_string() };
    let hit =
        |k: &usize| line(*k).is_some_and(|l| if ic { l.to_lowercase().contains(&want) } else { l.contains(&want) });
    (1..=n).map(|d| (from + d) % n).find(hit).filter(|_| !want.is_empty())
}

/// The next place of `want` in a file from the byte `from` on, then from its start; letters A-Z of both
/// cases are the same with `ic`.
fn find_bytes(path: &Path, from: u64, want: &[u8], ic: bool, stop: &tools::Stop) -> io::Result<Option<u64>> {
    let mut f = fs::File::open(path)?;
    let len = f.metadata()?.len();
    let want = if ic { want.to_ascii_lowercase() } else { want.to_vec() };
    // the second round goes on over the start, so a hit across it is found too
    for (start, end) in [(from.min(len), len), (0, len.min(from + want.len() as u64))] {
        f.seek(io::SeekFrom::Start(start))?;
        let mut r = pack::Halt(&mut f, stop).take(end - start);
        let (mut b, mut base) = (Vec::new(), start);
        loop {
            let kept = b.len();
            r.by_ref().take(1 << 20).read_to_end(&mut b)?;
            if b.len() == kept {
                break;
            }
            if ic {
                b[kept..].make_ascii_lowercase();
            }
            if let Some(i) = b.windows(want.len()).position(|w| w == want) {
                return Ok(Some(base + i as u64));
            }
            // the end stays: a hit can lie across two pieces
            let done = b.len() - (want.len() - 1).min(b.len());
            b.drain(..done);
            base += done as u64;
        }
    }
    Ok(None)
}

/// Fills `b` as far as the source goes.
fn fill(r: &mut impl Read, b: &mut Vec<u8>) -> io::Result<()> {
    b.clear();
    r.by_ref().take(1 << 20).read_to_end(b).map(|_| ())
}

/// The runs of 16-byte rows in which a byte differs or one side has no byte, as (first, end) pairs.
fn hex_runs(mut a: impl Read, mut b: impl Read) -> io::Result<Vec<(usize, usize)>> {
    let mut out: Vec<(usize, usize)> = vec![];
    let (mut x, mut y, mut row) = (vec![], vec![], 0);
    loop {
        fill(&mut a, &mut x)?;
        fill(&mut b, &mut y)?;
        let n = x.len().max(y.len()).div_ceil(HEX);
        if n == 0 {
            return Ok(out);
        }
        // equal pieces need no look at their rows
        for k in (0..n).filter(|_| x != y) {
            if x.chunks(HEX).nth(k) == y.chunks(HEX).nth(k) {
                continue;
            }
            let full = out.len() == RUNS;
            match out.last_mut() {
                Some(l) if l.1 == row + k || full => l.1 = row + k + 1,
                _ => out.push((row + k, row + k + 1)),
            }
        }
        row += n;
    }
}

type Span = std::ops::Range<usize>;

/// The characters at which two texts differ: the part between their common start and end.
fn diff_span(a: &str, b: &str) -> [Span; 2] {
    let pre = a.chars().zip(b.chars()).take_while(|(x, y)| x == y).count();
    let (n, m) = (a.chars().count(), b.chars().count());
    let most = n.min(m) - pre;
    let suf = a.chars().rev().zip(b.chars().rev()).take(most).take_while(|(x, y)| x == y).count();
    [pre..n - suf, pre..m - suf]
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
        diff: more::other(9).unwrap_or(ui.visuals().error_fg_color),
        // look: stands out from the lines that are equal
        diff_back: more::other(15).unwrap_or(if dark { Color32::from_gray(50) } else { Color32::from_gray(222) }),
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

/// A line of text from the character `left` on, with the characters `marks` drawn in the difference colours.
fn text_job(
    prefix: &str,
    (text, left): (&str, usize),
    marks: std::ops::Range<usize>,
    font: &FontId,
    p: Pal,
) -> LayoutJob {
    let mut j = LayoutJob::default();
    j.wrap.max_width = f32::INFINITY;
    push(&mut j, prefix, font, p.same, None);
    let text = text.strip_suffix('\r').unwrap_or(text);
    let chars: Vec<char> = text.chars().skip(left).take(SHOWN).collect();
    let place = |n: usize| n.saturating_sub(left).min(chars.len());
    let (a, b) = (place(marks.start), place(marks.end));
    let part = |c: &[char]| c.iter().collect::<String>().replace('\t', "    ");
    push(&mut j, &part(&chars[..a]), font, p.same, p.same_back);
    push(&mut j, &part(&chars[a..b]), font, p.diff, Some(p.diff_back));
    push(&mut j, &part(&chars[b..]), font, p.same, p.same_back);
    j
}

/// The row `k` of the binary view: offset, the bytes (differing ones marked), the characters. `raw` and
/// `other` hold the bytes of both files from the row `first` on.
fn hex_job([raw, other]: [&[u8]; 2], first: usize, k: usize, font: &FontId, p: Pal) -> LayoutJob {
    let mut j = LayoutJob::default();
    j.wrap.max_width = f32::INFINITY;
    let off = (k - first) * HEX;
    push(&mut j, &format!("{:08X}  ", k as u64 * HEX as u64), font, p.same, None);
    let look = |i: usize| if raw.get(i) != other.get(i) { (p.diff, Some(p.diff_back)) } else { (p.same, None) };
    for i in off..off + HEX {
        let (ink, back) = look(i);
        match raw.get(i) {
            Some(b) => push(&mut j, &format!("{b:02X} "), font, ink, back),
            None => push(&mut j, "   ", font, p.same, None),
        }
    }
    push(&mut j, " ", font, p.same, None);
    for i in off..off + HEX {
        let (ink, back) = look(i);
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
    /// the file on the disk is no longer the one that was read
    Overwrite,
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
            .map(|e| e.file_name().text())
            .collect();
        files.sort_by_key(|f| f.to_lowercase());
        Chooser { side, dir, files, sel: None }
    }
}

/// The input of a comparison thread: the files, or the lines and sides the window holds.
enum Src {
    /// the files, their encodings, and binary or text (None = what they look like)
    Disk([PathBuf; 2], [u32; 2], Option<bool>),
    Mem([Side; 2], Vec<DiffRow>),
}

/// What a comparison hands back.
struct Loaded {
    sides: [Side; 2],
    /// the lines, None when only the bytes were looked at
    rows: Option<Vec<DiffRow>>,
    /// where the bytes differ, None when that was not looked at
    runs: Option<Vec<(usize, usize)>>,
    binary: bool,
}

/// What the thread of the window hands back.
enum Got {
    Files(Box<Loaded>),
    /// the row a search in the bytes came to
    Found(usize, Option<u64>),
}

fn work(src: Src, o: CmpOpts, syncs: &[(usize, usize)], stop: &tools::Stop) -> io::Result<Loaded> {
    let (p, enc, bin) = match src {
        Src::Disk(p, enc, bin) => (p, enc, bin),
        Src::Mem(sides, rows) => {
            let lines = [0, 1].map(|s| rows.iter().filter_map(|r| cell(r, s).clone()).collect::<Vec<_>>());
            let rows = Some(tools::diff_lines(&lines[0], &lines[1], &o, syncs, stop)?);
            return Ok(Loaded { sides, rows, runs: None, binary: false });
        }
    };
    let mut sides = [read_side(&p[0], enc[0], stop)?, read_side(&p[1], enc[1], stop)?];
    let long = sides.iter().any(|s| s.size > CAP);
    let binary = bin.unwrap_or(long || sides.iter().any(Side::no_text));
    let runs = if !long {
        Some(hex_runs(&sides[0].raw[..], &sides[1].raw[..])?)
    } else if binary {
        let open = |i: usize| fs::File::open(&p[i]).map(|f| pack::Halt(f, stop));
        Some(hex_runs(open(0)?, open(1)?)?)
    } else {
        None
    };
    let rows = if binary {
        None
    } else {
        let lines = [sides[0].lines(), sides[1].lines()];
        Some(tools::diff_lines(&lines[0], &lines[1], &o, syncs, stop)?)
    };
    Ok(Loaded { sides, rows, runs, binary })
}

/// The files of a comparison that lie in an archive or on the server were copied here.
struct Copies {
    /// goes with the window
    _dir: crate::ftptemp::CopyDir,
    /// which of the two sides is a copy
    side: [bool; 2],
}

/// The window's state. The rows are the model: each holds the line of the left and of the right file, None where a side has no line.
pub struct Cmp {
    pub(crate) paths: [String; 2],
    /// the files the last comparison read; saving writes to these
    src: [PathBuf; 2],
    /// what the fields said then
    src_names: [String; 2],
    sides: [Side; 2],
    pub(crate) rows: Vec<DiffRow>,
    /// the comparison starts on the next frame
    begin: bool,
    copies: Option<Copies>,
    loaded: bool,
    /// the rows hold the text of the files as they are read now
    has_text: bool,
    /// the 16-byte rows in which the files differ, None when not known
    runs: Option<Vec<(usize, usize)>>,
    /// the next result starts at the first difference (set by a comparison of the files, not by an edit)
    fresh: bool,
    /// per row (per 16 bytes in binary mode): differs
    diff: Vec<bool>,
    blocks: Vec<(usize, usize)>,
    /// line number per side and row (0 = no line)
    nums: [Vec<usize>; 2],
    /// the rows shown
    view: Vec<Part>,
    dirty: [bool; 2],
    enc: [u32; 2],
    /// "Groß und klein unterscheiden", "Tell capitals from small letters", "Häufige Zeilen nicht zum Ausrichten nehmen"
    case: bool,
    spaces: bool,
    often: bool,
    /// no spaces at all, no blank lines, line ends count
    more: [bool; 3],
    only: bool,
    extra: usize,
    binary: bool,
    edit: bool,
    vertical: bool,
    /// font family (0 fixed ANSI, 1 fixed DOS, 2 variable) and size in points
    font: (usize, f32),
    font_ui: Option<(usize, f32)>,
    /// how high the lines are drawn, and all of the window that is not lines
    area_h: f32,
    rest: f32,
    syncs: Vec<(usize, usize)>,
    cur: usize,
    side: usize,
    /// the first place shown of the view, and what the wheel has turned below one row
    top: usize,
    wheel: f32,
    /// the first character shown of the lines, and the length of the longest
    left: usize,
    longest: usize,
    /// the characters in which the two lines of a row differ, kept for the row they were looked up for
    marks: Option<(usize, [Span; 2])>,
    /// places of the view that fit into a pane
    page: usize,
    /// per side: a piece of the file for the binary view, and where it starts
    pages: [(u64, Vec<u8>); 2],
    /// side and text of the search bar
    find: Option<(usize, String)>,
    undo: Vec<Vec<(usize, usize, Option<String>)>>,
    /// the cell a run of typing goes into (one undo step per run)
    typing: Option<(usize, usize)>,
    work: Option<(mpsc::Receiver<io::Result<Got>>, tools::Stop)>,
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
            src_names: Default::default(),
            sides: Default::default(),
            rows: vec![],
            begin: false,
            copies: None,
            loaded: false,
            has_text: false,
            runs: None,
            fresh: false,
            diff: vec![],
            blocks: vec![],
            nums: Default::default(),
            view: vec![],
            dirty: [false; 2],
            enc: [AUTO; 2],
            case: flag("cmp.case", false),
            spaces: flag("cmp.spaces", true),
            often: flag("cmp.often", true),
            more: MORE.map(|k| flag(k, false)),
            only: false,
            extra: s.free("cmp.extra").parse().ok().filter(|n| *n <= 20).unwrap_or(2),
            binary: false,
            edit: false,
            vertical: flag("cmp.layout", false),
            font,
            font_ui: None,
            area_h: 0.0,
            rest: 0.0,
            syncs: vec![],
            cur: 0,
            side: 0,
            top: 0,
            wheel: 0.0,
            left: 0,
            longest: 0,
            marks: None,
            page: 1,
            pages: Default::default(),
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
        CmpOpts {
            ignore_case: !self.case,
            ignore_spaces: self.spaces,
            ignore_often: self.often,
            no_spaces: self.more[0],
            ignore_blank: self.more[1],
            line_ends: self.more[2],
        }
    }

    /// The lines of one side (the rows that have a line there).
    fn lines(&self, s: usize) -> Vec<String> {
        self.rows.iter().filter_map(|r| cell(r, s).clone()).collect()
    }

    /// Whether what stands in the window is no longer what the file has.
    fn is_dirty(&self, s: usize) -> bool {
        let side = &self.sides[s];
        side.editable && encode(&self.lines(s), side).is_none_or(|b| b != *side.raw)
    }

    /// Number of rows the panes show: text rows, or 16-byte rows in binary mode.
    fn row_count(&self) -> usize {
        if self.binary {
            self.sides[0].size.max(self.sides[1].size).div_ceil(HEX as u64) as usize
        } else {
            self.rows.len()
        }
    }

    /// Recomputes what the panes show from the rows: differences, blocks, line numbers, the visible rows.
    fn rebuild(&mut self) {
        if !self.binary {
            let o = self.opts();
            self.diff = self.rows.iter().map(|r| differs(r, &o)).collect();
        }
        let long = |r: &DiffRow| [&r.l, &r.r].into_iter().flatten().map(|l| l.chars().count()).max();
        self.longest = if self.binary { 5 * HEX } else { self.rows.iter().filter_map(long).max().unwrap_or(0) };
        self.reframe();
    }

    /// The part of it that hangs on where rows differ, not on their texts.
    fn reframe(&mut self) {
        self.marks = None;
        let rows = &self.rows;
        self.nums = [0, 1].map(|s| {
            let mut c = 0;
            let count = |r: &DiffRow| {
                c += usize::from(cell(r, s).is_some());
                cell(r, s).as_ref().map_or(0, |_| c)
            };
            rows.iter().map(count).collect()
        });
        self.blocks = if self.binary { self.runs.clone().unwrap_or_default() } else { blocks(&self.diff) };
        let n = self.row_count();
        self.view = view(n, &self.blocks, self.only.then_some(self.extra));
        self.cur = self.cur.min(n.saturating_sub(1));
    }

    /// The cell `k` of side `s` has a new text.
    fn changed(&mut self, k: usize, s: usize) {
        self.diff[k] = differs(&self.rows[k], &self.opts());
        self.dirty[s] = true;
        self.longest = self.longest.max(cell(&self.rows[k], s).as_ref().map_or(0, |l| l.chars().count()));
    }

    fn count_text(&self, de: bool) -> String {
        if self.runs.as_ref().is_some_and(|r| r.is_empty()) {
            return tr(de, "Die beiden Dateien haben den gleichen Inhalt!", "The two files have the same content!")
                .into();
        }
        let mut t = format!("{} {}", self.blocks.len(), tr(de, "Abweichung(en)", "difference(s)"));
        if !self.binary && self.sides.iter().any(|s| s.size > CAP) {
            let (first, all) = (tr(de, "in den ersten", "in the first"), tr(de, "„Binär“", "\"Binary\""));
            let rest = tr(de, "vergleicht alles", "compares all");
            t += &format!(" {first} {} MB, {all} {rest}", CAP >> 20);
        } else if self.blocks.is_empty() {
            t += tr(
                de,
                " im Text; Codierung, Zeilenenden oder Übergangenes sind verschieden",
                " in the text; the encoding, line ends or what is passed over differ",
            );
        }
        t
    }

    /// Runs `f` in a thread; the window polls for the result. A running one is stopped first.
    fn behind(&mut self, f: impl FnOnce(&tools::Stop) -> io::Result<Got> + Send + 'static) {
        if let Some((_, stop)) = &self.work {
            stop.store(true, Ordering::Relaxed);
        }
        let (tx, rx) = mpsc::channel();
        let stop = tools::Stop::default();
        let s2 = stop.clone();
        std::thread::spawn(move || {
            let _ = tx.send(f(&s2));
        });
        self.work = Some((rx, stop));
    }

    fn spawn(&mut self, src: Src) {
        let (o, syncs) = (self.opts(), self.syncs.clone());
        self.behind(move |stop| work(src, o, &syncs, stop).map(|l| Got::Files(Box::new(l))));
    }

    fn poll(&mut self, de: bool) {
        let Some((rx, stop)) = &self.work else { return };
        let got = match rx.try_recv() {
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => None,
            Ok(got) => Some(got),
        };
        let stopped = stop.load(Ordering::Relaxed);
        self.work = None;
        match got {
            None => {}
            Some(Ok(Got::Files(l))) => self.take(*l, de),
            Some(Ok(Got::Found(s, at))) => self.found(de, s, at.map(|b| (b / HEX as u64) as usize)),
            Some(Err(_)) if stopped => self.status = tr(de, "Abgebrochen", "Cancelled").into(),
            Some(Err(e)) => self.status = e.to_string(),
        }
    }

    /// Takes in the result of a comparison.
    fn take(&mut self, l: Loaded, de: bool) {
        self.sides = l.sides;
        for (side, copy) in self.sides.iter_mut().zip(self.copies.as_ref().map_or([false; 2], |c| c.side)) {
            side.editable &= !copy;
        }
        self.has_text = l.rows.is_some();
        self.rows = l.rows.unwrap_or_default();
        // a comparison of the lines alone leaves the bytes of the files as they were
        self.runs = l.runs.or(self.runs.take().filter(|_| !self.fresh));
        self.binary = l.binary;
        self.edit &= !l.binary;
        self.pages = Default::default();
        self.loaded = true;
        self.undo.clear();
        self.typing = None;
        self.rebuild();
        self.dirty = [0, 1].map(|s| self.has_text && !self.fresh && self.is_dirty(s));
        if std::mem::take(&mut self.fresh) {
            self.cur = self.blocks.first().map_or(0, |b| b.0);
            self.reveal(self.cur);
        }
        self.status = self.count_text(de);
    }

    /// Compares the two files named in the fields, read from disk. Unsaved edits are the caller's question.
    fn compare(&mut self, app: &mut App) {
        let de = app.de;
        let paths: [String; 2] = [self.paths[0].trim().to_string(), self.paths[1].trim().to_string()];
        if paths.iter().any(|p| p.is_empty()) {
            self.status = tr(de, "Bitte zwei Dateien angeben.", "Please give two files.").into();
            return;
        }
        let places = match [locate(app, &paths[0]), locate(app, &paths[1])] {
            [Some(l), Some(r)] => [l, r],
            [l, _] => {
                let p = &paths[usize::from(l.is_some())];
                self.status = format!("{} {p}", tr(de, "Keine Datei:", "No file:"));
                return;
            }
        };
        for (s, p) in paths.iter().enumerate() {
            form::remember(&mut app.set, HIST[s], p);
        }
        app.save_conf();
        // other files: text or bytes, as they look
        let bin = (self.loaded && self.src_names == paths).then_some(self.binary);
        self.src_names = paths.clone();
        self.paths = paths;
        if places.iter().all(|p| p.0.is_dir()) {
            self.copies = None;
            self.src = self.paths.clone().map(PathBuf::from);
            return self.load(bin, de);
        }
        self.fetch(app, places, bin);
    }

    /// Reads the files, which lie on this computer by now.
    fn load(&mut self, bin: Option<bool>, de: bool) {
        self.syncs.clear();
        self.undo.clear();
        self.typing = None;
        self.fresh = true;
        self.dirty = [false; 2];
        self.status = tr(de, "Vergleiche ...", "Comparing ...").into();
        self.spawn(Src::Disk(self.src.clone(), self.enc, bin));
    }

    /// Copies the files that lie in an archive or on the server to a folder of their own, then reads them.
    fn fetch(&mut self, app: &mut App, places: [(Place, String); 2], bin: Option<bool>) {
        let title = tr(app.de, "Datei lesen", "Reading the file");
        self.status.clear();
        app.with_places(&places.clone().map(|p| p.0), move |app: &mut App| {
            let side = [0, 1].map(|i| !places[i].0.is_dir());
            let get = move |desk: &mut crate::place::Desk| {
                let dir = crate::ftptemp::CopyDir::new(None)?;
                let mut src: [PathBuf; 2] = Default::default();
                for (i, (p, rel)) in places.iter().enumerate() {
                    src[i] = match p {
                        Place::Dir(_) => rel.into(),
                        _ => at(&p.local(&[rel], &dir.path().join(["l", "r"][i]), desk)?, rel),
                    };
                }
                Ok((dir, src))
            };
            app.at_desk(title, get, move |app, res: io::Result<_>| {
                let de = app.de;
                let Some(w) = app.window::<Cmp>() else { return };
                match res {
                    Ok((dir, src)) => {
                        w.copies = Some(Copies { _dir: dir, side });
                        w.src = src;
                        w.load(bin, de);
                    }
                    Err(e) => w.status = e.to_string(),
                }
            });
        });
    }

    /// One of the boxes changed: it is kept, and the rows are compared again.
    fn options_changed(&mut self, app: &mut App) {
        let boxes = [("cmp.case", self.case), ("cmp.spaces", self.spaces), ("cmp.often", self.often)];
        for (k, on) in boxes.into_iter().chain(MORE.into_iter().zip(self.more)) {
            app.set.set_free(k, if on { "1" } else { "0" });
        }
        app.save_conf();
        if self.has_text && self.work.is_none() {
            self.spawn(Src::Mem(self.sides.clone(), self.rows.clone()));
        }
    }

    /// Shows the bytes or the text; what was not read yet is read now.
    fn set_binary(&mut self, app: &mut App, on: bool) {
        if if on { self.runs.is_some() } else { self.has_text } {
            self.binary = on;
            self.edit &= !on;
            self.rebuild();
            self.reveal(self.cur);
            self.status = self.count_text(app.de);
        } else if self.dirty.contains(&true) {
            self.status = tr(app.de, "Bitte zuerst speichern.", "Please save first.").into();
        } else {
            self.binary = on;
            self.compare(app);
            // until the result is there the window shows what it has
            self.binary = !on;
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

    /// Writes every changed side. False = something failed (the error is shown), or a question came up:
    /// `anyway` = also over a file that another program has changed since.
    fn save(&mut self, app: &mut App, anyway: bool) -> bool {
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
            if !anyway && !fs::read(&self.src[s]).is_ok_and(|b| b == *self.sides[s].raw) {
                self.ask = Some(Pending::Overwrite);
                return false;
            }
            if let Err(e) = write_safe(&self.src[s], &bytes) {
                app.error(e);
                return false;
            }
            self.sides[s].size = bytes.len() as u64;
            self.sides[s].raw = Arc::new(bytes);
            self.dirty[s] = false;
        }
        self.typing = None;
        // only files that were read whole can be changed: comparing their bytes again takes no time
        self.runs = hex_runs(&self.sides[0].raw[..], &self.sides[1].raw[..])
            .ok()
            .filter(|_| self.sides.iter().all(|s| s.size <= CAP));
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
            self.changed(k, s);
        }
        self.typing = None;
        self.dirty = [0, 1].map(|s| self.is_dirty(s));
        self.reframe();
    }

    /// Moves the cursor to the next or previous difference.
    fn jump(&mut self, de: bool, forward: bool) {
        match next_block(&self.blocks, self.cur, forward) {
            Some(k) => self.reveal(k),
            None => self.status = tr(de, "Kein weiterer Unterschied.", "No further difference.").into(),
        }
    }

    /// Puts the cursor on the row `k` and brings it into view, with the place where a long line differs.
    fn reveal(&mut self, k: usize) {
        self.cur = k;
        let pos = view_pos(&self.view, k);
        if pos < self.top || pos >= self.top + self.page {
            self.top = pos.saturating_sub(self.page / 3);
        }
        let at = if self.binary || self.rows.is_empty() { 0 } else { self.span(k)[0].start };
        // ponytail: 40 characters are taken for the least a pane shows
        self.left = if at < 40 { 0 } else { at - 20 };
    }

    /// What differs in the lines of the row `k`.
    fn span(&mut self, k: usize) -> [Span; 2] {
        if let Some((_, m)) = self.marks.as_ref().filter(|m| m.0 == k) {
            return m.clone();
        }
        let marks = match self.rows.get(k).filter(|_| self.diff[k]) {
            Some(DiffRow { l: Some(l), r: Some(r) }) => diff_span(l, r),
            // the whole line
            Some(_) => [0..usize::MAX, 0..usize::MAX],
            None => [0..0, 0..0],
        };
        self.marks = Some((k, marks.clone()));
        marks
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

    fn set_enc(&mut self, app: &mut App, s: usize, e: u32) {
        if self.enc[s] == e {
            return;
        }
        self.enc[s] = e;
        if self.loaded && self.guard(Pending::Reload) {
            self.compare(app);
        }
    }

    /// Goes to the next row that holds `text` on `side`, from the cursor on. In the binary view the text can
    /// also be bytes in hex ("4D 5A").
    fn search(&mut self, de: bool, side: usize, text: &str) {
        if !self.binary {
            let hit = find_row(self.rows.len(), self.cur, text, !self.case, |k| cell(&self.rows[k], side).as_deref());
            return self.found(de, side, hit);
        }
        let hex = Some(text).filter(|t| t.contains(' ')).and_then(find::parse_hex);
        let plain = |s: &Self| encode(&[text.into()], &Side { nl_end: false, bom: vec![], ..s.sides[side].clone() });
        let ic = hex.is_none() && !self.case;
        let Some(want) = hex.or_else(|| plain(self)).filter(|w| !w.is_empty()) else {
            return self.found(de, side, None);
        };
        let (path, from) = (self.src[side].clone(), (self.cur as u64 + 1) * HEX as u64);
        self.behind(move |stop| Ok(Got::Found(side, find_bytes(&path, from, &want, ic, stop)?)));
    }

    fn found(&mut self, de: bool, side: usize, hit: Option<usize>) {
        match hit {
            Some(k) => {
                self.side = side;
                self.reveal(k);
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
        let typed = &raw::path(self.paths[s].trim());
        let dir = if typed.is_file() {
            typed.parent().map(Path::to_path_buf).unwrap_or_default()
        } else if typed.is_dir() {
            typed.to_path_buf()
        } else {
            app.panels[app.active].dir.clone()
        };
        self.chooser = Some(Chooser::open(s, dir));
    }

    /// The bytes of the binary rows `first..first + n` of side `s`; none where the file ends or cannot be read.
    fn bytes(&mut self, s: usize, first: usize, n: usize) -> &[u8] {
        let side = &self.sides[s];
        let off = (first as u64 * HEX as u64).min(side.size);
        let end = (off + (n * HEX) as u64).min(side.size);
        if side.raw.len() as u64 == side.size {
            return &side.raw[off as usize..end as usize];
        }
        let (at, page) = &self.pages[s];
        if off < *at || end > at + page.len() as u64 {
            let at = off.saturating_sub(PAGE / 2);
            let mut b = Vec::new();
            let read = fs::File::open(&self.src[s]).and_then(|mut f| {
                f.seek(io::SeekFrom::Start(at))?;
                f.take(PAGE).read_to_end(&mut b)
            });
            if let Err(e) = read {
                self.status = e.to_string();
            }
            // the file can have become shorter: what is missing is not asked for again and again
            b.resize(PAGE.min(side.size - at) as usize, 0);
            self.pages[s] = (at, b);
        }
        let (at, page) = &self.pages[s];
        &page[(off - at) as usize..(end - at) as usize]
    }
}

#[cfg(test)]
impl Cmp {
    /// The row the cursor is on.
    pub fn place(&self) -> usize {
        self.cur
    }
}

/// The place and the file a path names; None = there is no such file.
fn locate(app: &App, text: &str) -> Option<(Place, String)> {
    if Path::new(text).is_file() {
        return Some((Place::Dir(PathBuf::new()), text.into()));
    }
    let i = text.rfind(std::path::is_separator)?;
    // the root of a server keeps its slash
    let up = Place::parse(app, &text[..i + 1])?;
    (!up.is_dir()).then(|| (up, text[i + 1..].to_string())).filter(|x| !x.1.is_empty())
}

/// Opens the window from the panels (the command "Vergleichen nach Inhalt").
pub fn start(app: &mut App) {
    let mut w = Cmp::new(app);
    if let Some(pair) = pick_pair(app, app.active) {
        w.paths = pair;
        w.begin = true;
    }
    app.tool(w);
}

/// Opens the window with these two files.
pub fn start_with(app: &mut App, l: PathBuf, r: PathBuf) {
    let mut w = Cmp::new(app);
    w.paths = [l.text(), r.text()];
    w.begin = true;
    app.tool(w);
}

/// Opens the comparison of two files that another window chose; that one waits behind it.
pub fn open_places(app: &mut App, l: (Place, String), r: (Place, String)) {
    let mut w = Cmp::new(app);
    w.paths = [l.0.text(&l.1), r.0.text(&r.1)];
    w.begin = true;
    app.over_tool(Dlg::Tool(Box::new(w)));
}

/// The two files a comparison from the panels starts with: two marked files, else the cursor file and the
/// file of the same name (or the cursor file) in the other panel. A panel can show an archive or a server.
fn pick_pair(app: &App, a: usize) -> Option<[String; 2]> {
    let (p, q) = (&app.panels[a], &app.panels[1 - a]);
    let here = |n: &str| Place::of(app, a).text(n);
    let marked: Vec<&str> = p.entries.iter().filter(|e| e.selected && !e.is_dir).map(|e| e.name.as_str()).collect();
    if let [l, r] = marked.as_slice() {
        return Some([here(l), here(r)]);
    }
    let file = p.cur().filter(|e| !e.is_dir)?;
    let there = |n: &str| Place::of(app, 1 - a).text(n);
    let twin = q.entries.iter().find(|e| !e.is_dir && e.name == file.name).map(|e| there(&e.name));
    let twin = twin.filter(|t| *t != here(&file.name));
    let other = twin.or_else(|| q.cur().filter(|e| !e.is_dir).map(|e| there(&e.name)))?;
    Some([here(&file.name), other])
}

/// The files of the folder: a click picks one, a double click takes it.
fn chooser_list(ui: &mut egui::Ui, c: &mut Chooser, done: &mut Option<PathBuf>) {
    more::sheet(ui, |ui| {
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
        })
    });
}

/// Take the picked file, or cancel the chooser.
fn chooser_buttons(ui: &mut egui::Ui, de: bool, c: &mut Chooser, done: &mut Option<PathBuf>, close: &mut bool) {
    more::buttons(ui, |ui| {
        if more::push_if(ui, c.sel.is_some(), tr(de, "Übernehmen", "Take")) {
            *done = c.sel.map(|i| c.dir.join(&c.files[i]));
        }
        if more::push(ui, tr(de, "Abbrechen", "Cancel")) {
            *close = true;
        }
    });
}

/// What `Cmp::area` draws in: the pane's place and size, the side and the file's own colours.
struct AreaSpec<'a> {
    id: &'static str,
    both: bool,
    side: usize,
    h: f32,
    font: &'a FontId,
    rh: f32,
    p: Pal,
}

/// The rows as the panes show them, borrowed from the comparison.
struct Grid<'a> {
    nums: &'a [Vec<usize>; 2],
    diff: &'a [bool],
    rows: &'a [DiffRow],
    editing: [bool; 2],
    /// in the binary view: the first row read, and the bytes of both files from there on
    hex: Option<(usize, [&'a [u8]; 2])>,
    left: usize,
    cur: usize,
    cur_side: usize,
    font: &'a FontId,
    /// the width of a character, for the field a line is edited in
    cw: f32,
    p: Pal,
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
    let end = if before.as_ref().is_some_and(|l| l.ends_with('\r')) { "\r" } else { "" };
    let mut tmp = before.as_ref().map_or("", |l| l.strip_suffix('\r').unwrap_or(l)).to_string();
    // the field begins left of the pane by what is scrolled away
    let shift = g.left as f32 * g.cw;
    let wide = egui::Rect::from_min_max(rect.min - egui::vec2(shift, 0.0), rect.max);
    let te = egui::TextEdit::singleline(&mut tmp)
        .font(g.font.clone())
        .text_color(ink)
        .frame(egui::Frame::NONE)
        .desired_width(wide.width())
        .id_salt((k, s));
    let r = ui
        .scope(|ui| {
            ui.set_clip_rect(rect.intersect(ui.clip_rect()));
            ui.put(wide, te)
        })
        .inner;
    if r.gained_focus() {
        picked.0 = Some((k, s));
    }
    if r.changed() {
        picked.1 = Some((k, s, before, tmp + end));
    }
}

/// One cell of a pane: the hex or text it shows, the field to type in when editing, and the cursor's frame.
/// `picked` gets the cell clicked or focused, and the edit made.
fn draw_cell(ui: &mut egui::Ui, g: &Grid, (k, s): (usize, usize), rect: egui::Rect, picked: &mut AreaOut) {
    let p = g.p;
    if ui.interact(rect, ui.scope_id().with(("cmp-cell", k, s)), Sense::click()).clicked() {
        picked.0 = Some((k, s));
    }
    let paint = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    if let Some((first, hex)) = g.hex {
        let job = hex_job([hex[s], hex[1 - s]], first, k, g.font, p);
        let galley = ui.fonts_mut(|f| f.layout_job(job));
        let shift = egui::vec2(g.left as f32 * g.cw, 0.0);
        paint.galley(rect.min - shift, galley, p.same);
    } else {
        let (ink, back) = if g.diff[k] { (p.diff, Some(p.diff_back)) } else { (p.same, p.same_back) };
        if let Some(b) = back {
            paint.rect_filled(rect, 0.0, b);
        }
        if g.editing[s] {
            edit_cell(ui, g, (k, s), ink, rect, picked);
        } else {
            let text = cell(&g.rows[k], s).as_deref().unwrap_or("");
            let pal = Pal { same: ink, same_back: None, ..p };
            let job = text_job(&num(g.nums[s][k]), (text, g.left), 0..0, g.font, pal);
            let galley = ui.fonts_mut(|f| f.layout_job(job));
            paint.galley(rect.min, galley, ink);
        }
    }
    if k == g.cur && s == g.cur_side {
        paint.rect_stroke(rect.shrink(0.5), 0.0, Stroke::new(1.0, p.same), StrokeKind::Inside);
    }
}

/// Width of a scroll bar.
const BAR: f32 = 12.0;

/// A scroll bar in `r` over `total` places of which `page` are in view; a drag or a click on it moves `pos`.
/// The bar of a file with millions of rows needs whole numbers, which the scroll area of the toolkit lacks.
fn bar(ui: &mut egui::Ui, id: &str, r: egui::Rect, pos: &mut usize, (total, page): (usize, usize)) {
    let max = total.saturating_sub(page);
    *pos = (*pos).min(max);
    if max == 0 {
        return;
    }
    let along = r.height() > r.width();
    let (start, len) = if along { (r.top(), r.height()) } else { (r.left(), r.width()) };
    let thumb = (len * (page as f64 / total as f64) as f32).clamp(24.0_f32.min(len), len);
    let resp = ui.interact(r, ui.scope_id().with(id), Sense::click_and_drag());
    if let Some(p) = resp.interact_pointer_pos().filter(|_| resp.dragged() || resp.clicked()) {
        let p = if along { p.y } else { p.x };
        let part = ((p - start - thumb / 2.0) / (len - thumb).max(1.0)).clamp(0.0, 1.0);
        *pos = (part as f64 * max as f64).round() as usize;
    }
    let at = start + (len - thumb) * (*pos as f64 / max as f64) as f32;
    let knob = if along {
        egui::Rect::from_min_size(egui::pos2(r.left() + 2.0, at), egui::vec2(r.width() - 4.0, thumb))
    } else {
        egui::Rect::from_min_size(egui::pos2(at, r.top() + 2.0), egui::vec2(thumb, r.height() - 4.0))
    };
    ui.painter().rect_filled(knob, 3.0, ui.style().interact(&resp).fg_stroke.color.gamma_multiply(0.5));
}

/// The cell clicked and the edit made, see `Cmp::area`.
type AreaOut = (Option<(usize, usize)>, Option<(usize, usize, Option<String>, String)>);

impl Cmp {
    /// The rows of the pane(s): side by side (`both`), or the one pane `side`. Returns the cell clicked and the edit made.
    fn area(&mut self, ui: &mut egui::Ui, spec: AreaSpec) -> AreaOut {
        let AreaSpec { id, both, side, h, font, rh, p } = spec;
        let (all, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), h), Sense::hover());
        let rect = egui::Rect::from_min_max(all.min, all.max - egui::vec2(BAR, BAR));
        ui.painter().rect_filled(rect, 0.0, more::pal().paper);
        let cw = ui.fonts_mut(|f| f.glyph_width(font, '0')).max(1.0);
        let total = view_len(&self.view);
        let sides: &[usize] = if both { &[0, 1] } else { &[side] };
        let w = if both { (rect.width() - 6.0) / 2.0 } else { rect.width() };
        self.page = ((rect.height() / rh) as usize).max(1);
        if ui.rect_contains_pointer(rect) {
            self.turn(ui, rh);
        }
        let down = egui::Rect::from_min_max(rect.right_top(), all.max - egui::vec2(0.0, BAR));
        bar(ui, &format!("{id}-v"), down, &mut self.top, (total, self.page));
        let across = egui::Rect::from_min_max(rect.left_bottom(), all.max - egui::vec2(BAR, 0.0));
        // a few places more: the number in front of a line takes some
        bar(ui, &format!("{id}-h"), across, &mut self.left, (self.longest + 8, (w / cw) as usize));
        // the last row can stand there in part
        let shown: Vec<Option<usize>> =
            (self.top..total.min(self.top + self.page + 1)).map(|v| view_row(&self.view, v)).collect();
        let hex = self.binary.then(|| {
            let mut ks = shown.iter().flatten().copied();
            let first = ks.next().unwrap_or(0);
            // with gaps the rows lie apart: each is read on its own then
            (first, ks.last().unwrap_or(first) + 1 - first)
        });
        let on = self.edit && !self.binary && self.work.is_none();
        let mut picked: AreaOut = (None, None);
        for (i, k) in shown.into_iter().enumerate() {
            let line =
                egui::Rect::from_min_size(rect.min + egui::vec2(0.0, i as f32 * rh), egui::vec2(rect.width(), rh));
            let line = line.intersect(rect);
            let Some(k) = k else {
                ui.painter().hline(line.x_range(), line.center().y, Stroke::new(1.0, p.diff_back));
                continue;
            };
            let (first, n) = hex.filter(|h| h.1 <= 2 * self.page).unwrap_or((k, 1));
            let raw = self.binary.then(|| [0, 1].map(|s| self.bytes(s, first, n).to_vec()));
            let g = Grid {
                nums: &self.nums,
                diff: &self.diff,
                rows: &self.rows,
                editing: [on && self.sides[0].editable, on && self.sides[1].editable],
                hex: raw.as_ref().map(|r| (first, [&r[0][..], &r[1][..]])),
                left: self.left,
                cur: self.cur,
                cur_side: self.side,
                font,
                cw,
                p,
            };
            for (n, &s) in sides.iter().enumerate() {
                let x = line.left() + n as f32 * (w + 6.0);
                let r = egui::Rect::from_min_max(egui::pos2(x, line.top()), egui::pos2(x + w, line.bottom()));
                draw_cell(ui, &g, (k, s), r, &mut picked);
            }
        }
        let line = ui.visuals().widgets.noninteractive.bg_stroke;
        ui.painter().rect_stroke(all, 0.0, line, StrokeKind::Outside);
        if both {
            ui.painter().vline(rect.center().x, rect.y_range(), line);
        }
        picked
    }

    /// The wheel over the panes: down and up by rows, sideways (or with Shift) by characters.
    fn turn(&mut self, ui: &egui::Ui, rh: f32) {
        let d = ui.input_mut(|i| std::mem::take(&mut i.smooth_scroll_delta));
        self.wheel -= d.y;
        let rows = (self.wheel / rh).trunc();
        self.wheel -= rows * rh;
        self.top = self.top.saturating_add_signed(rows as isize);
        self.left = self.left.saturating_add_signed((-d.x / 4.0).round() as isize);
    }

    /// Moves the current row `by` rows of the view, at most to `last`; the columns stay where they are.
    fn step_row(&mut self, by: isize, last: usize) {
        let to = view_pos(&self.view, self.cur).saturating_add_signed(by).min(last);
        // a gap is stepped over
        let next = if by > 0 { to + 1 } else { to.saturating_sub(1) };
        if let Some(k) = view_row(&self.view, to).or_else(|| view_row(&self.view, next)) {
            let left = self.left;
            self.reveal(k);
            self.left = left;
        }
    }

    /// The keys of the panes while no field is typed in.
    fn keys(&mut self, ctx: &egui::Context, de: bool) {
        use egui::Key;
        if ctx.memory(|m| m.focused().is_some()) || self.view.is_empty() {
            return;
        }
        let hit = |k: Key| ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, k));
        let (page, last) = (self.page as isize, view_len(&self.view) - 1);
        let steps = [
            (Key::ArrowDown, 1),
            (Key::ArrowUp, -1),
            (Key::PageDown, page),
            (Key::PageUp, -page),
            (Key::End, isize::MAX),
            (Key::Home, isize::MIN),
        ];
        for (key, by) in steps {
            if hit(key) {
                self.step_row(by, last);
            }
        }
        let side = i32::from(hit(Key::ArrowRight)) - i32::from(hit(Key::ArrowLeft));
        self.left = self.left.saturating_add_signed(side as isize * 8);
        if hit(Key::F3) {
            if let Some((s, text)) = self.find.clone().filter(|f| !f.1.is_empty() && self.work.is_none()) {
                self.search(de, s, &text);
            }
        }
    }

    /// The two lines under the cursor, one above the other, with the differing characters marked.
    fn strip(&mut self, ui: &mut egui::Ui, font: &FontId, rh: f32, p: Pal) {
        let w = ui.available_width();
        let k = self.cur;
        let raw = self.binary.then(|| [0, 1].map(|s| self.bytes(s, k, 1).to_vec()));
        let marks = if self.binary || self.rows.is_empty() { [0..0, 0..0] } else { self.span(k) };
        for (s, marks) in marks.into_iter().enumerate() {
            let (rect, _) = ui.allocate_exact_size(egui::vec2(w, rh), Sense::hover());
            let job = match (&raw, self.rows.get(k)) {
                (Some(r), _) => hex_job([&r[s], &r[1 - s]], k, k, font, p),
                (None, None) => continue,
                (None, Some(r)) => {
                    let text = cell(r, s).as_deref().unwrap_or("");
                    text_job(&num(self.nums[s][k]), (text, self.left), marks, font, p)
                }
            };
            let g = ui.fonts_mut(|f| f.layout_job(job));
            ui.painter().with_clip_rect(rect).galley(rect.min, g, p.same);
        }
    }
}

impl Cmp {
    /// The folder tree: what is chosen there is where the file chooser goes.
    fn pick_folder(&mut self, app: &mut App, ctx: &egui::Context, enter: bool) {
        if !self.pick.is_open() {
            return;
        }
        let Some(dir) = self.pick.show(app, ctx, enter) else {
            return;
        };
        if let Some(c) = self.chooser.as_mut() {
            *c = Chooser::open(c.side, dir);
        }
    }
}

impl form::Tool for Cmp {
    fn show(&mut self, app: &mut App, ctx: &egui::Context, enter: bool) -> bool {
        let de = app.de;
        if std::mem::take(&mut self.begin) {
            self.compare(app);
        }
        self.poll(de);
        if self.work.is_some() {
            ctx.request_repaint_after(Duration::from_millis(50));
        }
        self.pick_folder(app, ctx, enter);
        let sub = self.chooser.is_some() || self.pick.is_open() || self.ask.is_some() || self.font_ui.is_some();
        let enter = enter && !sub;
        if !sub {
            self.keys(ctx, de);
        }
        let width = ctx.content_rect().width().clamp(944.0, 984.0 * app.opts.m.scale.max(1.0)) - 44.0;
        let esc = form::window(ctx, "cmp", tr(de, "Inhalte vergleichen", "Compare contents"), width, |ui| {
            self.body(ui, app, enter)
        });
        // known from the first frame on; the lines then get what the rest leaves of the program's window
        self.rest = ctx.memory(|m| m.area_rect(egui::Id::unique("cmp"))).map_or(0.0, |r| r.height()) - self.area_h;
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
        if p == Pending::Overwrite {
            self.overwrite_ui(app, ctx);
            return true;
        }
        let esc = form::window(ctx, "cmp-ask", tr(de, "Änderungen", "Changes"), 420.0, |ui| {
            ui.label(tr(de, "Es gibt ungespeicherte Änderungen. Speichern?", "There are unsaved changes. Save them?"));
            ui.horizontal(|ui| {
                if more::push(ui, tr(de, "Speichern", "Save")) {
                    choice = Some(0);
                }
                if ui.button(tr(de, "Verwerfen", "Discard")).clicked() {
                    choice = Some(1);
                }
                if more::push(ui, tr(de, "Abbrechen", "Cancel")) {
                    choice = Some(2);
                }
            });
        });
        let Some(c) = choice.or(esc.then_some(2)) else {
            return true;
        };
        self.ask = None;
        match c {
            0 if !self.save(app, false) => true,
            0 | 1 => match p {
                Pending::Close => false,
                _ => {
                    self.compare(app);
                    true
                }
            },
            _ => true,
        }
    }

    /// The question before a file is replaced that another program has changed since it was read.
    fn overwrite_ui(&mut self, app: &mut App, ctx: &egui::Context) {
        let de = app.de;
        let (mut yes, mut no) = (false, false);
        let esc = form::window(ctx, "cmp-over", tr(de, "Änderungen", "Changes"), 420.0, |ui| {
            ui.label(tr(
                de,
                "Die Datei auf dem Datenträger ist nicht mehr die, die hier gelesen wurde. Trotzdem ersetzen?",
                "The file on the disk is no longer the one that was read here. Replace it anyway?",
            ));
            more::buttons(ui, |ui| {
                yes = more::push(ui, tr(de, "Ersetzen", "Replace"));
                no = more::push(ui, tr(de, "Abbrechen", "Cancel"));
            });
        });
        if yes || no || esc {
            self.ask = None;
        }
        if yes {
            self.save(app, true);
        }
    }

    /// The file list behind ">>"; a chosen file goes into its field.
    fn chooser_ui(&mut self, app: &mut App, ctx: &egui::Context) {
        let de = app.de;
        let Some(mut c) = self.chooser.take() else { return };
        let (mut done, mut close, mut to_pick) = (None, false, false);
        let esc = form::window(ctx, "cmp-file", tr(de, "Datei wählen", "Choose a file"), 520.0, |ui| {
            ui.horizontal(|ui| {
                ui.label(c.dir.text());
                if ui.button(tr(de, "Ordner...", "Folder...")).clicked() {
                    to_pick = true;
                }
            });
            chooser_list(ui, &mut c, &mut done);
            chooser_buttons(ui, de, &mut c, &mut done, &mut close);
        });
        if let Some(p) = done {
            self.paths[c.side] = p.text();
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
            more::buttons(ui, |ui| {
                if more::push(ui, "OK") {
                    out = Some(Some((fam, pt)));
                }
                if ui.button(tr(de, "Standard", "Default")).clicked() {
                    out = Some(Some((0, 9.0)));
                }
                if more::push(ui, tr(de, "Abbrechen", "Cancel")) {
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
        ui.spacing_mut().item_spacing = egui::Vec2::splat(rust_bausteine::look::step::XS);
        let scale = app.opts.m.scale.max(1.0);
        let font = egui::TextStyle::Button.resolve(ui.style());
        // how wide a button with this text is
        let button = |t: &str| {
            let text = ui.painter().layout_no_wrap(t.into(), font.clone(), Color32::PLACEHOLDER);
            text.size().x + 2.0 * (ui.spacing().button_padding.x + 1.0) // look: with its border
        };
        // look: the two choosers and their distances; with a big font they and the arrows of the fields need more
        let beside = if scale > 1.0 { 2.0 * (button(">>") + button("▼") - 20.0) + 12.0 } else { 62.0 };
        let fw = (ui.available_width() - beside) / 2.0;
        self.path_row(ui, app, fw);
        let idle = self.work.is_none();
        let shown = self.loaded && !self.blocks.is_empty();
        if enter && self.paths.iter().all(|p| !p.trim().is_empty()) && self.guard(Pending::Reload) {
            self.compare(app);
        }
        // look: the rules stand beside the buttons as long as the window is wide enough for the font
        if ui.available_width() >= 900.0 * scale {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    self.action_row(ui, app, shown);
                    self.option_row(ui, app, idle);
                });
                ui.vertical(|ui| self.rules(ui, app));
            });
        } else {
            self.action_row(ui, app, shown);
            self.option_row(ui, app, idle);
            ui.horizontal_wrapped(|ui| self.rules(ui, app));
        }
        self.panes(ui);
        self.find_bar(ui, app);
        self.status_row(ui, app);
    }

    /// What counts as equal: the check boxes, and the menu with the others.
    fn rules(&mut self, ui: &mut egui::Ui, app: &mut App) {
        let de = app.de;
        let before = (self.case, self.spaces, self.often, self.more);
        ui.checkbox(&mut self.case, tr(de, "Groß und klein unterscheiden", "Tell capitals from small letters"));
        ui.checkbox(
            &mut self.spaces,
            tr(de, "Mehrere Leerzeichen wie eins behandeln", "Treat several spaces like one"),
        );
        ui.checkbox(
            &mut self.often,
            tr(de, "Häufige Zeilen nicht zum Ausrichten nehmen", "Do not align by frequent lines"),
        );
        look::menu_button(ui, tr(de, "Weitere Regeln", "More rules"), |ui| {
            more::framed_boxes(ui);
            let names = [
                tr(de, "Leerzeichen ganz übergehen", "Pass over all spaces"),
                tr(de, "Leere Zeilen übergehen", "Pass over blank lines"),
                tr(de, "Zeilenenden beachten (CR LF / LF)", "Look at the line ends (CR LF / LF)"),
            ];
            for (on, name) in self.more.iter_mut().zip(names) {
                ui.checkbox(on, name);
            }
        });
        if before != (self.case, self.spaces, self.often, self.more) {
            self.options_changed(app);
        }
    }

    /// The two file fields with their choosers.
    fn path_row(&mut self, ui: &mut egui::Ui, app: &mut App, fw: f32) {
        let de = app.de;
        let (hl, hr) = (form::history(&app.set, HIST[0]), form::history(&app.set, HIST[1]));
        let choose = tr(de, "Datei wählen", "Choose a file");
        ui.horizontal(|ui| {
            form::field(ui, "cmp-left", tr(de, "Linke Datei", "Left file"), &mut self.paths[0], &hl, fw);
            if ui.add_sized([25.0, 21.0], egui::Button::new(">>")).tip(choose).clicked() {
                self.chooser_at(app, 0);
            }
            form::field(ui, "cmp-right", tr(de, "Rechte Datei", "Right file"), &mut self.paths[1], &hr, fw);
            if ui.add_sized([25.0, 21.0], egui::Button::new(">>")).tip(choose).clicked() {
                self.chooser_at(app, 1);
            }
        });
    }

    /// Compare, the jumps between differences, the font, the search buttons and the binary switch.
    fn action_row(&mut self, ui: &mut egui::Ui, app: &mut App, shown: bool) {
        let de = app.de;
        ui.horizontal_wrapped(|ui| {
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
                self.set_binary(app, bin);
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
            if ui.add_sized([25.0, 21.0], egui::Button::new(icon)).tip(tip).clicked() {
                let text = self.find.take().map(|f| f.1).unwrap_or_default();
                self.find = Some((s, text));
            }
        }
    }

    /// The edit mode, the extra-lines choice, the pairing of lines, the layout, saving and the encodings.
    fn option_row(&mut self, ui: &mut egui::Ui, app: &mut App, idle: bool) {
        let de = app.de;
        ui.horizontal_wrapped(|ui| {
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
            if ui.add_enabled(self.loaded && idle, egui::Button::new("Sync: 1")).tip(tip).clicked() {
                self.sync(de);
            }
            let tip = tr(de, "Nebeneinander / untereinander", "Side by side / one above the other");
            if ui.button("⇆").tip(tip).clicked() {
                self.vertical = !self.vertical;
                self.persist(app);
            }
            let unsaved = idle && self.dirty.iter().any(|d| *d);
            let tip = tr(de, "Geänderte Dateien speichern", "Save the changed files");
            if ui.add_enabled(unsaved, egui::Button::new("💾")).tip(tip).clicked() {
                self.save(app, false);
            }
            self.encoding_menu(ui, app, de);
        });
    }

    /// The encodings of both panes, as one menu button.
    fn encoding_menu(&mut self, ui: &mut egui::Ui, app: &mut App, de: bool) {
        // once a file is read the button tells what it was read as
        let name = |s: usize| enc_name(if self.loaded { self.sides[s].enc } else { self.enc[s] }, de);
        look::menu_button(ui, format!("{}<->{}", name(0), name(1)), |ui| {
            for s in 0..2 {
                look::menu_button(ui, tr(de, ["Links", "Rechts"][s], ["Left", "Right"][s]), |ui| {
                    self.encoding_entries(ui, app, s);
                });
            }
        });
    }

    /// The encodings to pick for side `s`; a pick sets it at once.
    fn encoding_entries(&mut self, ui: &mut egui::Ui, app: &mut App, s: usize) {
        for (e, name) in encodings(app.de) {
            if ui.selectable_label(self.enc[s] == e, name).clicked() {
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
        let h = (screen * 0.85 - 195.0 - if self.find.is_some() { 30.0 } else { 0.0 }).max(120.0);
        let area_h = (h - (2.0 * rh + 8.0)).min(screen - self.rest - 2.0 * rust_bausteine::look::step::L).max(60.0);
        self.area_h = area_h;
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
            // a line typed where none was gets the end of the others
            let now = if before.is_none() { with_end(&now, self.sides[s].crlf) } else { now };
            *cell_mut(&mut self.rows[k], s) = Some(now);
            self.remember(k, s, before);
            self.changed(k, s);
            self.reframe();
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
            ui.label(if self.status.is_empty() {
                tr(de, "Bereit", "Ready").into()
            } else {
                own_words(&self.status, de)
            });
            if !idle {
                ui.add(egui::ProgressBar::new(0.0).animate(true).corner_radius(3.0).desired_width(160.0));
                stop = more::push(ui, tr(de, "Abbrechen", "Cancel"));
            }
            if self.edit && !self.binary {
                (copy_from, undo) = self.edit_buttons(ui, de, idle);
            }
            close = more::at_end(ui, |ui| more::push(ui, tr(de, "Schließen", "Close")));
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
                let to = 1 - from;
                if !self.sides[to].editable {
                    self.status =
                        tr(de, "Diese Datei kann hier nicht geändert werden.", "This file cannot be changed here.")
                            .into();
                    return;
                }
                // where line ends count, the block brings its own
                let crlf = self.sides[to].crlf.filter(|_| !self.more[2]);
                let old = copy_block(&mut self.rows, b, from, crlf);
                self.undo.push(old);
                self.typing = None;
                (b.0..b.1).for_each(|k| self.changed(k, to));
                self.reframe();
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
    while r.app.busy.is_some() || form::state::<Cmp>(&mut r.app.dlg).is_some_and(|c| c.begin || c.work.is_some()) {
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
        CmpOpts { ignore_case: ic, ignore_spaces: sp, ignore_often: of, ..Default::default() }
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
    fn spaces_blank_lines_and_line_ends_can_be_passed_over() {
        let plain = CmpOpts::default();
        let none = CmpOpts { no_spaces: true, ..plain };
        assert!(blocks_of(&diff(&["a b  c"], &["abc "], none), &none).is_empty());
        // the blank line stands alone, the lines after it still face each other
        let (a, b) = (["x", "", "old", "y"], ["x", "new", "y", "  "]);
        let skip = CmpOpts { ignore_blank: true, ..plain };
        let rows = diff(&a, &b, skip);
        assert_eq!(pairs(&rows), [("x", "x"), ("", "-"), ("old", "new"), ("y", "y"), ("-", "  ")]);
        assert_eq!(blocks_of(&rows, &skip), [(2, 3)]);
        // a line keeps the CR of its end: it counts only when asked for
        assert!(blocks_of(&diff(&["a\r"], &["a"], plain), &plain).is_empty());
        let ends = CmpOpts { line_ends: true, ..plain };
        assert_eq!(blocks_of(&diff(&["a\r"], &["a"], ends), &ends).len(), 1);
    }

    #[test]
    fn long_texts_are_split_at_the_lines_that_occur_once() {
        // more pairs of lines than the table takes, with something new at the start, in the middle and at the end
        let a: Vec<String> = (0..6000).map(|n| format!("line {n}")).collect();
        let mut b = a.clone();
        b.insert(0, "first".into());
        b[3000] = "changed".into();
        b.remove(5000);
        b.push("last".into());
        let o = opts(false, false, true);
        let rows = tools::diff_lines(&a, &b, &o, &[], &tools::Stop::default()).unwrap();
        assert_eq!(blocks_of(&rows, &o), [(0, 1), (3000, 3001), (5000, 5001), (6001, 6002)]);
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
        let seen = |extra: Option<usize>| {
            let v = view(rows.len(), &b, extra);
            (0..view_len(&v)).map(|pos| view_row(&v, pos)).collect::<Vec<_>>()
        };
        assert_eq!(seen(None).len(), 9);
        assert_eq!(seen(Some(0)), [Some(2), None, Some(7)]);
        assert_eq!(seen(Some(1)), [Some(1), Some(2), Some(3), None, Some(6), Some(7), Some(8)]);
        // and back: the place of a row, also of one that is not shown
        let v = view(rows.len(), &b, Some(1));
        assert_eq!([1, 3, 5, 8].map(|k| view_pos(&v, k)), [0, 2, 4, 6]);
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
        let runs = |a: &[u8], b: &[u8]| hex_runs(a, b).unwrap();
        assert_eq!(runs(&x, &y), [(1, 2)]);
        // a longer file: its extra bytes differ
        y.extend([1, 2]);
        x.truncate(16);
        assert_eq!(runs(&x, &y), [(1, 3)]);
        assert!(runs(&[], &[]).is_empty());
        // over the pieces the files are read in
        let (a, mut b) = (vec![7u8; (2 << 20) + 5], vec![7u8; (2 << 20) + 5]);
        b[1 << 20] = 0;
        b[2 << 20] = 0;
        assert_eq!(runs(&a, &b), [(65536, 65537), (131072, 131073)]);
        let job = hex_job([&[65, 0, 66], &[65, 1]], 0, 0, &FontId::monospace(12.0), pal_for_test());
        assert!(job.text.starts_with("00000000  41 00 42"), "{}", job.text);
        assert_eq!((hex_char(65), hex_char(0)), ('A', '.'));
    }

    fn pal_for_test() -> Pal {
        Pal { same: Color32::BLACK, same_back: None, diff: Color32::RED, diff_back: Color32::GRAY }
    }

    #[test]
    fn the_differing_characters_are_marked() {
        assert_eq!(diff_span("3:three", "3:"), [2..7, 2..2]);
        assert_eq!(diff_span("abXcd", "abYcd"), [2..3, 2..3]);
        assert_eq!(diff_span("aa", "aaa"), [2..2, 2..3]);
    }

    #[test]
    fn copying_a_block_and_undoing_it() {
        let o = opts(false, false, false);
        let mut rows = diff(&["a", "x", "b"], &["a", "y", "z", "b"], o);
        let b = blocks_of(&rows, &o)[0];
        let old = copy_block(&mut rows, b, 0, None);
        // the right side now has the left lines of the block
        assert_eq!(rows.iter().filter_map(|r| r.r.clone()).collect::<Vec<_>>(), ["a", "x", "b"]);
        assert_eq!(old.len(), b.1 - b.0);
        // the undo group puts the old right side back
        for (k, s, v) in old {
            *cell_mut(&mut rows[k], s) = v;
        }
        assert_eq!(rows.iter().filter_map(|r| r.r.clone()).collect::<Vec<_>>(), ["a", "y", "z", "b"]);
        // and the other direction: the right block to the left
        let old = copy_block(&mut rows, (1, 3), 1, None);
        assert_eq!(rows.iter().filter_map(|r| r.l.clone()).collect::<Vec<_>>(), ["a", "y", "z", "b"]);
        assert_eq!(old.len(), 2);
        // into a file whose lines end with CR LF the lines come with that end
        copy_block(&mut rows, (1, 2), 0, Some(true));
        assert_eq!(rows[1].r.as_deref(), Some("y\r"));
    }

    #[test]
    fn search_finds_the_next_line_and_wraps() {
        let lines = [Some("alpha"), None, Some("Beta"), Some("beta two")];
        let find = |from: usize, text: &str, ic: bool| find_row(4, from, text, ic, |k| lines[k]);
        assert_eq!(find(0, "beta", true), Some(2));
        assert_eq!(find(2, "beta", true), Some(3));
        assert_eq!(find(3, "alpha", true), Some(0));
        assert_eq!(find(0, "beta", false), Some(3));
        assert_eq!(find(0, "gamma", true), None);
        assert_eq!(find(0, "", true), None);
    }

    #[test]
    fn bytes_are_found_across_the_pieces_of_a_file() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("big.bin");
        let mut b = vec![b'.'; (2 << 20) + 100];
        b[(1 << 20) - 2..(1 << 20) + 2].copy_from_slice(b"Word");
        fs::write(&p, &b).unwrap();
        let find = |from: u64, want: &[u8], ic: bool| find_bytes(&p, from, want, ic, &tools::Stop::default()).unwrap();
        assert_eq!(find(0, b"word", true), Some((1 << 20) - 2));
        assert_eq!(find(0, b"word", false), None);
        // from behind the hit, and from within it, the search goes on at the start
        assert_eq!(find(2 << 20, b"Word", false), Some((1 << 20) - 2));
        assert_eq!(find(1 << 20, b"Word", false), Some((1 << 20) - 2));
    }

    #[test]
    fn reading_and_writing_keeps_the_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let read = |name: &str, bytes: &[u8], enc: u32| {
            let p = dir.join(name);
            fs::write(&p, bytes).unwrap();
            let mut side = read_side(&p, enc, &tools::Stop::default()).unwrap();
            let lines = side.lines();
            (side, lines)
        };
        let wide = |s: &str, f: fn(u16) -> [u8; 2]| s.encode_utf16().flat_map(f).collect::<Vec<u8>>();
        let be = [vec![0xFE, 0xFF], wide("ab\n", u16::to_be_bytes)].concat();
        let cases: [(&str, &[u8], u32, u32); 11] = [
            ("plain.txt", b"one\r\ntwo\r\n", 0, 0),
            ("noend.txt", b"one\ntwo", 0, 0),
            ("empty.txt", b"", UTF8, UTF8),
            ("utf8.txt", "gr\u{fc}\u{df}e\n".as_bytes(), AUTO, UTF8),
            ("ansi.txt", b"gr\xFC\xDFe\n", AUTO, 0),
            ("bom8.txt", b"\xEF\xBB\xBFhi\n", 0, UTF8),
            ("dos.txt", b"\x82x\n", 1, 1),
            ("le.txt", &wide("ab cd ef\r\n", u16::to_le_bytes), AUTO, U16LE),
            // a big-endian mark: the byte order is kept
            ("be.txt", &be, 0, U16BE),
            // both kinds of line ends, and one within the last line
            ("mixed.txt", b"a\r\nb\n", AUTO, UTF8),
            ("odd.txt", b"a\r\nb\r", AUTO, UTF8),
        ];
        for (name, bytes, asked, enc) in cases {
            let (side, lines) = read(name, bytes, asked);
            assert!(side.editable && side.enc == enc, "{name}: {}", side.enc);
            assert_eq!(encode(&lines, &side).unwrap(), bytes, "{name}");
        }
        // a line without its end gets the one of the file, the last line has none
        let (side, mut lines) = read("add.txt", b"a\r\nb", AUTO);
        lines.push("c".into());
        assert_eq!(encode(&lines, &side).unwrap(), b"a\r\nb\r\nc");
        // invalid UTF-8 is shown, but the file is read-only: writing it back would change it
        assert!(!read("bad.txt", b"ok \xFF\n", UTF8).0.editable);
        // a character the encoding cannot hold: no bytes for it
        let side = Side { enc: 1, editable: true, nl_end: true, crlf: Some(false), ..Default::default() };
        assert!(encode(&s(&["\u{4e2d}"]), &side).is_none());
        // a file over the size ceiling is read-only
        let big = dir.join("big.txt");
        fs::File::create(&big).unwrap().set_len(CAP + 1).unwrap();
        let mut side = read_side(&big, 0, &tools::Stop::default()).unwrap();
        side.lines();
        assert!(!side.editable && side.size == CAP + 1);
    }

    #[test]
    fn saving_replaces_the_file_in_one_step() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("save.txt");
        fs::write(&p, b"old").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::{symlink, PermissionsExt};
            fs::set_permissions(&p, fs::Permissions::from_mode(0o750)).unwrap();
            let link = dir.path().join("link");
            symlink(&p, &link).unwrap();
            // through a link the file behind it is written, and it keeps its rights
            write_safe(&link, b"new").unwrap();
            assert!(link.is_symlink() && fs::metadata(&p).unwrap().permissions().mode() & 0o777 == 0o750);
            fs::remove_file(&link).unwrap();
        }
        write_safe(&p, b"new").unwrap();
        assert_eq!(fs::read(&p).unwrap(), b"new");
        let mut lock = fs::metadata(&p).unwrap().permissions();
        lock.set_readonly(true);
        fs::set_permissions(&p, lock.clone()).unwrap();
        assert!(write_safe(&p, b"x").is_err(), "a locked file stays");
        assert_eq!((fs::read(&p).unwrap(), fs::read_dir(dir.path()).unwrap().count()), (b"new".to_vec(), 1));
        #[cfg(windows)]
        #[allow(clippy::permissions_set_readonly_false)]
        {
            lock.set_readonly(false);
            fs::set_permissions(&p, lock).unwrap();
        }
    }

    #[test]
    fn decoding_follows_the_byte_order_mark_first() {
        assert_eq!(sniff(b"\xEF\xBB\xBFx", 0), (UTF8, vec![0xEF, 0xBB, 0xBF]));
        assert_eq!(sniff(b"\xFF\xFEx\0", 0).0, U16LE);
        assert_eq!(sniff(b"x", 1250), (1250, vec![]));
        assert_eq!(sniff(b"\0a\0b", AUTO).0, U16BE);
        // the part of a long file ends within a character
        assert_eq!(sniff(b"gr\xC3", AUTO).0, UTF8);
        assert_eq!(decode(U16LE, &[b'a', 0, b'b', 0]), "ab");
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
        assert_eq!(cmp_of(&mut r).view, [Part { at: 0, s: 0, e: 3 }]);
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

    #[test]
    fn the_window_fits_with_a_big_font() {
        let mut r = Rig::plain("cmp-font", &[("one.txt", "a\nb\n"), ("two.txt", "a\nc\n")]);
        r.app.run_line("cm_CompareFilesByContent");
        for dpi in ["96", "120", "154"] {
            r.dpi(dpi);
            let screen = egui::Rect::from_min_size(Default::default(), r.size);
            let whole = r.ctx.memory(|m| m.area_rect(egui::Id::unique("cmp"))).unwrap();
            assert!(screen.contains_rect(whole), "{dpi} dpi: {whole:?}");
            // beside the buttons there was so little room that a text had one letter in a line
            let high = |name| r.find(Role::CheckBox, name, 0).unwrap().1.height();
            let (line, long) = (high("Binär"), high("Häufige Zeilen nicht zum Ausrichten nehmen"));
            assert!(long < 2.0 * line, "{dpi} dpi: {long} instead of {line}");
        }
    }
}
