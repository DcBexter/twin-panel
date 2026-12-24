//! The search window, saved searches, and the selection types built from them.
use super::{
    conf, copydlg, egui, extra, filter, form, fsops, hash, mech, more, ops, pack, place, preselect, props, sys, tools,
    tr, vec2, viewer, App, Arc, AtomicU8, Dlg, Duration, Entry, HashMap, Key, Mutex, Ordering, Path, PathBuf,
};
use crate::ftpcopy::Kit;
use crate::more::Tip as _;
use crate::place::Place;
use crate::raw::{self, At, Raw};
use chrono::Datelike;
use regex::{Regex, RegexBuilder};
use rust_bausteine::look::step;
use std::collections::BTreeSet;
use std::io::Read as _;
use std::sync::atomic::{AtomicBool, AtomicUsize};
use std::{fs, io};

#[path = "find_ftp.rs"]
mod far;

/// Files are read whole for the text search, up to this size.
const TEXT_MAX: u64 = 64 << 20;
/// Bigger files are searched block by block. Each block starts OVERLAP bytes before the end of the last one,
/// so a match that crosses a border is found.
// ponytail: a match longer than OVERLAP that crosses a border is missed
const BLOCK: usize = 16 << 20;
const OVERLAP: usize = 1 << 20;
/// So near to a border of a block a match is not taken when its pattern asks what stands beside it.
const EDGE: usize = 8;
/// The bytes of a file that are summed first when duplicates by content are looked for.
const HEAD_MAX: u64 = 64 << 10;
/// How many earlier result lists "<" goes back through.
const LISTS: usize = 10;
/// The attribute boxes in the order they are kept, with their Windows bits.
const ATTRS: [(&str, &str, u32); 7] = [
    ("Archiv", "Archive", 0x20),
    ("Nur Lesen", "Read only", 1),
    ("Versteckt", "Hidden", 2),
    ("System", "System", 4),
    ("Verzeichnis", "Directory", 0x10),
    ("Komprimiert", "Compressed", 0x800),
    ("Verschlüsselt", "Encrypted", 0x4000),
];
/// Files that are ZIP archives of xml texts.
const OFFICE: [&str; 9] = ["docx", "docm", "xlsx", "xlsm", "pptx", "odt", "ods", "odp", "epub"];

/// How one field of a search is written into a saved record.
trait Field {
    fn put(&self) -> Vec<String>;
    fn take(&mut self, v: &str);
}

impl Field for bool {
    fn put(&self) -> Vec<String> {
        vec![(*self as u8).to_string()]
    }
    fn take(&mut self, v: &str) {
        *self = v == "1";
    }
}

impl Field for String {
    fn put(&self) -> Vec<String> {
        vec![self.clone()]
    }
    fn take(&mut self, v: &str) {
        *self = v.into();
    }
}

macro_rules! number_field {
    ($($t:ty)*) => {$(
        impl Field for $t {
            fn put(&self) -> Vec<String> {
                vec![self.to_string()]
            }
            fn take(&mut self, v: &str) {
                if let Ok(n) = v.parse() {
                    *self = n;
                }
            }
        }
    )*};
}
number_field!(u64 usize i32);

impl<const N: usize> Field for [bool; N] {
    fn put(&self) -> Vec<String> {
        vec![self.iter().map(|b| if *b { '1' } else { '0' }).collect()]
    }
    fn take(&mut self, v: &str) {
        for (b, c) in self.iter_mut().zip(v.chars()) {
            *b = c == '1';
        }
    }
}

impl<const N: usize> Field for [Option<bool>; N] {
    fn put(&self) -> Vec<String> {
        vec![self.iter().map(|b| b.map_or('-', |b| if b { '1' } else { '0' })).collect()]
    }
    fn take(&mut self, v: &str) {
        for (b, c) in self.iter_mut().zip(v.chars()) {
            *b = match c {
                '1' => Some(true),
                '0' => Some(false),
                _ => None,
            };
        }
    }
}

/// Rules: (property, comparison, value); saved by the property's English name.
impl Field for Vec<(usize, usize, String)> {
    fn put(&self) -> Vec<String> {
        self.iter().map(|(p, o, w)| format!("{}|{o}|{w}", props::PROPS.get(*p).map_or("", |p| p.en))).collect()
    }
    fn take(&mut self, v: &str) {
        let mut it = v.splitn(3, '|');
        if let (Some(p), Some(o), Some(w)) =
            (it.next().and_then(props::find), it.next().and_then(|o| o.parse().ok()), it.next())
        {
            self.push((p, o, w.to_string()));
        }
    }
}

macro_rules! query {
    ($($(#[$doc:meta])* $f:ident: $t:ty = $d:expr,)*) => {
        /// Everything the four tabs of the search window hold.
        #[derive(Clone, PartialEq, Debug)]
        pub struct Query {
            $($(#[$doc])* pub $f: $t,)*
        }

        impl Default for Query {
            fn default() -> Query {
                Query { $($f: $d,)* }
            }
        }

        impl Query {
            /// The record a search is saved as: its name, then every field that is not at its first value.
            pub fn rec(&self, name: &str) -> Vec<String> {
                let d = Query::default();
                let mut v = vec![name.to_string()];
                $(if self.$f != d.$f {
                    v.extend(self.$f.put().into_iter().map(|x| format!("{}={x}", stringify!($f))));
                })*
                v
            }

            pub fn from_rec(rec: &[String]) -> Query {
                let mut q = Query::default();
                for (k, v) in rec.iter().skip(1).filter_map(|s| s.split_once('=')) {
                    match k {
                        $(stringify!($f) => q.$f.take(v),)*
                        _ => {}
                    }
                }
                q
            }
        }
    };
}

query! {
    pat: String = String::new(),
    /// the folders to search, with ";" between them
    dirs: String = String::new(),
    regex: bool = false,
    everything: bool = false,
    only_marked: bool = false,
    archives: bool = false,
    /// -1 = all levels, 0 = this folder only, n = so many levels below it
    depth: i32 = -1,
    text_on: bool = false,
    text: String = String::new(),
    words: bool = false,
    case: bool = false,
    text_regex: bool = false,
    hex: bool = false,
    not: bool = false,
    /// ANSI, DOS, UTF-16, UTF-8, office files, the properties named in `text_props`
    enc: [bool; 6] = [true, false, false, true, false, false],
    /// English names of properties with "," between them
    text_props: String = String::new(),
    date_on: bool = false,
    from: String = String::new(),
    to: String = String::new(),
    newer_on: bool = false,
    newer: u64 = 1,
    /// minutes, hours, days, weeks, months, years
    newer_unit: usize = 2,
    older_on: bool = false,
    older: u64 = 1,
    older_unit: usize = 2,
    size_on: bool = false,
    /// = > <
    size_op: usize = 0,
    size: u64 = 1,
    /// bytes, kbytes, Mbytes, Gbytes
    size_unit: usize = 1,
    attr_on: bool = false,
    /// in the order of `ATTRS`
    attrs: [Option<bool>; 7] = [None; 7],
    dup: bool = false,
    dup_name: bool = true,
    dup_size: bool = true,
    dup_content: bool = false,
    dup_fields: bool = false,
    /// English names of the properties that must be the same
    dup_props: String = String::new(),
    rules_on: bool = false,
    /// one rule is enough (otherwise all must hold)
    any: bool = false,
    rules: Vec<(usize, usize, String)> = Vec::new(),
}

fn prop_list(s: &str) -> Vec<usize> {
    s.split(',').filter_map(|n| props::find(n.trim())).collect()
}

/// The moment `n` units ago.
fn ago(n: u64, unit: usize) -> i64 {
    let now = chrono::Local::now();
    let n = n.min(1_000_000);
    let t = match unit {
        4 => now.checked_sub_months(chrono::Months::new(n as u32)),
        5 => now.checked_sub_months(chrono::Months::new(n as u32 * 12)),
        _ => Some(now - chrono::Duration::seconds(n as i64 * [60, 3600, 86400, 604800][unit.min(3)])),
    };
    t.map_or(0, |t| t.timestamp())
}

pub fn parse_hex(s: &str) -> Option<Vec<u8>> {
    let d: Vec<u32> = s.chars().filter(|c| !c.is_whitespace()).map(|c| c.to_digit(16)).collect::<Option<_>>()?;
    (!d.is_empty() && d.len().is_multiple_of(2)).then(|| d.chunks(2).map(|p| (p[0] * 16 + p[1]) as u8).collect())
}

/// The text of xml without its tags; where a paragraph, a cell or a line ends, a space stands.
fn untag(s: &str) -> String {
    const BREAKS: [&str; 16] =
        ["p", "si", "c", "row", "br", "h", "div", "li", "td", "tr", "title", "tab", "line-break", "h1", "h2", "h3"];
    let mut out = String::with_capacity(s.len() / 2);
    let mut rest = s;
    while let Some(a) = rest.find('<') {
        out.push_str(&rest[..a]);
        let Some(b) = rest[a..].find('>') else {
            rest = "";
            break;
        };
        let tag = rest[a + 1..a + b].trim_start_matches('/');
        let name = tag.split([' ', '/', '\t', '\n']).next().unwrap_or("");
        if BREAKS.contains(&name.rsplit(':').next().unwrap_or("")) {
            out.push(' ');
        }
        rest = &rest[a + b + 1..];
    }
    out.push_str(rest);
    // "&amp;" last: what it stands for is not read as the start of another name
    out.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
}

/// The text of an office file: all its xml and html parts.
fn office(path: &Path) -> io::Result<String> {
    use io::Read;
    let mut ar = zip::ZipArchive::new(fs::File::open(path)?).map_err(io::Error::other)?;
    let (mut out, mut left) = (String::new(), TEXT_MAX);
    for i in 0..ar.len() {
        let Ok(f) = ar.by_index(i) else { continue };
        let Ok(n) = f.name().map(|n| n.to_lowercase()) else {
            continue;
        };
        if ![".xml", ".xhtml", ".html", ".htm"].iter().any(|e| n.ends_with(e)) {
            continue;
        }
        let mut b = Vec::new();
        f.take(left).read_to_end(&mut b)?;
        left -= b.len() as u64;
        out += &untag(&String::from_utf8_lossy(&b));
        out.push(' ');
    }
    Ok(out)
}

pub fn utf16(b: &[u8]) -> String {
    let (b, big) = match b {
        [0xFE, 0xFF, r @ ..] => (r, true),
        [0xFF, 0xFE, r @ ..] => (r, false),
        _ => (b, false),
    };
    let w: Vec<u16> = b
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| if big { u16::from_be_bytes(*c) } else { u16::from_le_bytes(*c) })
        .collect();
    String::from_utf16_lossy(&w)
}

/// A regex of the search box; the error names the box and the regex library's message.
fn build_re(de: bool, src: &str, case: bool) -> Result<Regex, String> {
    let head = tr(de, "Fehler im regulären Ausdruck:", "Error in the regular expression:");
    RegexBuilder::new(src).case_insensitive(!case).build().map_err(|e| format!("{head}\n{e}"))
}

/// The wildcard pattern of the name box: a plain word finds every name that contains it.
fn name_pattern(pat: &str) -> String {
    if pat.trim().is_empty() {
        return "*.*".to_string();
    }
    let wrap = |t: &str| {
        if t.contains(['*', '?', '|', '"']) || t.is_empty() {
            t.to_string()
        } else {
            format!("*{t}*")
        }
    };
    pat.split([' ', ';']).map(wrap).collect::<Vec<_>>().join(" ")
}

/// The text search: a regex, or the bytes of a hex pattern; nothing when no text is asked.
fn text_search(q: &Query, de: bool) -> Result<(Option<Regex>, Option<Vec<u8>>), String> {
    if !q.text_on || q.text.is_empty() {
        return Ok((None, None));
    }
    if q.hex {
        let hint = tr(
            de,
            "Hex: bitte Paare der Ziffern 0-9 und A-F angeben, z.B. 4D 5A.",
            "Hex: please give pairs of the digits 0-9 and A-F, e.g. 4D 5A.",
        );
        return Ok((None, Some(parse_hex(&q.text).ok_or(hint)?)));
    }
    let src = if q.text_regex { q.text.clone() } else { regex::escape(&q.text) };
    let src = if q.words { format!(r"\b(?:{src})\b") } else { src };
    Ok((Some(build_re(de, &src, q.case)?), None))
}

/// One end of the date range: an empty box is open (`open`), a date is its day number.
fn day_of(de: bool, s: &str, open: i64) -> Result<i64, String> {
    match s.trim() {
        "" => Ok(open),
        s => props::parse_date(s).ok_or_else(|| {
            format!(
                "\"{s}\"\n{}",
                tr(de, "Das Datum bitte als TT.MM.JJJJ angeben.", "Please give the date as DD.MM.YYYY.")
            )
        }),
    }
}

fn day_range(q: &Query, de: bool) -> Result<Option<(i64, i64)>, String> {
    if !q.date_on {
        return Ok(None);
    }
    Ok(Some((day_of(de, &q.from, i64::MIN)?, day_of(de, &q.to, i64::MAX)?)))
}

/// The size box in its unit; "=" compares in the unit: 1 kbytes are 1024 to 2047 bytes.
fn size_ok(q: &Query, size: u64) -> bool {
    let unit = [1u64, 1 << 10, 1 << 20, 1 << 30][q.size_unit.min(3)];
    match q.size_op {
        0 => size / unit == q.size,
        1 => size > q.size.saturating_mul(unit),
        _ => size < q.size.saturating_mul(unit),
    }
}

/// A search made ready to be asked for many files.
pub struct Job {
    q: Query,
    pat: String,
    name_re: Option<Regex>,
    text_re: Option<Regex>,
    hex: Option<Vec<u8>>,
    days: Option<(i64, i64)>,
    /// changed at this moment or later
    newer: Option<i64>,
    /// changed before this moment
    older: Option<i64>,
    rules: Vec<props::Rule>,
    text_props: Vec<usize>,
    cx: props::Cx,
    /// the pattern asks for the start or end of a word or of the text
    edges: bool,
    /// a search that is stopped does not read a big file to its end
    pub stop: tools::Stop,
}

impl Job {
    /// Err = what is wrong with the search as typed.
    pub fn new(q: &Query, de: bool) -> Result<Job, String> {
        let pat = name_pattern(&q.pat);
        let name_re = if q.regex && !q.pat.trim().is_empty() { Some(build_re(de, &q.pat, false)?) } else { None };
        let (text_re, hex) = text_search(q, de)?;
        let days = day_range(q, de)?;
        Ok(Job {
            pat,
            name_re,
            text_re,
            hex,
            days,
            newer: q.newer_on.then(|| ago(q.newer, q.newer_unit)),
            older: q.older_on.then(|| ago(q.older, q.older_unit)),
            rules: if q.rules_on {
                q.rules.iter().map(|(p, o, w)| props::Rule::new(*p, *o, w)).collect()
            } else {
                Vec::new()
            },
            text_props: if q.enc[5] { prop_list(&q.text_props) } else { Vec::new() },
            cx: props::Cx::default(),
            // ponytail: a "^" or "$" that is meant as itself costs nothing but a second look at the borders
            edges: q.words
                || (q.text_regex && ["^", "$", "\\b", "\\B", "\\A", "\\z"].iter().any(|e| q.text.contains(e))),
            stop: Default::default(),
            q: q.clone(),
        })
    }

    fn has_text(&self) -> bool {
        self.text_re.is_some() || self.hex.is_some()
    }

    /// Nothing is asked that only a file on a drive can answer (so the search can look into archives).
    fn plain(&self) -> bool {
        !self.q.attr_on && self.rules.is_empty()
    }

    /// What the name, the size and the time say. Folders have no size and no text.
    pub fn light(&self, name: &str, is_dir: bool, size: u64, mtime: i64) -> bool {
        let q = &self.q;
        if !self.name_ok(name) {
            return false;
        }
        if is_dir && (q.size_on || q.dup || self.has_text()) {
            return false;
        }
        if q.size_on && !size_ok(q, size) {
            return false;
        }
        if !self.in_days(mtime) {
            return false;
        }
        self.newer.is_none_or(|t| mtime >= t) && self.older.is_none_or(|t| mtime != 0 && mtime < t)
    }

    fn name_ok(&self, name: &str) -> bool {
        match &self.name_re {
            Some(r) => r.is_match(name),
            None => mech::wild(&self.pat, name),
        }
    }

    /// True when no date range is set, or the time lies in it (a time of 0 is unknown).
    fn in_days(&self, mtime: i64) -> bool {
        let Some((from, to)) = self.days else {
            return true;
        };
        let day = chrono::DateTime::from_timestamp(mtime, 0)
            .map(|d| d.with_timezone(&chrono::Local).num_days_from_ce() as i64);
        mtime != 0 && day.is_some_and(|d| (from..=to).contains(&d))
    }

    /// The whole question for a file or folder on a drive.
    pub fn fits(&mut self, path: &Path, md: &fs::Metadata) -> bool {
        self.outside(path, md) && self.inside(path, md)
    }

    /// The search as it was typed.
    pub fn query(&self) -> &Query {
        &self.q
    }

    /// What the text in the file says; true when no text is asked for.
    pub fn inside(&mut self, path: &Path, md: &fs::Metadata) -> bool {
        !self.has_text() || self.text_in(path, md) != self.q.not
    }

    /// Everything but the text in the file.
    fn outside(&mut self, path: &Path, md: &fs::Metadata) -> bool {
        let name = path.file_name().unwrap_or_default().text();
        let mtime = md.modified().ok().map_or(0, |t| chrono::DateTime::<chrono::Local>::from(t).timestamp());
        if !self.light(&name, md.is_dir(), md.len(), mtime) {
            return false;
        }
        if self.q.attr_on {
            let bits = props::bits(path, md);
            if !ATTRS.iter().zip(self.q.attrs).all(|(a, want)| want.is_none_or(|w| (bits & a.2 != 0) == w)) {
                return false;
            }
        }
        if !self.rules.is_empty() {
            let (rules, cx) = (&self.rules, &mut self.cx);
            let mut ok = |r: &props::Rule| r.ok(path, md, cx);
            return if self.q.any { rules.iter().any(&mut ok) } else { rules.iter().all(&mut ok) };
        }
        true
    }

    fn text_in(&mut self, path: &Path, md: &fs::Metadata) -> bool {
        let ext = path.extension().unwrap_or_default().to_string_lossy().to_lowercase();
        if self.q.enc[4] && OFFICE.contains(&ext.as_str()) && office(path).is_ok_and(|t| self.has(&t)) {
            return true;
        }
        for i in self.text_props.clone() {
            let v = props::get(i, path, md, &mut self.cx);
            if self.has(&v.text) {
                return true;
            }
        }
        if md.len() <= TEXT_MAX {
            fs::read(path).is_ok_and(|b| self.in_bytes(&b))
        } else {
            self.in_blocks(path)
        }
    }

    /// The text search in a file read block by block (every block is `BLOCK` bytes after the carried
    /// `OVERLAP`). The block starts stay even, so UTF-16 text keeps its alignment.
    fn in_blocks(&self, path: &Path) -> bool {
        let Ok(mut f) = fs::File::open(path) else {
            return false;
        };
        let (mut block, mut first, mut big) = (Vec::new(), true, false);
        while !self.stop.load(Ordering::Relaxed) {
            let Ok(got) = io::Read::take(&mut f, BLOCK as u64).read_to_end(&mut block) else {
                return false;
            };
            big |= first && block.starts_with(&[0xFE, 0xFF]);
            let last = got < BLOCK;
            if self.in_part(&block, first, last) {
                return true;
            }
            if last {
                return false;
            }
            // each block tells the byte order again
            let mark: &[u8] = if big { &[0xFE, 0xFF] } else { &[] };
            block = [mark, &block[block.len() - OVERLAP..]].concat();
            first = false;
        }
        false
    }

    fn has(&self, hay: &str) -> bool {
        self.has_part(hay, true, true)
    }

    /// The pattern in a part of a text; `first` and `last` = the part begins or ends with the text.
    fn has_part(&self, hay: &str, first: bool, last: bool) -> bool {
        let Some(re) = &self.text_re else { return false };
        if !self.edges || (first && last) {
            return re.is_match(hay);
        }
        // where the text was cut it only seems to begin or end; the next block has that place in its middle
        re.find_iter(hay).any(|m| (first || m.start() >= EDGE) && (last || m.end() + EDGE <= hay.len()))
    }

    /// The text search in the bytes of a file, read by each ticked character set.
    pub fn in_bytes(&self, b: &[u8]) -> bool {
        self.in_part(b, true, true)
    }

    fn in_part(&self, b: &[u8], first: bool, last: bool) -> bool {
        if let Some(h) = &self.hex {
            return b.windows(h.len()).any(|w| w == &h[..]);
        }
        let e = self.q.enc;
        let has = |s: String| self.has_part(&s, first, last);
        let plain = self.q.text.is_ascii() && !self.q.text_regex && !self.q.words;
        // no box ticked reads like the first one
        ((e[0] || !e.contains(&true)) && has(sys::decode(0, b).unwrap_or_else(|| tools::plain_dec(b, false))))
            || (e[1] && has(sys::decode(1, b).unwrap_or_else(|| tools::plain_dec(b, true))))
            || (e[2] && has(utf16(b)))
            // plain letters look the same in both: they were not there
            || (e[3] && !(e[0] && plain) && has(String::from_utf8_lossy(b).into_owned()))
    }
}

/// One line of the result list. An empty path stands between two groups of doubles.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Hit {
    pub path: PathBuf,
    pub is_dir: bool,
    /// the archive the hit is in, and its name in there ("a/b.txt")
    pub arch: Option<(PathBuf, String)>,
    /// the server it is on, the folder there, and what the server says about it; `path` is only its address then
    pub far: Option<far::Spot>,
}

impl Hit {
    fn at(path: PathBuf) -> Hit {
        Hit { path, ..Default::default() }
    }

    /// `path` names a file or folder of this computer.
    fn on_disk(&self) -> bool {
        self.arch.is_none() && self.far.is_none() && !self.path.as_os_str().is_empty()
    }
}

#[derive(Default)]
struct Shared {
    hits: Mutex<Vec<Hit>>,
    /// the folder the search is in
    at: Mutex<String>,
    /// folders and files of a server that could not be read
    failed: AtomicUsize,
    stop: tools::Stop,
    done: AtomicBool,
}

/// A search at work in a thread of its own.
pub struct Run(Arc<Shared>);

impl Run {
    /// `flat`: `roots` are tested one by one, folders are not gone into.
    pub fn start(q: &Query, roots: Vec<Hit>, flat: bool, kit: Kit) -> Result<Run, String> {
        let sh = Arc::new(Shared::default());
        let mut w = Walk { job: Job::new(q, kit.de)?, sh: sh.clone(), cand: Vec::new(), kit, zip: None };
        if roots.iter().any(|r| r.far.is_some()) {
            w.job.far_ok(w.kit.de)?;
        }
        w.job.stop = sh.stop.clone();
        std::thread::spawn(move || {
            w.go(roots, flat);
            w.sh.done.store(true, Ordering::Relaxed);
        });
        Ok(Run(sh))
    }

    pub fn done(&self) -> bool {
        self.0.done.load(Ordering::Relaxed)
    }

    pub fn stop(&self) {
        self.0.stop.store(true, Ordering::Relaxed);
    }

    /// Adds what was found since the last call.
    pub fn fetch(&self, into: &mut Vec<Hit>) {
        let h = self.0.hits.lock().unwrap();
        if h.len() > into.len() {
            into.extend_from_slice(&h[into.len()..]);
        }
    }

    fn at(&self) -> String {
        self.0.at.lock().unwrap().clone()
    }

    fn failed(&self) -> usize {
        self.0.failed.load(Ordering::Relaxed)
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        self.stop();
    }
}

/// A ZIP file (or the copy of another archive) that stays open while its entries are searched.
struct Zip {
    path: PathBuf,
    ar: zip::ZipArchive<io::BufReader<fs::File>>,
    /// the place of each entry by the name the list shows
    at: HashMap<String, usize>,
}

impl Zip {
    fn open(path: &Path) -> io::Result<Zip> {
        let file = fs::File::open(pack::resolve(path)?)?;
        let ar = zip::ZipArchive::new(io::BufReader::new(file)).map_err(io::Error::other)?;
        let (cp, mut at) = (fsops::zip_cp(path), HashMap::new());
        for i in 0..ar.len() {
            if let Some(n) = ar.by_index_data(i).ok().and_then(|f| fsops::zname(&f, cp)) {
                at.entry(n.replace('\\', "/")).or_insert(i);
            }
        }
        Ok(Zip { path: path.to_path_buf(), ar, at })
    }

    /// The first `TEXT_MAX` bytes of an entry; None = it cannot be read.
    fn head(&mut self, name: &str) -> Option<Vec<u8>> {
        let (i, mut buf) = (*self.at.get(name)?, Vec::new());
        let f = match pack::pass(&self.path) {
            Some(p) => self.ar.by_index_decrypt(i, p.as_bytes()),
            None => self.ar.by_index(i),
        };
        f.ok()?.take(TEXT_MAX).read_to_end(&mut buf).ok()?;
        Some(buf)
    }
}

struct Walk {
    job: Job,
    sh: Arc<Shared>,
    /// the search for doubles collects first: file and size
    cand: Vec<(PathBuf, u64)>,
    /// how files come from a server
    kit: Kit,
    /// the archive whose entries were read last
    zip: Option<Zip>,
}

impl Walk {
    fn stopped(&self) -> bool {
        self.sh.stop.load(Ordering::Relaxed)
    }

    fn hit(&mut self, h: Hit, size: u64) {
        if !self.job.q.dup {
            self.sh.hits.lock().unwrap().push(h);
        } else if h.arch.is_none() {
            self.cand.push((h.path, size));
        }
    }

    /// One file or folder on a drive: the question, and a look inside when it is an archive.
    fn one(&mut self, path: &Path, md: &fs::Metadata) {
        // a search that was stopped within the file has no answer for it
        if self.job.fits(path, md) && !self.stopped() {
            self.hit(Hit { path: path.to_path_buf(), is_dir: md.is_dir(), ..Default::default() }, md.len());
        }
        if self.job.q.archives && md.is_file() && pack::kind(&path.to_string_lossy()).is_some() {
            self.archive(path, String::new(), -1);
        }
    }

    fn tree(&mut self, root: &Path) {
        let depth = self.job.q.depth;
        let mut stack = vec![(root.to_path_buf(), 0)];
        while let Some((dir, level)) = stack.pop() {
            if self.stopped() {
                return;
            }
            *self.sh.at.lock().unwrap() = dir.text();
            let Ok(rd) = fs::read_dir(&dir) else { continue };
            let mut subs = Vec::new();
            for e in rd.flatten() {
                // a link is not followed: a linked folder counts as one file
                let Ok(md) = e.metadata() else { continue };
                let p = e.path();
                self.one(&p, &md);
                if md.is_dir() && (depth < 0 || level < depth) {
                    subs.push((p, level + 1));
                }
            }
            stack.extend(subs.into_iter().rev());
        }
    }

    /// The files inside an archive, from the folder `pre` on ("" or "a/b/"), `depth` folders deep.
    fn archive(&mut self, zip: &Path, pre: String, depth: i32) {
        // ponytail: the list is read once per folder in the archive (the text of its files needs it open only once), and
        // other formats than ZIP are copied first; sort one list into folders if archives with many folders get slow
        let mut stack = vec![(pre, 0)];
        while let Some((pre, level)) = stack.pop() {
            if self.stopped() {
                return;
            }
            *self.sh.at.lock().unwrap() = zip.join(&pre).text();
            let Ok(list) = fsops::list_zip(zip, &pre) else { continue };
            for e in list {
                if e.is_dir && (depth < 0 || level < depth) {
                    stack.push((format!("{pre}{}/", e.name), level + 1));
                }
                self.packed(zip, &pre, e);
            }
        }
    }

    /// Whether the text is in the entry `inner` of the archive `zip`; an entry that cannot be read does not have it.
    fn text_packed(&mut self, zip: &Path, inner: &str) -> bool {
        if self.zip.as_ref().is_none_or(|z| z.path != zip) {
            self.zip = Zip::open(zip).ok();
        }
        // ponytail: of an entry the first 64 MB are searched
        self.zip.as_mut().and_then(|z| z.head(inner)).is_some_and(|b| self.job.in_bytes(&b))
    }

    /// One entry of an archive by name, size, time and text.
    fn packed(&mut self, zip: &Path, pre: &str, e: Entry) {
        if !self.job.plain() || !self.job.light(&e.name, e.is_dir, e.size, e.mtime) {
            return;
        }
        let inner = format!("{pre}{}", e.name);
        if self.job.has_text() && self.text_packed(zip, &inner) == self.job.q.not {
            return;
        }
        let path = inner.split('/').fold(zip.to_path_buf(), |p, c| p.join(c));
        self.hit(Hit { path, is_dir: e.is_dir, arch: Some((zip.to_path_buf(), inner)), far: None }, e.size);
    }

    /// A root of the search that lies in an archive: a folder is gone through, a file (or with `flat`
    /// also a folder) is asked itself.
    fn in_archive(&mut self, zip: &Path, inner: &str, flat: bool) {
        let (up, name) = inner.rsplit_once('/').map_or(("", inner), |(u, n)| (u, n));
        let up = if up.is_empty() { String::new() } else { format!("{up}/") };
        let own = fsops::list_zip(zip, &up).ok().and_then(|l| l.into_iter().find(|e| e.name == name));
        match own {
            Some(e) if flat || !e.is_dir => self.packed(zip, &up, e),
            None if !inner.is_empty() => {}
            _ => {
                let pre = if inner.is_empty() { String::new() } else { format!("{inner}/") };
                self.archive(zip, pre, self.job.q.depth);
            }
        }
    }

    /// The other search program lists what is below `root`; each of its lines is then asked here.
    fn everything(&mut self, es: &Path, root: &Path) -> bool {
        static N: AtomicU8 = AtomicU8::new(0);
        let out = std::env::temp_dir().join(format!(
            "twin-panel-es-{}-{}.txt",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let mut c = std::process::Command::new(es);
        c.arg("-path").arg(root).arg("-export-txt").arg(&out);
        *self.sh.at.lock().unwrap() = root.text();
        #[cfg(all(unix, not(target_os = "macos")))]
        let text = ops::located(es, root);
        #[cfg(any(windows, target_os = "macos"))]
        let text = sys::output(&mut c).and_then(|_| fs::read(&out));
        let _ = fs::remove_file(&out);
        let Ok(text) = text else { return false };
        let text = String::from_utf8_lossy(&text).into_owned();
        self.each_line(root, text.lines().map(|l| l.trim_start_matches('\u{feff}').trim()));
        true
    }

    /// The index search of Linux: plocate or locate lists the names below `root` that still exist
    /// (`-e`); each of them is then asked here like a file the walk found.
    fn locate(&mut self, prog: &Path, root: &Path) -> bool {
        let mut c = std::process::Command::new(prog);
        c.args(["-0", "-e", "--"]).arg(locate_pattern(root));
        *self.sh.at.lock().unwrap() = root.text();
        let Ok(text) = sys::output(&mut c) else { return false };
        self.each_line(root, text.split('\0').filter(|l| !l.is_empty()));
        true
    }

    /// Asks each listed path (below `root`, within the depth) the question of the search.
    fn each_line<'a>(&mut self, root: &Path, lines: impl Iterator<Item = &'a str>) {
        let depth = self.job.q.depth;
        for line in lines {
            if self.stopped() {
                break;
            }
            let p = &raw::path(line);
            let level = p.strip_prefix(root).map_or(0, |r| r.components().count());
            if level == 0 || (depth >= 0 && level as i32 > depth + 1) {
                continue;
            }
            if let Ok(md) = fs::symlink_metadata(p) {
                self.one(p, &md);
            }
        }
    }

    fn go(&mut self, roots: Vec<Hit>, flat: bool) {
        let es = if self.job.q.everything { ops::es_exe() } else { None };
        let loc = if self.job.q.everything && es.is_none() { locate_exe() } else { None };
        for Hit { path: r, far, .. } in roots {
            if let Some(spot) = far {
                self.on_server(spot, flat);
                continue;
            }
            let Ok(md) = fs::metadata(&r) else {
                archive_of(&r).into_iter().for_each(|(zip, inner)| self.in_archive(&zip, &inner, flat));
                continue;
            };
            if flat || !md.is_dir() {
                self.one(&r, &md);
            } else if !es.as_ref().is_some_and(|es| self.everything(es, &r))
                && !loc.as_ref().is_some_and(|p| self.locate(p, &r))
            {
                self.tree(&r);
            }
        }
        if self.job.q.dup && !self.stopped() {
            self.doubles();
        }
    }

    /// Of the collected files those stay that have a twin by the ticked measures, group after group.
    fn doubles(&mut self) {
        let q = self.job.q.clone();
        let fields = if q.dup_fields { prop_list(&q.dup_props) } else { Vec::new() };
        let groups = self.dup_groups(&q, &fields);
        let mut first = true;
        for g in groups.into_iter().filter(|g| g.len() > 1) {
            let parts = if q.dup_content { self.same_content(g) } else { vec![g] };
            for part in parts {
                let mut h = self.sh.hits.lock().unwrap();
                if !std::mem::take(&mut first) {
                    h.push(Hit::default());
                }
                h.extend(part.into_iter().map(Hit::at));
            }
        }
    }

    /// The collected files grouped by their key: name, size and the ticked properties.
    fn dup_groups(&mut self, q: &Query, fields: &[usize]) -> Vec<Vec<PathBuf>> {
        let mut groups: Vec<Vec<PathBuf>> = Vec::new();
        let mut index: HashMap<String, usize> = HashMap::new();
        for (path, size) in std::mem::take(&mut self.cand) {
            let Some(key) = self.dup_key(&path, size, q, fields) else {
                continue;
            };
            let n = *index.entry(key).or_insert_with(|| {
                groups.push(Vec::new());
                groups.len() - 1
            });
            groups[n].push(path);
        }
        groups
    }

    /// None when a property of the file cannot be read.
    fn dup_key(&mut self, path: &Path, size: u64, q: &Query, fields: &[usize]) -> Option<String> {
        let mut key = String::new();
        if q.dup_name {
            key += &path.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
        }
        if q.dup_size || q.dup_content {
            key += &format!("\0{size}");
        }
        if !fields.is_empty() {
            let md = fs::metadata(path).ok()?;
            for i in fields {
                key += &format!("\0{}", props::get(*i, path, &md, &mut self.job.cx).text);
            }
        }
        Some(key)
    }

    /// The same content: the same size (part of the key) and the same check sum. The first block of each
    /// file is summed before the whole file, so files that already differ there are not read to the end.
    fn same_content(&mut self, g: Vec<PathBuf>) -> Vec<Vec<PathBuf>> {
        let (stop, sh) = (self.sh.stop.clone(), self.sh.clone());
        // all files of a group have the same size: up to HEAD_MAX the head is the whole file, so no second pass
        let whole = g.first().and_then(|p| fs::metadata(p).ok()).is_some_and(|m| m.len() <= HEAD_MAX);
        let mut out = Vec::new();
        for part in group_by_sum(g, |p| {
            *sh.at.lock().unwrap() = p.text();
            head_sum(p, &stop)
        }) {
            if whole {
                out.push(part);
            } else if part.len() > 1 {
                out.extend(group_by_sum(part, |p| {
                    *sh.at.lock().unwrap() = p.text();
                    tools::hash_file(p, hash::Algo::Sha256, &stop)
                }));
            }
        }
        out.retain(|v| v.len() > 1);
        out
    }
}

/// The check sum of the first block of a file. Stops at once when the search is cancelled.
fn head_sum(path: &Path, stop: &tools::Stop) -> io::Result<String> {
    use std::io::Read;
    if stop.load(Ordering::Relaxed) {
        return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
    }
    let mut buf = Vec::new();
    fs::File::open(path)?.take(HEAD_MAX).read_to_end(&mut buf)?;
    let mut h = hash::Hasher::new(hash::Algo::Sha256);
    h.update(&buf);
    Ok(h.finish())
}

/// The files in `g` by the check sum `sum` gives them, one group per sum, in order of first appearance.
/// A file whose sum cannot be read is left out.
fn group_by_sum(g: Vec<PathBuf>, sum: impl Fn(&Path) -> io::Result<String>) -> Vec<Vec<PathBuf>> {
    let mut groups: Vec<Vec<PathBuf>> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    for p in g {
        let Ok(s) = sum(&p) else { continue };
        let n = *index.entry(s).or_insert_with(|| {
            groups.push(Vec::new());
            groups.len() - 1
        });
        groups[n].push(p);
    }
    groups
}

/// The searches saved under a name.
pub fn saved(set: &conf::Settings) -> Vec<(String, Query)> {
    set.recs("searches").iter().filter(|r| !r.is_empty()).map(|r| (r[0].clone(), Query::from_rec(r))).collect()
}

/// Saves under `name`; a search of that name is replaced.
fn save(set: &mut conf::Settings, name: &str, q: &Query) {
    let mut all = set.recs("searches");
    let rec = q.rec(name.trim());
    match all.iter().position(|r| r.first().is_some_and(|n| n.eq_ignore_ascii_case(name.trim()))) {
        Some(i) => all[i] = rec,
        None => all.push(rec),
    }
    set.set_recs("searches", &all);
}

/// What a click in the search window asks for once the window is drawn.
#[derive(PartialEq)]
enum Act {
    None,
    Start,
    Cancel,
    View,
    Edit,
    New,
    Goto,
    Feed,
    Tree,
    Drives,
    Load,
    Save,
    Delete,
    /// the chosen hits go to the clipboard, as paths or as names
    CopyPaths,
    CopyNames,
    /// the chosen hits are copied to a folder that is asked for
    CopyTo,
    /// the chosen files on disk are deleted, after the question
    DelHits,
}

/// The search window (Alt+F7).
#[derive(Default)]
pub struct Find {
    pub q: Query,
    pub run: Option<Run>,
    /// what was found so far
    pub list: Vec<Hit>,
    /// 0 = the line with the counts, n = hit n - 1
    pub sel: usize,
    /// the whole result of `run` is in `list`
    pub complete: bool,
    /// files and folders in `list`, and how many of its lines are counted
    counts: (usize, usize, usize),
    tab: usize,
    /// "Suche festlegen": the conditions are only asked for, to be saved under a name
    define: bool,
    /// the result lists before and after the one shown ("<" and ">")
    older: Vec<Vec<Hit>>,
    newer: Vec<Vec<Hit>>,
    /// the next search asks only what is in the list
    pub within: bool,
    /// the marked files and folders of the panel the window was opened on
    marked: Vec<Hit>,
    /// the other search program is installed
    es: bool,
    pick: form::Pick,
    /// "Laufwerke auswählen": drive, its label, ticked
    drives: Option<Vec<(PathBuf, String, bool)>>,
    saved_sel: usize,
    /// the name asked for to save the search under
    naming: Option<String>,
    keep_dirs: bool,
    fresh: bool,
    /// the list scrolls to the chosen line
    jump: bool,
    /// the hits picked with Ctrl or Shift, 1-based like `sel`; the cursor hit counts too
    picks: BTreeSet<usize>,
    /// the folder asked for to copy the chosen hits to
    copy_to: Option<String>,
    /// hits were deleted: those that are gone leave the list
    prune: bool,
}

/// A "+" with the properties to tick; `list` holds their English names with "," between them.
fn prop_menu(ui: &mut egui::Ui, de: bool, list: &mut String, text_only: bool) {
    let r = ui.menu_button("+", |ui| {
        more::framed_boxes(ui);
        egui::ScrollArea::vertical().max_height(300.0).show(ui, |ui| prop_checks(ui, de, list, text_only));
    });
    r.response.tip(tr(de, "Eigenschaften wählen", "Choose properties"));
}

/// One check box per property; the list keeps the ticked ones in their order.
fn prop_checks(ui: &mut egui::Ui, de: bool, list: &mut String, text_only: bool) {
    let mut on = prop_list(list);
    for (i, name) in props::names(de, false) {
        if text_only && props::PROPS[i].kind != props::Kind::Text {
            continue;
        }
        let mut tick = on.contains(&i);
        if ui.checkbox(&mut tick, name).changed() {
            on.retain(|x| *x != i);
            if tick {
                on.push(i);
            }
            *list = on.iter().map(|i| props::PROPS[*i].en).collect::<Vec<_>>().join(",");
        }
    }
}

fn prop_names(de: bool, list: &str) -> String {
    prop_list(list).iter().map(|i| tr(de, props::PROPS[*i].de, props::PROPS[*i].en)).collect::<Vec<_>>().join(", ")
}

/// ">>" beside a date: the days asked for most.
fn day_menu(ui: &mut egui::Ui, de: bool, s: &mut String) {
    let today = chrono::Local::now().date_naive();
    let back = |n: i64| today - chrono::Duration::days(n);
    let days = [
        (tr(de, "Heute", "Today"), today),
        (tr(de, "Gestern", "Yesterday"), back(1)),
        (tr(de, "Vor 7 Tagen", "7 days ago"), back(7)),
        (tr(de, "Monatsanfang", "Start of the month"), today.with_day(1).unwrap_or(today)),
        (tr(de, "Jahresanfang", "Start of the year"), today.with_ordinal(1).unwrap_or(today)),
    ];
    ui.menu_button(">>", |ui| {
        for (label, d) in days {
            if ui.button(label).clicked() {
                *s = d.format("%d.%m.%Y").to_string();
                ui.close();
            }
        }
    });
}

impl Find {
    pub fn new(app: &App) -> Find {
        let (p, at) = (&app.panels[app.active], Place::of(app, app.active));
        Find {
            q: Query { dirs: Place::shown(app, app.active), ..Default::default() },
            marked: match p.server() {
                Some((link, dir)) => p.marked_far().map(|it| far::hit(&link, &dir, it)).collect(),
                None => p.entries.iter().filter(|e| e.selected).map(|e| Hit::at(at.text(&e.name).into())).collect(),
            },
            es: ops::es_exe().is_some() || locate_exe().is_some(),
            fresh: true,
            ..Default::default()
        }
    }

    /// The window that only asks for conditions, to be saved as a selection type.
    pub fn define(q: Query) -> Find {
        Find { q, define: true, fresh: true, ..Default::default() }
    }

    /// The window with the saved search `name` in it.
    pub fn load(app: &App, name: &str) -> Find {
        let mut f = Find::new(app);
        if let Some((_, q)) = saved(&app.set).into_iter().find(|s| s.0.eq_ignore_ascii_case(name.trim())) {
            f.adopt(q);
        }
        f
    }

    /// Takes a saved search; one without folders of its own stays in those of the window.
    fn adopt(&mut self, q: Query) {
        let dirs = std::mem::replace(&mut self.q, q).dirs;
        if self.q.dirs.is_empty() {
            self.q.dirs = dirs;
        }
    }

    fn hit(&self) -> Option<&Hit> {
        self.sel.checked_sub(1).and_then(|i| self.list.get(i)).filter(|h| !h.path.as_os_str().is_empty())
    }

    fn recount(&mut self) {
        for h in &self.list[self.counts.2.min(self.list.len())..] {
            match (h.path.as_os_str().is_empty(), h.is_dir) {
                (true, _) => {}
                (_, true) => self.counts.1 += 1,
                (_, false) => self.counts.0 += 1,
            }
        }
        self.counts.2 = self.list.len();
    }

    /// "<" and ">": the result list before or after the one shown.
    fn turn(&mut self, fwd: bool) {
        let (from, to) = if fwd { (&mut self.newer, &mut self.older) } else { (&mut self.older, &mut self.newer) };
        if let Some(l) = from.pop() {
            to.push(std::mem::replace(&mut self.list, l));
            (self.sel, self.counts) = (0, (0, 0, 0));
            self.picks.clear();
        }
    }

    /// A click on hit `i` (1-based): plain selects it alone, Ctrl toggles it, Shift takes the hits from the cursor to it.
    fn click(&mut self, i: usize, ctrl: bool, shift: bool) {
        if shift {
            let (a, b) = (self.sel.min(i), self.sel.max(i));
            self.picks = (a.max(1)..=b).collect();
        } else if ctrl {
            // the cursor hit is picked too once a second one is added
            if self.picks.is_empty() && self.sel > 0 {
                self.picks.insert(self.sel);
            }
            if !self.picks.remove(&i) {
                self.picks.insert(i);
            }
        } else {
            self.picks.clear();
        }
        self.sel = i;
    }

    /// The hits the actions work on, as indices into `list`: the picked ones, else the cursor hit.
    fn chosen(&self) -> Vec<usize> {
        let picked: Vec<usize> =
            if self.picks.is_empty() { vec![self.sel] } else { self.picks.iter().copied().collect() };
        let mut v: Vec<usize> = picked
            .into_iter()
            .filter(|&k| k > 0 && self.list.get(k - 1).is_some_and(|h| !h.path.as_os_str().is_empty()))
            .map(|k| k - 1)
            .collect();
        v.sort_unstable();
        v.dedup();
        v
    }

    /// The text the clipboard gets for the chosen hits: their paths, or their names.
    fn chosen_text(&self, names: bool) -> String {
        self.chosen()
            .into_iter()
            .map(|k| {
                let p = &self.list[k].path;
                if names {
                    p.file_name().unwrap_or_default().text()
                } else {
                    p.text()
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// The keys of the hits while no text field has the keyboard.
    fn hit_keys(&mut self, ctx: &egui::Context) -> Act {
        let (del, f5, copy, all) = ctx.input(|i| {
            let ctrl = i.modifiers.command || i.modifiers.ctrl;
            (
                i.key_pressed(Key::Delete) || i.key_pressed(Key::F8),
                i.key_pressed(Key::F5),
                ctrl && i.key_pressed(Key::C) || i.events.contains(&egui::Event::Copy),
                ctrl && i.key_pressed(Key::A),
            )
        });
        if all {
            self.picks = (1..=self.list.len()).collect();
        }
        match (del, f5, copy) {
            (true, ..) => Act::DelHits,
            (_, true, _) => Act::CopyTo,
            (.., true) => Act::CopyPaths,
            _ => Act::None,
        }
    }

    fn start(&mut self, app: &mut App) {
        let here = app.panels[app.active].dir.clone();
        let roots = self.roots(app, &here);
        if !self.within && !roots_ok(app, &roots) {
            return;
        }
        match Run::start(&self.q, roots, self.within, app.ftp_kit(1, "")) {
            Ok(run) => self.begin(app, run),
            Err(e) => app.error(e),
        }
    }

    /// The folders to search: the hits found so far, the marked entries, or the typed folders.
    fn roots(&self, app: &App, here: &Path) -> Vec<Hit> {
        if self.within {
            self.list.iter().filter(|h| !h.path.as_os_str().is_empty()).cloned().collect()
        } else if self.q.only_marked && !self.marked.is_empty() {
            self.marked.clone()
        } else {
            let dirs = self.q.dirs.split(';').map(str::trim).filter(|s| !s.is_empty());
            let near = |s: &str| if far::is_address(s) { s.into() } else { here.at(s) };
            dirs.map(|s| far::root(app, s).unwrap_or_else(|| Hit::at(near(s)))).collect()
        }
    }

    /// A search runs: its words and folders are remembered, and the hits so far move to the older lists.
    fn begin(&mut self, app: &mut App, run: Run) {
        form::remember(&mut app.set, "find.pat", &self.q.pat);
        form::remember(&mut app.set, "find.dirs", &self.q.dirs);
        if self.q.text_on {
            form::remember(&mut app.set, "find.text", &self.q.text);
        }
        app.save_conf();
        let old = std::mem::take(&mut self.list);
        if !old.is_empty() {
            self.older.push(old);
            if self.older.len() > LISTS {
                self.older.remove(0);
            }
        }
        self.newer.clear();
        self.picks.clear();
        (self.run, self.sel, self.counts, self.complete) = (Some(run), 0, (0, 0, 0), false);
    }

    /// F3: the viewer over all files found, opened at the chosen one.
    fn view(&self, app: &mut App) {
        if let Some(spot) = self.hit().and_then(|h| h.far.clone()) {
            return far::view(app, spot);
        }
        let files: Vec<(usize, viewer::Src)> = (1..)
            .zip(&self.list)
            .filter(|(_, h)| !h.is_dir && h.far.is_none() && !h.path.as_os_str().is_empty())
            .map(|(i, h)| match &h.arch {
                Some((z, inner)) => (i, viewer::Src::Zip(z.clone(), inner.clone())),
                None => (i, viewer::Src::File(h.path.clone())),
            })
            .collect();
        let at = match files.iter().position(|f| f.0 == self.sel) {
            Some(at) => at,
            None if self.sel == 0 && !files.is_empty() => 0,
            None => return,
        };
        match viewer::Viewer::open(&app.set, files.into_iter().map(|f| f.1).collect(), at) {
            Ok(v) => app.view_show(v),
            Err(e) => app.error(e),
        }
    }

    /// "gehe zu": the panel shows the folder of the chosen hit, the cursor on it.
    fn goto(&self, app: &mut App) -> bool {
        let Some(h) = self.hit() else { return false };
        let a = app.active;
        if let Some((link, dir, it)) = &h.far {
            app.ftp_show(a, link.clone(), dir, Some(it.name.clone()));
            return true;
        }
        match &h.arch {
            Some((z, inner)) => {
                let (pre, leaf) = match inner.rsplit_once('/') {
                    Some((p, l)) => (format!("{p}/"), l.to_string()),
                    None => (String::new(), inner.clone()),
                };
                let (z, dir) = (z.clone(), z.parent().unwrap_or(z).to_path_buf());
                app.arc_then(z.clone(), move |app: &mut App| app.goto(a, dir, Some((z, pre)), Some(&leaf)));
            }
            None => {
                let name = h.path.file_name().unwrap_or_default().text();
                app.goto(a, h.path.parent().unwrap_or(&h.path).to_path_buf(), None, Some(&name));
            }
        }
        true
    }

    fn general(&mut self, ui: &mut egui::Ui, de: bool, hist: &[Vec<String>; 3], enter: bool, act: &mut Act) {
        self.general_top(ui, de, hist, enter, act);
        self.general_flags(ui, de);
        ui.separator();
        self.general_text(ui, de, hist, enter, act);
    }

    fn general_top(&mut self, ui: &mut egui::Ui, de: bool, hist: &[Vec<String>; 3], enter: bool, act: &mut Act) {
        let q = &mut self.q;
        egui::Grid::new("find_top").num_columns(2).show(ui, |ui| {
            ui.label(tr(de, "Suchen nach:", "Search for:"));
            let te = form::field(ui, "find_pat", tr(de, "Suchen nach", "Search for"), &mut q.pat, &hist[0], 380.0);
            if std::mem::take(&mut self.fresh) {
                te.request_focus();
            }
            if te.lost_focus() && enter {
                *act = Act::Start;
            }
            ui.end_row();
            ui.label(tr(de, "Suchen in:", "Search in:"));
            dirs_row(ui, de, &mut q.dirs, self.define, &hist[1], enter, act);
            ui.end_row();
        });
    }

    fn general_flags(&mut self, ui: &mut egui::Ui, de: bool) {
        let q = &mut self.q;
        ui.horizontal(|ui| {
            ui.checkbox(&mut q.regex, "RegEx");
            ui.add_space(step::XL);
            let marked = egui::Checkbox::new(&mut q.only_marked, tr(de, "Nur im Markierten", "Only in what is marked"));
            ui.add_enabled(!self.marked.is_empty(), marked);
        });
        ui.horizontal(|ui| {
            ui.add_enabled(self.es, egui::Checkbox::new(&mut q.everything, ops::FAST));
            ui.checkbox(&mut q.archives, tr(de, "Auch in Archiven", "In archives too"));
        });
        ui.horizontal(|ui| {
            // look: below the fields of the rows above
            ui.add_space(84.0);
            ui.label(tr(de, "Unterordner:", "Subfolders:"));
            let levels = tr(de, "Ebene(n)", "level(s)");
            let items: Vec<String> =
                [tr(de, "alle Ebenen", "all levels").to_string(), tr(de, "keine", "none").to_string()]
                    .into_iter()
                    .chain((1..100).map(|n| format!("{n} {levels}")))
                    .collect();
            let mut i = (q.depth + 1).clamp(0, 100) as usize;
            if form::combo(ui, "find_depth", &mut i, &items.iter().map(String::as_str).collect::<Vec<_>>(), 170.0) {
                q.depth = i as i32 - 1;
            }
        });
    }

    fn general_text(&mut self, ui: &mut egui::Ui, de: bool, hist: &[Vec<String>; 3], enter: bool, act: &mut Act) {
        let q = &mut self.q;
        ui.horizontal(|ui| {
            ui.checkbox(&mut q.text_on, tr(de, "Text suchen:", "Find text:"));
            ui.add_enabled_ui(q.text_on, |ui| {
                if form::field(ui, "find_text", tr(de, "Text suchen", "Find text"), &mut q.text, &hist[2], 366.0)
                    .lost_focus()
                    && enter
                {
                    *act = Act::Start;
                }
            });
        });
        if q.text_on && q.dirs.split(';').any(far::is_address) {
            ui.label(tr(
                de,
                "Auf einem Server wird dafür jede Datei, zu der alles andere passt, heruntergeladen.",
                "On a server every file that fits otherwise is downloaded for this.",
            ));
        }
        ui.add_enabled_ui(q.text_on, |ui| {
            ui.columns(2, |c| {
                c[0].checkbox(&mut q.words, tr(de, "Als ganzes Wort", "As a whole word"));
                c[0].checkbox(&mut q.case, tr(de, "Groß und klein unterscheiden", "Tell capitals from small letters"));
                c[0].checkbox(&mut q.text_regex, tr(de, "Regulärer Ausdruck", "Regular expression"));
                c[0].checkbox(&mut q.hex, "Hex");
                c[0].checkbox(&mut q.not, tr(de, "Dateien ohne diesen Text", "Files without this text"));
                c[1].checkbox(&mut q.enc[0], tr(de, "Windows (ANSI)", "Windows (ANSI)"));
                c[1].checkbox(&mut q.enc[1], tr(de, "DOS (OEM)", "DOS (OEM)"));
                c[1].checkbox(&mut q.enc[2], "Unicode UTF16");
                c[1].checkbox(&mut q.enc[3], "UTF8");
                c[1].checkbox(&mut q.enc[4], tr(de, "Office-Dokumente und E-Books", "Office documents and e-books"));
                c[1].horizontal(|ui| {
                    prop_menu(ui, de, &mut q.text_props, true);
                    ui.checkbox(&mut q.enc[5], "Plugins:");
                    ui.add(egui::Label::new(prop_names(de, &q.text_props)).truncate());
                });
            });
        });
    }

    fn advanced(&mut self, ui: &mut egui::Ui, de: bool) {
        self.advanced_grid(ui, de);
        ui.separator();
        self.advanced_attrs(ui, de);
        ui.separator();
        self.advanced_dups(ui, de);
    }

    fn advanced_grid(&mut self, ui: &mut egui::Ui, de: bool) {
        let q = &mut self.q;
        let units = if de {
            ["Minute(n)", "Stunde(n)", "Tag(e)", "Woche(n)", "Monat(e)", "Jahr(e)"]
        } else {
            ["minute(s)", "hour(s)", "day(s)", "week(s)", "month(s)", "year(s)"]
        };
        egui::Grid::new("find_adv").num_columns(2).show(ui, |ui| {
            if ui.checkbox(&mut q.date_on, tr(de, "Geändert von – bis:", "Changed from – to:")).changed()
                && q.date_on
                && q.to.is_empty()
            {
                q.to = chrono::Local::now().format("%d.%m.%Y").to_string();
            }
            ui.add_enabled_ui(q.date_on, |ui| {
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut q.from).id_salt("find_from").desired_width(110.0)).tip(tr(
                        de,
                        "von (TT.MM.JJJJ)",
                        "from (DD.MM.YYYY)",
                    ));
                    day_menu(ui, de, &mut q.from);
                    ui.label(tr(de, "und", "and"));
                    ui.add(egui::TextEdit::singleline(&mut q.to).id_salt("find_to").desired_width(110.0)).tip(tr(
                        de,
                        "bis (TT.MM.JJJJ)",
                        "to (DD.MM.YYYY)",
                    ));
                    day_menu(ui, de, &mut q.to);
                });
            });
            ui.end_row();
            let ages = [
                (
                    &mut q.newer_on,
                    &mut q.newer,
                    &mut q.newer_unit,
                    tr(de, "Höchstens so alt:", "At most this old:"),
                    "find_newer",
                ),
                (&mut q.older_on, &mut q.older, &mut q.older_unit, tr(de, "Älter als:", "Older than:"), "find_older"),
            ];
            for (on, n, unit, label, id) in ages {
                ui.checkbox(on, label);
                ui.add_enabled_ui(*on, |ui| {
                    ui.horizontal(|ui| {
                        form::number(ui, n, 0, 99_999, 110.0);
                        form::combo(ui, id, unit, &units, 110.0);
                    });
                });
                ui.end_row();
            }
            ui.checkbox(&mut q.size_on, tr(de, "Dateigröße:", "File size:"));
            ui.add_enabled_ui(q.size_on, |ui| {
                ui.horizontal(|ui| {
                    form::combo(ui, "find_size_op", &mut q.size_op, &["=", ">", "<"], 44.0);
                    form::number(ui, &mut q.size, 0, u64::MAX >> 31, 110.0);
                    form::combo(
                        ui,
                        "find_size_unit",
                        &mut q.size_unit,
                        &["bytes", "kbytes", "Mbytes", "Gbytes"],
                        110.0,
                    );
                });
            });
            ui.end_row();
        });
    }

    fn advanced_attrs(&mut self, ui: &mut egui::Ui, de: bool) {
        let q = &mut self.q;
        ui.horizontal_top(|ui| {
            ui.checkbox(&mut q.attr_on, tr(de, "Attribute:", "Attributes:"));
            ui.add_enabled_ui(q.attr_on, |ui| {
                egui::Grid::new("find_attrs").show(ui, |ui| {
                    // the order of the boxes on screen
                    for row in [&[0, 2, 4, 6][..], &[1, 3, 5]] {
                        for i in row {
                            form::tri(ui, &mut q.attrs[*i], tr(de, ATTRS[*i].0, ATTRS[*i].1));
                        }
                        ui.end_row();
                    }
                });
            });
        });
    }

    fn advanced_dups(&mut self, ui: &mut egui::Ui, de: bool) {
        let q = &mut self.q;
        ui.checkbox(&mut q.dup, tr(de, "Doppelte Dateien finden", "Find files that exist twice"));
        ui.add_enabled_ui(q.dup, |ui| {
            ui.horizontal(|ui| {
                ui.add_space(step::XL);
                ui.checkbox(&mut q.dup_name, tr(de, "gleicher Name", "same name"));
                ui.checkbox(&mut q.dup_size, tr(de, "gleiche Größe", "same size"));
                ui.checkbox(&mut q.dup_content, tr(de, "mit demselben Inhalt", "with the same content"));
            });
            ui.horizontal(|ui| {
                ui.add_space(step::XL);
                ui.checkbox(&mut q.dup_fields, tr(de, "mit derselben Angabe:", "with the same detail:"));
                ui.add_enabled_ui(q.dup_fields, |ui| {
                    prop_menu(ui, de, &mut q.dup_props, false);
                    ui.add(egui::Label::new(prop_names(de, &q.dup_props)).truncate());
                });
            });
        });
    }

    fn rules(&mut self, ui: &mut egui::Ui, de: bool) {
        let q = &mut self.q;
        ui.horizontal(|ui| {
            ui.checkbox(&mut q.rules_on, tr(de, "Nach Angaben suchen", "Search by details"));
            ui.add_space(step::L);
            ui.label(tr(de, "Kombinieren mit:", "Combine with:"));
            ui.radio_value(&mut q.any, false, tr(de, "alle müssen zutreffen", "all must hold"));
            ui.radio_value(&mut q.any, true, tr(de, "eine genügt", "one is enough"));
        });
        ui.separator();
        self.rule_grid(ui, de);
        self.rule_buttons(ui, de);
    }

    fn rule_grid(&mut self, ui: &mut egui::Ui, de: bool) {
        let q = &mut self.q;
        // the window always has a first rule to fill in
        if q.rules.is_empty() {
            q.rules.push((0, 0, String::new()));
        }
        let names: Vec<&str> = props::names(de, false).into_iter().map(|n| n.1).collect();
        egui::ScrollArea::vertical().max_height(150.0).show(ui, |ui| {
            egui::Grid::new("find_rules").num_columns(4).show(ui, |ui| {
                for head in [
                    tr(de, "Plugin:", "Plugin:"),
                    tr(de, "Eigenschaft:", "Property:"),
                    "OP:",
                    tr(de, "Wert:", "Value:"),
                ] {
                    ui.label(head);
                }
                ui.end_row();
                for (n, (prop, op, want)) in q.rules.iter_mut().enumerate() {
                    form::combo(ui, &format!("find_rule_src{n}"), &mut 0, &[props::SOURCE], 56.0);
                    if form::combo(ui, &format!("find_rule_prop{n}"), prop, &names, 130.0) {
                        *op = 0;
                    }
                    form::combo(ui, &format!("find_rule_op{n}"), op, props::ops(props::PROPS[*prop].kind, de), 104.0);
                    ui.add(egui::TextEdit::singleline(want).id_salt(("find_rule_val", n)).desired_width(130.0));
                    ui.end_row();
                }
            });
        });
    }

    fn rule_buttons(&mut self, ui: &mut egui::Ui, de: bool) {
        let q = &mut self.q;
        ui.horizontal(|ui| {
            if ui.button(tr(de, "Mehr Regeln", "More rules")).clicked() {
                q.rules.push((0, 0, String::new()));
            }
            if ui.button(tr(de, "Weniger Regeln", "Fewer rules")).clicked() && q.rules.len() > 1 {
                q.rules.pop();
            }
        });
    }

    fn saves(&mut self, ui: &mut egui::Ui, de: bool, names: &[String], act: &mut Act) {
        ui.label(tr(de, "Gespeicherte Suchparameter:", "Saved search parameters:"));
        ui.horizontal_top(|ui| {
            more::sheet(ui, |ui| self.saves_list(ui, names, act));
            ui.vertical(|ui| self.saves_buttons(ui, de, names.len(), act));
        });
    }

    fn saves_list(&mut self, ui: &mut egui::Ui, names: &[String], act: &mut Act) {
        egui::ScrollArea::vertical().id_salt("find_saves").max_height(150.0).auto_shrink(false).max_width(340.0).show(
            ui,
            |ui| {
                for (i, name) in names.iter().enumerate() {
                    let r = ui.selectable_label(self.saved_sel == i, name);
                    if r.clicked() || r.double_clicked() {
                        self.saved_sel = i;
                    }
                    if r.double_clicked() {
                        *act = Act::Load;
                    }
                }
            },
        );
    }

    fn saves_buttons(&self, ui: &mut egui::Ui, de: bool, count: usize, act: &mut Act) {
        let some = self.saved_sel < count;
        if ui.add_enabled(some, egui::Button::new(tr(de, "Laden", "Load"))).clicked() {
            *act = Act::Load;
        }
        if more::push(ui, tr(de, "Speichern", "Save")) {
            *act = Act::Save;
        }
        if more::push_if(ui, some, tr(de, "Löschen", "Delete")) {
            *act = Act::Delete;
        }
    }

    fn results(&mut self, ui: &mut egui::Ui, de: bool, running: bool, counts: &str, foot: &str, act: &mut Act) {
        self.results_nav(ui, de, running);
        self.hit_list(ui, de, counts, act);
        self.results_buttons(ui, de, act);
        ui.add(egui::Label::new(foot).truncate());
    }

    fn results_nav(&mut self, ui: &mut egui::Ui, de: bool, running: bool) {
        ui.horizontal(|ui| {
            ui.label(tr(de, "Suchergebnisse:", "Search results:"));
            // look: away from the text, the buttons belong to the list
            ui.add_space(120.0);
            let old = ui.add_enabled(!running && !self.older.is_empty(), egui::Button::new("<")).tip(tr(
                de,
                "Vorherige Ergebnisliste",
                "Previous result list",
            ));
            let new = ui.add_enabled(!running && !self.newer.is_empty(), egui::Button::new(">")).tip(tr(
                de,
                "Nächste Ergebnisliste",
                "Next result list",
            ));
            if old.clicked() || new.clicked() {
                self.turn(new.clicked());
            }
            ui.checkbox(&mut self.within, tr(de, "F2 Nur in den Treffern suchen", "F2 Search in the finds only"));
        });
    }

    /// One hit: a click marks or chooses it, a double click goes there.
    fn hit_row(&mut self, ui: &mut egui::Ui, i: usize, text: String, de: bool, act: &mut Act) {
        let r = ui.selectable_label(self.sel == i || self.picks.contains(&i), text);
        let m = ui.input(|x| x.modifiers);
        if r.clicked() {
            self.click(i, m.ctrl || m.command, m.shift);
        } else if r.secondary_clicked() && !self.picks.contains(&i) {
            self.click(i, false, false);
        }
        if r.double_clicked() {
            self.sel = i;
            *act = Act::Goto;
        }
        r.context_menu(|ui| hit_menu(ui, de, act));
    }

    fn hit_list(&mut self, ui: &mut egui::Ui, de: bool, counts: &str, act: &mut Act) {
        let mut area = egui::ScrollArea::vertical().id_salt("find_hits").max_height(230.0).auto_shrink(false);
        more::sheet(ui, |ui| {
            let row = ui.spacing().interact_size.y;
            if std::mem::take(&mut self.jump) {
                area = area.vertical_scroll_offset((self.sel as f32 * row - 100.0).max(0.0));
            }
            area.show_rows(ui, row, self.list.len() + 1, |ui, range| {
                for i in range {
                    let Some(text) = self.hit_text(i, counts) else {
                        // the gap between two groups of doubles
                        ui.allocate_space(vec2(1.0, row));
                        continue;
                    };
                    self.hit_row(ui, i, text, de, act);
                }
            });
        });
    }

    fn results_buttons(&mut self, ui: &mut egui::Ui, de: bool, act: &mut Act) {
        let row = ui.spacing().interact_size.y;
        ui.horizontal(|ui| {
            let buttons = [
                (tr(de, "F3 Anzeigen", "F3 View"), Act::View),
                (tr(de, "F4 Bearbeiten", "F4 Edit"), Act::Edit),
                (tr(de, "neue Suche", "New search"), Act::New),
                (tr(de, "gehe zu", "Go to file"), Act::Goto),
                (tr(de, "anwenden", "Feed to listbox"), Act::Feed),
            ];
            for (label, a) in buttons {
                if ui.add_sized([104.0, row], egui::Button::new(label)).clicked() {
                    *act = a;
                }
            }
        });
    }
}

/// The index search program of Linux (plocate, or locate), where one is installed.
fn locate_exe() -> Option<PathBuf> {
    if cfg!(windows) {
        return None;
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    for name in ["plocate", "locate"] {
        if let Some(p) = std::env::split_paths(&path).map(|d| d.join(name)).find(|p| p.is_file()) {
            return Some(p);
        }
    }
    None
}

/// The pattern of the names below `root`: its path with every sign meant as itself, a slash, and anything.
fn locate_pattern(root: &Path) -> String {
    let mut p = String::new();
    for c in root.to_string_lossy().trim_end_matches('/').chars() {
        if matches!(c, '*' | '?' | '[' | ']' | '\\') {
            p.push('\\');
        }
        p.push(c);
    }
    p + "/*"
}

/// The archive a folder to search in lies in, and the folder in there.
fn archive_of(p: &Path) -> Option<(PathBuf, String)> {
    place::in_archive(p, |n| pack::kind(n).is_some())
}

/// The menu of a hit: the actions on the chosen hits.
fn hit_menu(ui: &mut egui::Ui, de: bool, act: &mut Act) {
    let items = [
        (Act::View, tr(de, "Anzeigen (F3)", "View (F3)")),
        (Act::Edit, tr(de, "Bearbeiten (F4)", "Edit (F4)")),
        (Act::Goto, tr(de, "Gehe zu", "Go to file")),
        (Act::CopyTo, tr(de, "Kopieren nach ... (F5)", "Copy to ... (F5)")),
        (Act::CopyPaths, tr(de, "Pfade kopieren (Strg+C)", "Copy paths (Ctrl+C)")),
        (Act::CopyNames, tr(de, "Namen kopieren", "Copy names")),
        (Act::DelHits, tr(de, "Löschen (Entf)", "Delete (Del)")),
    ];
    for (a, label) in items {
        if ui.button(label).clicked() {
            *act = a;
            ui.close();
        }
    }
}

/// Runs `then` with the paths of the hits. Files that lie in archives or on a server are copied to a folder of their
/// own first, which stays until the program ends; folders there are left out.
fn with_files(app: &mut App, hits: Vec<Hit>, then: impl FnOnce(&mut App, Vec<PathBuf>) + Send + 'static) {
    let mut packed: Vec<(Place, Vec<String>)> = Vec::new();
    let mut paths = Vec::new();
    for h in hits {
        let (place, name) = match (h.arch, h.far) {
            (None, None) => {
                paths.push(h.path);
                continue;
            }
            _ if h.is_dir => continue,
            (Some((zip, inner)), _) => (Place::Arc(zip, String::new()), inner),
            (_, Some((link, dir, it))) => (Place::Ftp(link, dir), it.name),
        };
        match packed.iter_mut().find(|p| p.0 == place) {
            Some(p) => p.1.push(name),
            None => packed.push((place, vec![name])),
        }
    }
    if packed.is_empty() {
        return then(app, paths);
    }
    let places: Vec<Place> = packed.iter().map(|p| p.0.clone()).collect();
    let title = match places.iter().any(|p| matches!(p, Place::Arc(..))) {
        true => tr(app.de, "Entpacken", "Unpack"),
        false => tr(app.de, "Herunterladen", "Download"),
    };
    let unpack = move |desk: &mut place::Desk| -> io::Result<_> {
        let dir = crate::ftptemp::private_dir("twin-panel-", None)?;
        for (n, (place, names)) in packed.iter().enumerate() {
            // two archives can have the same name, and two folders files of the same name
            let mut to = dir.path().join((n + 1).to_string());
            if let Place::Arc(zip, _) = place {
                to.push(zip.file_stem().unwrap_or_default());
            }
            let names: Vec<&str> = names.iter().map(String::as_str).collect();
            place.local(&names, &to, desk)?;
            paths.extend(names.iter().map(|n| place::at(&to, n)));
        }
        Ok((dir, paths))
    };
    app.with_places(&places, move |app: &mut App| {
        app.at_desk(title, unpack, move |app, res| match res {
            Ok((dir, paths)) => {
                app.x.unpacked.push(dir);
                then(app, paths);
            }
            Err(e) => app.show_job_errors(&[e.to_string()], vec![]),
        });
    });
}

/// The files with their place in `dir`; hits of the same name from several folders are numbered.
fn free_names(paths: Vec<PathBuf>, dir: &Path) -> Vec<(PathBuf, PathBuf)> {
    let mut used = BTreeSet::new();
    let mut out = Vec::new();
    for p in paths {
        let name = p.file_name().unwrap_or_default().text();
        let (stem, ext) = mech::split_name(&name);
        let ext = if ext.is_empty() { String::new() } else { format!(".{ext}") };
        let mut to = name.clone();
        let mut n = 1;
        while !used.insert(to.to_lowercase()) {
            n += 1;
            to = format!("{stem} ({n}){ext}");
        }
        out.push((p, dir.at(to)));
    }
    out
}

/// The folders of a search exist and are named; otherwise the error names the first one missing.
fn roots_ok(app: &mut App, roots: &[Hit]) -> bool {
    let de = app.de;
    let typed = |r: &&Hit| r.far.is_none() && far::is_address(&r.path.to_string_lossy());
    if let Some(r) = roots.iter().find(typed) {
        let text = tr(de, "Mit diesem Server besteht keine Verbindung.", "There is no connection to this server.");
        app.error(format!("{}\n{text}", r.path.display()));
        return false;
    }
    let missing = |r: &&PathBuf| !r.exists() && archive_of(r).is_none();
    if let Some(gone) = roots.iter().filter(|r| r.far.is_none()).map(|r| &r.path).find(missing) {
        app.error(format!("{}\n{}", gone.display(), tr(de, "Verzeichnis nicht gefunden.", "Directory not found.")));
        return false;
    }
    if roots.is_empty() {
        app.error(tr(de, "Bitte angeben, wo gesucht werden soll.", "Please say where to search."));
        return false;
    }
    true
}

/// One check box per drive, with its label.
fn drive_checks(ui: &mut egui::Ui, list: &mut [(PathBuf, String, bool)]) {
    for (d, label, on) in list.iter_mut() {
        ui.checkbox(on, format!("{} {label}", d.display()));
    }
}

/// "eingebaute Platten" ticks the fixed drives; OK and Cancel are answered here.
fn drive_buttons(ui: &mut egui::Ui, de: bool, list: &mut [(PathBuf, String, bool)], ok: &mut bool, cancel: &mut bool) {
    if ui.button(tr(de, "eingebaute Platten", "built-in disks")).clicked() {
        for (d, _, on) in list.iter_mut() {
            *on = sys::fixed(d);
        }
    }
    *ok = more::push(ui, "OK");
    *cancel = more::push(ui, tr(de, "Abbrechen", "Cancel"));
}

/// The folder field of the search with its tree and drives buttons.
fn dirs_row(ui: &mut egui::Ui, de: bool, dirs: &mut String, locked: bool, hist: &[String], enter: bool, act: &mut Act) {
    ui.add_enabled_ui(!locked, |ui| {
        ui.horizontal(|ui| {
            if form::field(ui, "find_dirs", tr(de, "Suchen in", "Search in"), dirs, hist, 262.0).lost_focus() && enter {
                *act = Act::Start;
            }
            if ui.button(">>").tip(tr(de, "Verzeichnisbaum", "Folder tree")).clicked() {
                *act = Act::Tree;
            }
            if ui.button(tr(de, "Laufwerke", "Drives")).clicked() {
                *act = Act::Drives;
            }
        });
    });
}

/// What the search window draws this time; the parts of it borrow the values of `show`.
struct View<'a> {
    de: bool,
    running: bool,
    /// Enter answers the search window itself (no window above it is open)
    enter: bool,
    hist: &'a [Vec<String>; 3],
    names: &'a [String],
    counts: &'a str,
    foot: &'a str,
}

impl Find {
    /// The tabs with their part, the buttons beside them, and the results under both.
    fn body(&mut self, ui: &mut egui::Ui, v: &View, act: &mut Act) {
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(478.0);
                let tabs = [
                    tr(v.de, "Allgemeines", "General"),
                    tr(v.de, "Erweitert", "Advanced"),
                    "Plugins",
                    tr(v.de, "Laden/Speichern", "Load/Save"),
                ];
                form::tabs(ui, &mut self.tab, &tabs);
                ui.add_enabled_ui(!v.running, |ui| match self.tab {
                    0 => self.general(ui, v.de, v.hist, v.enter, act),
                    1 => self.advanced(ui, v.de),
                    2 => self.rules(ui, v.de),
                    _ => self.saves(ui, v.de, v.names, act),
                });
            });
            ui.vertical(|ui| self.start_buttons(ui, v, act));
        });
        if self.run.is_some() {
            self.results(ui, v.de, v.running, v.counts, v.foot, act);
        }
    }

    /// The start or save button, and Cancel.
    fn start_buttons(&self, ui: &mut egui::Ui, v: &View, act: &mut Act) {
        let h = ui.spacing().interact_size.y;
        let first = if self.define {
            (tr(v.de, "Speichern", "Save"), Act::Save)
        } else {
            (tr(v.de, "Suche starten", "Start search"), Act::Start)
        };
        if ui.add_enabled(!v.running, egui::Button::new(first.0).min_size(vec2(96.0, h))).clicked() {
            *act = first.1;
        }
        if ui.add_sized([96.0, h], egui::Button::new(tr(v.de, "Abbrechen", "Cancel"))).clicked() {
            *act = Act::Cancel;
        }
    }

    /// The results that the search has found so far; the window is repainted while it runs.
    fn poll_results(&mut self, ctx: &egui::Context) {
        if let (Some(r), false) = (&self.run, self.complete) {
            // first whether it is done, then what it found: nothing found in between gets lost
            let done = r.done();
            r.fetch(&mut self.list);
            self.complete = done;
            // often enough to see it grow; at the full frame rate the window would take a processor for itself
            ctx.request_repaint_after(Duration::from_millis(100));
        }
    }

    /// What Enter, the close button or the define mode ask for when no button was pressed.
    fn final_act(&self, mut act: Act, closed: bool, own_enter: bool, free: bool, sub: bool) -> Act {
        // Enter with no field in use: to the chosen hit, or the search starts
        if own_enter && free && act == Act::None {
            act = if self.hit().is_some() { Act::Goto } else { Act::Start };
        }
        if closed && !sub {
            act = Act::Cancel;
        }
        if self.define && act == Act::Start {
            act = Act::Save;
        }
        act
    }

    /// F2, F3, F4 and the arrow keys while the results are there.
    fn nav_keys(&mut self, ctx: &egui::Context, free: bool, act: &mut Act) {
        let (f2, f3, f4, step) = ctx.input(|i| {
            let n = self.list.len() as i64 + 1;
            let keys = [
                (Key::ArrowUp, -1),
                (Key::ArrowDown, 1),
                (Key::PageUp, -12),
                (Key::PageDown, 12),
                (Key::Home, -n),
                (Key::End, n),
            ];
            (
                i.key_pressed(Key::F2),
                i.key_pressed(Key::F3),
                i.key_pressed(Key::F4),
                keys.iter().filter(|k| i.key_pressed(k.0)).map(|k| k.1).sum::<i64>(),
            )
        });
        self.within ^= f2;
        if f3 {
            *act = Act::View;
        } else if f4 {
            *act = Act::Edit;
        }
        if free && step != 0 {
            let to = (self.sel as i64 + step).clamp(0, self.list.len() as i64) as usize;
            if ctx.input(|i| i.modifiers.shift) && to > 0 {
                // the picked hits grow or shrink with the cursor
                let (from, last) = (self.picks.first().copied(), self.picks.last().copied());
                let start = if last == Some(self.sel) { from } else { last }.unwrap_or(self.sel).max(1);
                self.picks = (start.min(to)..=start.max(to)).collect();
            } else {
                self.picks.clear();
            }
            self.sel = to;
            self.jump = true;
        }
    }

    /// Does what the clicked or pressed action asks; true when the search window is to close.
    fn apply(&mut self, app: &mut App, act: Act, running: bool, names: &[String]) -> bool {
        match act {
            Act::None => {}
            Act::Start if running => {}
            Act::Start => self.start(app),
            Act::Cancel => match &self.run {
                // a search at work is stopped first
                Some(r) if running => r.stop(),
                _ => return true,
            },
            Act::View => self.view(app),
            Act::Edit => self.edit(app),
            Act::New => self.reset(),
            Act::Goto => return self.goto(app),
            Act::Feed => return self.feed_hits(app),
            Act::Tree => {
                let at = raw::path(self.q.dirs.split(';').next().unwrap_or("").trim());
                self.pick.open(app, &at);
            }
            // while a search runs its list only grows
            Act::DelHits if running => {}
            Act::DelHits => self.delete_chosen(app),
            Act::CopyTo => {
                let other = &app.panels[1 - app.active];
                let plain = other.zip.is_none() && other.remote.is_none();
                let to = if plain { other.dir.text() } else { String::new() };
                self.copy_to = (!self.chosen().is_empty()).then_some(to);
            }
            Act::CopyPaths | Act::CopyNames => {}
            Act::Drives => self.open_drives(),
            Act::Load => {
                if let Some((_, q)) = saved(&app.set).into_iter().nth(self.saved_sel) {
                    self.adopt(q);
                    self.tab = 0;
                }
            }
            Act::Save => self.naming = Some(names.get(self.saved_sel).cloned().unwrap_or_default()),
            Act::Delete => self.delete_saved(app),
        }
        false
    }

    fn edit(&self, app: &mut App) {
        let Some(h) = self.hit().filter(|h| !h.is_dir).cloned() else { return };
        if let Some((link, dir, it)) = h.far {
            return app.ftp_edit(link, &dir, it);
        }
        let packed = h.arch.is_some();
        with_files(app, vec![h], move |app, paths| {
            for p in paths {
                if let Err(e) = fsops::edit(&p, &app.opts.editor) {
                    app.show_job_errors(&[e.to_string()], vec![]);
                } else if packed {
                    let text = tr(
                        app.de,
                        "Die Datei liegt in einem Archiv: Der Editor zeigt eine Kopie. Änderungen kommen nicht in das Archiv.",
                        "The file is in an archive: the editor shows a copy. Changes do not go into the archive.",
                    );
                    app.over_tool(Dlg::Info { title: "ZIP".into(), text: text.into() });
                }
            }
        });
    }

    /// "neue Suche": the fields start empty again; the marked files and the engine stay.
    fn reset(&mut self) {
        let (q, marked, es) = (std::mem::take(&mut self.q), std::mem::take(&mut self.marked), self.es);
        *self = Find { q, marked, es, fresh: true, ..Default::default() };
    }

    /// The chosen files on disk go to the question whether to delete them. The window waits behind it.
    fn delete_chosen(&mut self, app: &mut App) {
        let hits: Vec<&Hit> = self.chosen().into_iter().map(|k| &self.list[k]).collect();
        if hits.iter().any(|h| h.far.is_some()) {
            let text = tr(
                app.de,
                "Was auf einem Server liegt, bitte dort im Dateifenster löschen (\"gehe zu\").",
                "Please delete what is on a server there in the panel (\"Go to file\").",
            );
            return app.info("FTP", text);
        }
        let paths: Vec<PathBuf> = hits.into_iter().filter(|h| h.on_disk()).map(|h| h.path.clone()).collect();
        if !paths.is_empty() {
            self.prune = true;
            copydlg::open_delete(app, paths, app.opts.trash);
        }
    }

    /// After a deletion: hits that are no longer there leave the list.
    fn drop_gone(&mut self) {
        let there = |h: &Hit| !h.on_disk() || h.path.symlink_metadata().is_ok();
        let old = self.list.len();
        self.list.retain(there);
        if self.list.len() < old {
            self.picks.clear();
            (self.sel, self.counts) = (self.sel.min(self.list.len()), (0, 0, 0));
        }
    }

    /// The window that asks where the chosen hits are copied to.
    fn copy_window(&mut self, app: &mut App, ctx: &egui::Context, enter: bool) {
        let de = app.de;
        let Some(mut to) = self.copy_to.take() else { return };
        let (mut ok, mut cancel) = (enter, false);
        let shut = form::window(ctx, "find_copy", tr(de, "Kopieren", "Copy"), 380.0, |ui| {
            ui.label(format!(
                "{} {}",
                self.chosen().len(),
                tr(de, "Treffer kopieren in den Ordner:", "finds to the folder:")
            ));
            ui.add(egui::TextEdit::singleline(&mut to).desired_width(f32::INFINITY));
            more::buttons(ui, |ui| {
                ok |= more::push(ui, "OK");
                cancel = more::push(ui, tr(de, "Abbrechen", "Cancel"));
            });
        });
        if !ok {
            self.copy_to = (!shut && !cancel).then_some(to);
            return;
        }
        let dir = raw::path(to.trim());
        let hits: Vec<Hit> = self.chosen().into_iter().map(|k| self.list[k].clone()).collect();
        if !dir.is_dir() || hits.iter().any(|h| h.is_dir && dir.starts_with(&h.path)) {
            app.error(format!("{}\n{}", dir.display(), tr(de, "Dorthin geht es nicht.", "This is no place for them.")));
            return;
        }
        if hits.iter().any(|h| h.is_dir && h.far.is_some()) {
            let text = tr(
                de,
                "Ordner auf einem Server bitte dort im Dateifenster kopieren (\"gehe zu\").",
                "Please copy folders on a server there in the panel (\"Go to file\").",
            );
            return app.info("FTP", text);
        }
        with_files(app, hits, move |app, paths| {
            let items = free_names(paths, &dir);
            app.start(fsops::Job::copy(tr(app.de, "Kopieren", "Copy"), items, false));
        });
    }

    /// The hits go to the panel, those in archives as unpacked copies; true when that happened.
    /// Picked hits go alone when there are some.
    fn feed_hits(&self, app: &mut App) -> bool {
        let all: Vec<usize> = (0..self.list.len()).collect();
        let at = if self.picks.is_empty() { all } else { self.chosen() };
        let hits: Vec<Hit> =
            at.into_iter().map(|k| self.list[k].clone()).filter(|h| !h.path.as_os_str().is_empty()).collect();
        if hits.iter().all(|h| h.is_dir && !h.on_disk()) {
            return false;
        }
        let a = app.active;
        let far: Vec<u64> = hits.iter().filter(|h| !h.is_dir).filter_map(|h| Some(h.far.as_ref()?.2.size)).collect();
        if !far.is_empty() {
            let text = far::feed_text(app, far.len(), far.iter().fold(0, |n, s| n.saturating_add(*s)));
            let go = move |app: &mut App| with_files(app, hits, move |app, paths| app.feed(a, paths));
            app.dlg = Dlg::Confirm { title: "FTP".into(), text, yes: Some(Box::new(go)) };
            return true;
        }
        with_files(app, hits, move |app, paths| app.feed(a, paths));
        true
    }

    fn open_drives(&mut self) {
        let on: Vec<PathBuf> = self.q.dirs.split(';').map(|s| raw::path(s.trim())).collect();
        let line = |d: PathBuf| (fsops::vol_info(&d).0, on.contains(&d), d);
        self.drives = Some(fsops::drives().into_iter().map(line).map(|(label, on, d)| (d, label, on)).collect());
    }

    fn delete_saved(&self, app: &mut App) {
        let mut all = app.set.recs("searches");
        if self.saved_sel < all.len() {
            all.remove(self.saved_sel);
            app.set.set_recs("searches", &all);
            app.opts_changed();
            app.save_conf();
        }
    }

    /// The text of row `i` of the results: 0 is the count line; None is a gap between two groups of doubles.
    fn hit_text(&self, i: usize, counts: &str) -> Option<String> {
        match i.checked_sub(1).map(|i| &self.list[i]) {
            None => Some(counts.to_string()),
            Some(h) if h.path.as_os_str().is_empty() => None,
            Some(h) if h.is_dir => Some(format!("[{}]", h.path.display())),
            Some(h) => Some(h.path.text()),
        }
    }

    /// The window to pick drives; OK takes the ticked ones as the folders to search.
    fn drives_window(&mut self, ctx: &egui::Context, de: bool, enter: bool) {
        let Some(mut list) = self.drives.take() else {
            return;
        };
        let (mut ok, mut cancel) = (false, false);
        let closed = form::window(ctx, "find_drives", tr(de, "Laufwerke auswählen", "Select drives"), 300.0, |ui| {
            ui.label(tr(de, "Laufwerke auswählen:", "Select drives:"));
            more::sheet(ui, |ui| {
                egui::ScrollArea::vertical().max_height(240.0).show(ui, |ui| drive_checks(ui, &mut list))
            });
            ui.horizontal(|ui| drive_buttons(ui, de, &mut list, &mut ok, &mut cancel));
        });
        if ok || enter {
            let picked: Vec<String> = list.iter().filter(|d| d.2).map(|d| d.0.text()).collect();
            if !picked.is_empty() {
                self.q.dirs = picked.join(";");
            }
        } else if !cancel && !closed {
            self.drives = Some(list);
        }
    }

    /// The window that names a saved search; true when the search window is to close.
    fn naming_window(&mut self, app: &mut App, ctx: &egui::Context, enter: bool) -> bool {
        let de = app.de;
        let Some(mut name) = self.naming.take() else {
            return false;
        };
        let (mut ok, mut cancel) = (false, false);
        let closed =
            form::window(ctx, "find_name", tr(de, "Suchparameter speichern", "Save search parameters"), 320.0, |ui| {
                ui.label(tr(de, "Name der Suche:", "Name of the search:"));
                let te = ui
                    .add(egui::TextEdit::singleline(&mut name).id_salt("find_name_field").desired_width(f32::INFINITY));
                if !te.has_focus() && !te.lost_focus() {
                    te.request_focus();
                }
                ok = te.lost_focus() && enter;
                if !self.define {
                    ui.checkbox(
                        &mut self.keep_dirs,
                        tr(de, "Suchpfad mit speichern", "Save the folders to search as well"),
                    );
                }
                more::buttons(ui, |ui| {
                    ok |= more::push(ui, "OK");
                    cancel = more::push(ui, tr(de, "Abbrechen", "Cancel"));
                });
            });
        if ok && !name.trim().is_empty() {
            let mut q = self.q.clone();
            if self.define || !self.keep_dirs {
                q.dirs.clear();
            }
            save(&mut app.set, &name, &q);
            app.opts_changed();
            app.save_conf();
            // a selection type is defined: back to the window that asked for it
            return self.define;
        } else if !cancel && !closed {
            self.naming = Some(name);
        }
        false
    }
}

impl Find {
    /// The names of the saved searches, only for the tab that lists them.
    fn saved_names(&self, set: &conf::Settings) -> Vec<String> {
        if self.tab != 3 {
            return Vec::new();
        }
        saved(set).into_iter().map(|s| s.0).collect()
    }

    fn title(&self, de: bool) -> &'static str {
        if self.define {
            tr(de, "Suche festlegen", "Define a search")
        } else {
            tr(de, "Dateien suchen", "Find files")
        }
    }

    /// What the keys and closing the window add to what was clicked.
    fn keyed_act(
        &mut self,
        ctx: &egui::Context,
        mut act: Act,
        closed: bool,
        own_enter: bool,
        free: bool,
        sub: bool,
    ) -> Act {
        if self.run.is_some() && !sub {
            self.nav_keys(ctx, free, &mut act);
        }
        let act = if free && act == Act::None { self.hit_keys(ctx) } else { act };
        self.final_act(act, closed, own_enter, free, sub)
    }

    /// Puts the paths or names of the chosen hits on the clipboard.
    fn copy_chosen(&self, ctx: &egui::Context, act: &Act) {
        match act {
            Act::CopyPaths => ctx.copy_text(self.chosen_text(false)),
            Act::CopyNames => ctx.copy_text(self.chosen_text(true)),
            _ => {}
        }
    }

    /// The windows on top of this one come after it, so they are in front; the Enter that opened one of them
    /// is not its answer. False = this window closes too.
    fn windows_above(&mut self, app: &mut App, ctx: &egui::Context, enter: bool) -> bool {
        let de = app.de;
        if let Some(dir) = self.pick.show(app, ctx, enter) {
            self.q.dirs = dir.text();
        }
        self.drives_window(ctx, de, enter);
        self.copy_window(app, ctx, enter);
        !self.naming_window(app, ctx, enter)
    }
}

impl form::Tool for Find {
    fn show(&mut self, app: &mut App, ctx: &egui::Context, enter: bool) -> bool {
        let de = app.de;
        if std::mem::take(&mut self.prune) {
            self.drop_gone();
        }
        self.poll_results(ctx);
        self.recount();
        let running = self.run.is_some() && !self.complete;
        let sub = self.pick.is_open() || self.drives.is_some() || self.naming.is_some() || self.copy_to.is_some();
        let free = !sub && ctx.memory(|m| m.focused().is_none());
        let own_enter = enter && !sub;
        let hist = ["find.pat", "find.dirs", "find.text"].map(|n| form::history(&app.set, n));
        let names = self.saved_names(&app.set);
        let failed = match self.run.as_ref().map_or(0, Run::failed) {
            0 => String::new(),
            n => format!(", {n} {}", tr(de, "nicht lesbar", "not readable")),
        };
        let counts = format!(
            "[{} {} {} {}{failed}]",
            self.counts.0,
            tr(de, "Dateien und", "files and"),
            self.counts.1,
            tr(de, "Verzeichnisse gefunden", "directories found")
        );
        let foot = match &self.run {
            Some(r) if running => r.at(),
            _ => counts.clone(),
        };
        let v = View { de, running, enter: own_enter, hist: &hist, names: &names, counts: &counts, foot: &foot };
        let mut act = Act::None;
        let title = self.title(de);
        let closed = form::window(ctx, "find", title, 590.0, |ui| self.body(ui, &v, &mut act));
        let act = self.keyed_act(ctx, act, closed, own_enter, free, sub);
        self.copy_chosen(ctx, &act);
        let started = act == Act::Start;
        if self.apply(app, act, running, &names) {
            return false;
        }
        if let Some(f) = ctx.memory(|m| m.focused()).filter(|_| started) {
            // the keys are for the hits from now on
            ctx.memory_mut(|m| m.surrender_focus(f));
        }
        self.windows_above(app, ctx, enter && sub)
    }
}

/// What a group selection asks of each name.
pub enum Filter {
    Wild(String),
    Re(Regex),
    Saved(Box<Job>),
}

/// The pattern is more than wildcards: a regular expression or a saved search.
pub fn special(pat: &str) -> bool {
    pat.starts_with(['<', '>'])
}

impl Filter {
    /// "<..." is a regular expression, ">name" a saved search, anything else wildcards.
    pub fn new(set: &conf::Settings, pat: &str, de: bool) -> Result<Filter, String> {
        Filter::with(&saved(set), pat, de)
    }

    pub fn with(saved: &[(String, Query)], pat: &str, de: bool) -> Result<Filter, String> {
        if let Some(src) = pat.strip_prefix('<') {
            let head = tr(de, "Fehler im regulären Ausdruck:", "Error in the regular expression:");
            RegexBuilder::new(src).case_insensitive(true).build().map(Filter::Re).map_err(|e| format!("{head}\n{e}"))
        } else if let Some(name) = pat.strip_prefix('>') {
            let gone = || {
                format!(
                    "{name}\n{}",
                    tr(de, "Diesen Auswahltyp gibt es nicht.", "There is no selection type of this name.")
                )
            };
            let q = &saved.iter().find(|s| s.0.eq_ignore_ascii_case(name.trim())).ok_or_else(gone)?.1;
            Job::new(q, de).map(|j| Filter::Saved(Box::new(j)))
        } else {
            Ok(Filter::Wild(pat.into()))
        }
    }

    /// `dir`: the folder the entry is in on a drive. None in archives and on servers: there the name, the size and the time decide.
    pub fn ok(&mut self, e: &Entry, dir: Option<&Path>) -> bool {
        match self {
            Filter::Wild(p) => mech::wild(p, &e.name),
            Filter::Re(r) => r.is_match(extra::leaf(&e.name)),
            Filter::Saved(j) => {
                if !j.light(extra::leaf(&e.name), e.is_dir, e.size, e.mtime) {
                    return false; // the drive is asked only about files that can still fit
                }
                let file = dir.map(|d| d.at(&e.name));
                match file.as_ref().and_then(|f| fs::metadata(f).ok()) {
                    Some(md) => j.fits(file.as_ref().unwrap(), &md),
                    None => true,
                }
            }
        }
    }

    /// The same without a wait for the text in the file: `looks` reads it in the background. None = not known yet,
    /// or never known, as in archives and on servers.
    pub fn look(&mut self, e: &Entry, dir: Option<&Path>, looks: &filter::Looks) -> Option<bool> {
        let Filter::Saved(j) = self else { return Some(self.ok(e, dir)) };
        if !j.has_text() {
            return Some(self.ok(e, dir));
        }
        if !j.light(extra::leaf(&e.name), e.is_dir, e.size, e.mtime) {
            return Some(false);
        }
        let file = dir?.at(&e.name);
        match fs::metadata(&file) {
            Ok(md) if j.outside(&file, &md) => looks.ask(j.query(), file, &md),
            _ => Some(false),
        }
    }
}

/// "Auswahl erweitern" and "Auswahl reduzieren" (Num + and Num -).
pub struct Group {
    /// mark (true) or unmark; None: only what fits is shown
    on: Option<bool>,
    pub pat: String,
    sel: Option<usize>,
    fresh: bool,
}

impl Group {
    pub fn new(on: Option<bool>, pat: String) -> Group {
        Group { on, pat, sel: None, fresh: true }
    }
}

impl Group {
    /// The saved searches to pick from; a double click picks one and answers OK.
    fn name_list(&mut self, ui: &mut egui::Ui, names: &[String]) -> bool {
        let mut picked = false;
        more::sheet(ui, |ui| {
            egui::ScrollArea::vertical().max_height(120.0).auto_shrink(false).show(ui, |ui| {
                for (i, n) in names.iter().enumerate() {
                    let r = ui.selectable_label(self.sel == Some(i), n);
                    if r.clicked() || r.double_clicked() {
                        self.sel = Some(i);
                        self.pat = format!(">{n}");
                    }
                    picked |= r.double_clicked();
                }
            });
        });
        picked
    }

    /// "Definieren...": the chosen type is changed, any other text starts a new one.
    fn define_selection(&self, app: &mut App) {
        let q = self
            .pat
            .strip_prefix('>')
            .and_then(|n| saved(&app.set).into_iter().find(|s| s.0.eq_ignore_ascii_case(n)))
            .map(|s| s.1);
        app.tool(Find::define(q.unwrap_or_default()));
    }
}

impl form::Tool for Group {
    fn show(&mut self, app: &mut App, ctx: &egui::Context, enter: bool) -> bool {
        let de = app.de;
        let hist = form::history(&app.set, "sel");
        let names: Vec<String> = saved(&app.set).into_iter().map(|s| s.0).collect();
        let (mut ok, mut cancel, mut define) = (false, false, false);
        let title = match self.on {
            Some(true) => tr(de, "Auswahl erweitern", "Expand selection"),
            Some(false) => tr(de, "Auswahl reduzieren", "Shrink selection"),
            None => tr(de, "Nur diese Dateien anzeigen", "Show only these files"),
        };
        let closed = form::window(ctx, "group", title, 392.0, |ui| {
            ui.label(tr(
                de,
                "Dateiart angeben, z.B. *.txt, oder RegEx mit '<' am Anfang: <(a|b)",
                "Specify file type, e.g. *.txt, or a RegEx with '<' in front: <(a|b)",
            ));
            let te = form::field(ui, "group_pat", tr(de, "Dateiart", "File type"), &mut self.pat, &hist, 388.0);
            if std::mem::take(&mut self.fresh) {
                te.request_focus();
                preselect(ui.ctx(), te.id, self.pat.chars().count());
            }
            ok = te.lost_focus() && enter;
            ui.label(tr(de, "Oder eine gespeicherte Suche nehmen:", "Or take a saved search:"));
            ok |= self.name_list(ui, &names);
            ui.horizontal(|ui| {
                define = ui.button(tr(de, "Definieren...", "Define...")).clicked();
                more::at_end(ui, |ui| {
                    ok |= more::push(ui, "OK");
                    cancel = more::push(ui, tr(de, "Abbrechen", "Cancel"));
                });
            });
        });
        if define {
            self.define_selection(app);
            return true;
        }
        if ok && !self.pat.trim().is_empty() {
            form::remember(&mut app.set, "sel", &self.pat);
            app.save_conf();
            match self.on {
                Some(on) => {
                    app.last_pat = self.pat.clone();
                    app.mark(&self.pat, on);
                }
                None => app.filter_set(app.active, self.pat.trim()),
            }
            return false;
        }
        !cancel && !closed
    }
}

impl App {
    /// Side `i` shows just these files and folders as one list, until it goes to another folder.
    pub fn feed(&mut self, i: usize, paths: Vec<PathBuf>) {
        // the folder all of them are in; files on several drives keep their whole paths
        let mut base = paths.first().and_then(|p| p.parent()).map(Path::to_path_buf);
        while let Some(b) = &base {
            if paths.iter().all(|p| p != b && p.starts_with(b)) {
                break;
            }
            base = b.parent().map(Path::to_path_buf);
        }
        let base = base.unwrap_or_else(|| self.panels[i].dir.clone());
        let again = paths.clone();
        if self.waits_for(&base, move |app| app.feed(i, again)) {
            return;
        }
        let names = paths.iter().map(|p| p.strip_prefix(&base).unwrap_or(p).text()).collect();
        self.panels[i].tree = None;
        self.goto(i, base.clone(), None, None);
        let p = &mut self.panels[i];
        if p.dir != base || p.zip.is_some() || p.remote.is_some() {
            return;
        }
        (p.branch, p.top, p.x.feed, p.x.at) = (true, 0, names, base);
        self.rename = None;
        self.reload();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::e2e::*;
    use crate::*;
    use egui::Role;

    fn q() -> Query {
        Query::default()
    }

    fn kit() -> Kit {
        let mut k = Kit::default();
        k.de = true;
        k
    }

    /// The search run to its end: what it found below `root`, "/" between the parts, sorted.
    fn found(q: &Query, root: &Path) -> Vec<String> {
        let run = Run::start(q, vec![Hit::at(root.to_path_buf())], false, kit()).unwrap();
        while !run.done() {
            std::thread::sleep(Duration::from_millis(2));
        }
        let mut hits = Vec::new();
        run.fetch(&mut hits);
        let mut v: Vec<String> = hits
            .iter()
            .map(|h| h.path.strip_prefix(root).unwrap_or(&h.path).display().to_string().replace('\\', "/"))
            .collect();
        v.sort();
        v
    }

    fn zip_of(path: &Path, files: &[(&str, &str)]) {
        use io::Write;
        let mut w = zip::ZipWriter::new(fs::File::create(path).unwrap());
        for (name, text) in files {
            w.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
            w.write_all(text.as_bytes()).unwrap();
        }
        w.finish().unwrap();
    }

    #[test]
    fn a_running_search_leaves_the_window_time() {
        let r = Rig::new("find-rest", &[]);
        let sh = Arc::new(Shared::default());
        let mut f = Find::load(&r.app, "");
        (f.run, f.complete) = (Some(Run(sh.clone())), false);
        let ctx = egui::Context::default();
        let frame = |f: &mut Find| {
            let mut out = ctx.run_ui(Default::default(), |ui| f.poll_results(ui.ctx()));
            out.textures_delta.clear();
            out.viewport_output[&egui::ViewportId::ROOT].repaint_delay
        };
        // the first frames of a window come one after the other in any case
        let wait = (0..5).map(|_| frame(&mut f)).last().unwrap();
        assert!(wait > Duration::from_millis(50) && wait <= Duration::from_millis(100), "{wait:?}");
        sh.hits.lock().unwrap().push(Hit::at("a".into()));
        sh.done.store(true, Ordering::Relaxed);
        frame(&mut f);
        assert!(f.complete && f.list.len() == 1);
    }

    #[test]
    fn searches_are_saved_whole() {
        let full = Query {
            pat: "*.txt a=b".into(),
            dirs: "c:\\x;d:\\y".into(),
            regex: true,
            archives: true,
            depth: 3,
            text_on: true,
            text: "a|b = c".into(),
            words: true,
            not: true,
            enc: [false, true, false, true, true, true],
            text_props: "Full name".into(),
            date_on: true,
            from: "01.02.2020".into(),
            newer_on: true,
            newer: 7,
            newer_unit: 4,
            size_on: true,
            size_op: 2,
            size: 300,
            size_unit: 0,
            attr_on: true,
            attrs: [Some(true), None, Some(false), None, None, None, Some(true)],
            dup: true,
            dup_name: false,
            dup_content: true,
            dup_fields: true,
            dup_props: props::PROPS[1].en.into(),
            rules_on: true,
            any: true,
            rules: vec![(0, 1, "x|y".into()), (2, 0, String::new())],
            ..q()
        };
        assert_eq!(Query::from_rec(&full.rec("n")), full);
        assert_eq!(q().rec("plain"), ["plain"]);
        let mut set = conf::Settings::default();
        save(&mut set, "Eins", &full);
        save(&mut set, "zwei", &q());
        save(&mut set, "EINS", &Query { pat: "new".into(), ..q() });
        let all = saved(&set);
        assert_eq!(all.iter().map(|s| s.0.as_str()).collect::<Vec<_>>(), ["EINS", "zwei"]);
        assert_eq!((all[0].1.pat.as_str(), &all[1].1), ("new", &q()));
    }

    #[test]
    fn names_depth_and_what_files_are() {
        let r = Rig::new(
            "find-names",
            &[("a.txt", "0123456789"), ("b.doc", "x"), ("sub/c.txt", "cc"), ("sub/deep/d.txt", ""), ("Sub2/", "")],
        );
        let root = r.base.clone();
        let pat = |p: &str| Query { pat: p.into(), ..q() };
        assert_eq!(found(&pat("*.txt"), &root), ["a.txt", "sub/c.txt", "sub/deep/d.txt"]);
        assert_eq!(found(&pat(""), &root).len(), 7);
        // a plain word finds the names that contain it; several entries; what "|" takes away
        assert_eq!(found(&pat("sub"), &root), ["Sub2", "sub"]);
        assert_eq!(found(&pat("b.doc;deep"), &root), ["b.doc", "sub/deep"]);
        assert_eq!(found(&pat("*.txt | c*"), &root), ["a.txt", "sub/deep/d.txt"]);
        assert_eq!(found(&Query { depth: 0, ..pat("*.txt") }, &root), ["a.txt"]);
        assert_eq!(found(&Query { depth: 1, ..pat("*.txt") }, &root), ["a.txt", "sub/c.txt"]);
        assert_eq!(found(&Query { regex: true, ..pat(r"^[AB]\.") }, &root), ["a.txt", "b.doc"]);
        assert!(Run::start(&Query { regex: true, ..pat("(") }, vec![], false, kit())
            .is_err_and(|e| e.starts_with("Fehler im regulären Ausdruck:")));

        // the size: folders have none
        let size = |op, n, unit| Query { size_on: true, size_op: op, size: n, size_unit: unit, ..q() };
        assert_eq!(found(&size(1, 1, 0), &root), ["a.txt", "sub/c.txt"]);
        assert_eq!(found(&size(2, 2, 0), &root), ["b.doc", "sub/deep/d.txt"]);
        assert_eq!(found(&size(0, 10, 0), &root), ["a.txt"]);
        assert_eq!(found(&size(0, 0, 1), &root).len(), 4); // all below 1024 bytes
        assert!(found(&size(1, 1, 1), &root).is_empty());

        // the time: everything here is new
        let today = chrono::Local::now().format("%d.%m.%Y").to_string();
        assert_eq!(found(&Query { newer_on: true, ..q() }, &root).len(), 7);
        assert!(found(&Query { older_on: true, ..q() }, &root).is_empty());
        assert_eq!(found(&Query { newer_on: true, newer: 1, newer_unit: 5, ..pat("*.doc") }, &root), ["b.doc"]);
        assert_eq!(
            found(&Query { date_on: true, from: today.clone(), to: today.clone(), ..pat("*.doc") }, &root),
            ["b.doc"]
        );
        assert_eq!(found(&Query { date_on: true, to: today, ..pat("*.doc") }, &root), ["b.doc"]);
        assert!(found(&Query { date_on: true, from: "01.01.2000".into(), to: "02.01.2000".into(), ..q() }, &root)
            .is_empty());
        assert!(Run::start(&Query { date_on: true, from: "gestern".into(), ..q() }, vec![], false, kit()).is_err());

        // attributes: grey boxes ask nothing
        let attr = |i: usize, v| {
            let mut a = Query { attr_on: true, ..q() };
            a.attrs[i] = Some(v);
            a
        };
        assert_eq!(found(&attr(4, true), &root), ["Sub2", "sub", "sub/deep"]);
        assert_eq!(found(&attr(4, false), &root).len(), 4);
        assert_eq!(found(&Query { attr_on: true, ..q() }, &root).len(), 7);

        // rules on the properties: all of them, or one
        let rule = |any, rules: &[(&str, usize, &str)]| Query {
            rules_on: true,
            any,
            rules: rules.iter().map(|(p, o, w)| (props::find(p).unwrap(), *o, w.to_string())).collect(),
            ..q()
        };
        let name = props::PROPS.iter().find(|p| p.kind == props::Kind::Text).unwrap().en;
        assert_eq!(found(&rule(false, &[(name, 0, "c.t")]), &root), ["sub/c.txt"]);
        assert!(found(&rule(false, &[(name, 0, "c.t"), (name, 0, "b.d")]), &root).is_empty());
        assert_eq!(found(&rule(true, &[(name, 0, "c.t"), (name, 0, "b.d")]), &root), ["b.doc", "sub/c.txt"]);
    }

    #[test]
    fn index_search_pattern_and_program() {
        assert_eq!(locate_pattern(Path::new("/home/u/")), "/home/u/*");
        assert_eq!(locate_pattern(Path::new("/")), "/*", "the root itself gives the root slash");
        assert_eq!(locate_pattern(Path::new("/a.b[1]*")), r"/a.b\[1\]\*/*", "special characters are literal");
        assert!(!cfg!(windows) || locate_exe().is_none(), "no index program on Windows");
    }

    #[test]
    fn picks_with_click_ctrl_and_shift() {
        let hit = |n: &str| Hit { path: PathBuf::from(n), ..Default::default() };
        let mut f = Find { list: vec![hit("a"), hit("b"), hit("c"), Hit::default()], ..Default::default() };
        f.sel = 1;
        assert_eq!(f.chosen(), [0], "the cursor hit alone");
        f.click(3, false, true);
        assert_eq!(f.chosen(), [0, 1, 2], "Shift takes the hits from the cursor on");
        f.click(2, true, false);
        assert_eq!(f.chosen(), [0, 2], "Ctrl takes one out again");
        assert_eq!(f.chosen_text(true), "a\nc");
        f.click(4, false, false);
        assert!(f.chosen().is_empty(), "a gap is never chosen");
    }

    #[test]
    fn text_in_a_file_over_the_block_size() {
        let r = Rig::new("find-blocks", &[]);
        // the word sits across the border of the first block; a second word lies in the last block
        let mut body = vec![b'.'; BLOCK - 3];
        body.extend_from_slice(b"needle");
        body.extend(vec![b'.'; BLOCK]);
        body.extend_from_slice(b"needle2");
        let big = r.p("big.txt");
        fs::write(&big, &body).unwrap();
        let job = |text: &str| super::Job::new(&Query { text_on: true, text: text.into(), ..q() }, false).unwrap();
        let md = big.metadata().unwrap();
        assert!(job("needle").in_blocks(&big));
        assert!(job("needle2").in_blocks(&big));
        assert!(!job("absent").in_blocks(&big));
        assert!(job("needle").text_in(&big, &md));
        // where a block is cut no word begins or ends: "need" stands only inside of others
        let words =
            |t: &str| super::Job::new(&Query { text_on: true, text: t.into(), words: true, ..q() }, false).unwrap();
        assert!(!words("need").in_blocks(&big) && words("needle2").in_blocks(&big));
        let mut body = vec![b'x'; BLOCK * 2];
        body[BLOCK - OVERLAP - 1] = b' ';
        body[BLOCK - 6..BLOCK + 1].copy_from_slice(b" cut-a ");
        fs::write(&big, &body).unwrap();
        assert!(words("cut-a").in_blocks(&big) && !words("cut").in_part(b"xx cut", true, false));
        // text with a big-endian mark is read as such in each block
        let mut wide: Vec<u8> = vec![0xFE, 0xFF];
        wide.extend([0, b'.'].repeat(BLOCK / 2));
        wide.extend("needle".encode_utf16().flat_map(u16::to_be_bytes));
        fs::write(&big, &wide).unwrap();
        let mut enc = [false; 6];
        enc[2] = true;
        let q = Query { text_on: true, text: "needle".into(), enc, ..q() };
        assert!(super::Job::new(&q, false).unwrap().in_blocks(&big));
        // a search that was stopped reads no further
        let halted = super::Job::new(&q, false).unwrap();
        halted.stop.store(true, Ordering::Relaxed);
        assert!(!halted.in_blocks(&big));
    }

    #[test]
    fn text_inside_files() {
        let r = Rig::new(
            "find-text",
            &[("ansi.txt", "Hallo Welt, a needle here"), ("utf8.txt", "Grüße"), ("none.txt", "nothing"), ("d/", "")],
        );
        let root = r.base.clone();
        let wide: Vec<u8> =
            [0xFF, 0xFE].into_iter().chain("wide words".encode_utf16().flat_map(u16::to_le_bytes)).collect();
        fs::write(r.p("utf16.txt"), wide).unwrap();
        fs::write(r.p("bin.dat"), [0u8, 0x4D, 0x5A, 0x90]).unwrap();
        let doc =
            "<w:document><w:p><w:r><w:t>Vertrag</w:t></w:r></w:p><w:p><w:t>Ende &amp; aus</w:t></w:p></w:document>";
        zip_of(&r.p("brief.docx"), &[("word/document.xml", doc)]);
        let text = |t: &str| Query { text_on: true, text: t.into(), ..q() };

        assert_eq!(found(&text("needle"), &root), ["ansi.txt"]);
        assert_eq!(found(&text("NEEDLE"), &root), ["ansi.txt"]);
        assert!(found(&Query { case: true, ..text("NEEDLE") }, &root).is_empty());
        assert!(found(&Query { words: true, ..text("need") }, &root).is_empty());
        assert_eq!(found(&Query { words: true, ..text("a needle") }, &root), ["ansi.txt"]);
        assert!(found(&text("ne+dle"), &root).is_empty());
        assert_eq!(found(&Query { text_regex: true, ..text("ne+dle|nothing$") }, &root), ["ansi.txt", "none.txt"]);
        assert!(Run::start(&Query { text_regex: true, ..text("(") }, vec![], false, kit()).is_err());
        // the box is off: the text is not asked for
        assert_eq!(found(&Query { text_on: false, ..text("needle") }, &root).len(), 7);
        // files without the text; folders are never among them
        assert_eq!(
            found(&Query { not: true, ..text("needle") }, &root),
            ["bin.dat", "brief.docx", "none.txt", "utf16.txt", "utf8.txt"]
        );

        assert_eq!(found(&Query { hex: true, ..text("4d 5A90") }, &root), ["bin.dat"]);
        assert!(Run::start(&Query { hex: true, ..text("4D5") }, vec![], false, kit()).is_err());

        let enc = |i: usize, t: &str| {
            let mut e = Query { enc: [false; 6], ..text(t) };
            e.enc[i] = true;
            e
        };
        assert!(found(&text("wide words"), &root).is_empty());
        assert_eq!(found(&enc(2, "wide words"), &root), ["utf16.txt"]);
        assert_eq!(found(&enc(3, "grüsse"), &root), Vec::<String>::new());
        assert_eq!(found(&enc(3, "GRÜßE"), &root), ["utf8.txt"]);
        assert!(found(&enc(0, "Grüße"), &root).is_empty());
        // as the window comes up, both are found
        assert_eq!(found(&text("Grüße"), &root), ["utf8.txt"]);
        // office files: the text between the tags, paragraphs apart
        assert_eq!(found(&enc(4, "Vertrag"), &root), ["brief.docx"]);
        assert_eq!(found(&enc(4, "Ende & aus"), &root), ["brief.docx"]);
        assert!(found(&enc(4, "VertragEnde"), &root).is_empty());
        // the text in a property: here the name itself
        let name = props::PROPS.iter().find(|p| p.kind == props::Kind::Text).unwrap().en;
        assert_eq!(found(&Query { text_props: name.into(), ..enc(5, "tf16") }, &root), ["utf16.txt"]);
        assert!(found(&enc(5, "tf16"), &root).is_empty());
    }

    #[test]
    fn same_content_tells_apart_files_that_share_only_the_head() {
        // same size and same first block, but a last byte that differs: not duplicates
        let head = "h".repeat(HEAD_MAX as usize + 8);
        let (a, b) = (format!("{head}1"), format!("{head}2"));
        let r = Rig::new("find-head", &[("x/f.bin", &a), ("y/f.bin", &b), ("z/f.bin", &a), ("w/f.bin", &b)]);
        let dup = Query { dup: true, dup_content: true, ..q() };
        // two groups, so one gap between them: x with z, y with w
        assert_eq!(found(&dup, &r.base), ["", "w/f.bin", "x/f.bin", "y/f.bin", "z/f.bin"]);
    }

    #[test]
    fn doubles_and_archives() {
        let files = [
            ("x/same.txt", "aaaa"),
            ("y/same.txt", "aaaa"),
            ("y/other.txt", "bbbb"),
            ("z/same.txt", "cccc"),
            ("x/two.txt", "1"),
            ("y/two.txt", "1"),
            ("lone.txt", "zz"),
        ];
        let r = Rig::new("find-doubles", &files);
        let root = r.base.clone();
        let dup = Query { dup: true, ..q() };
        // the same name and size; the line between the two groups has no name
        assert_eq!(found(&dup, &root), ["", "x/same.txt", "x/two.txt", "y/same.txt", "y/two.txt", "z/same.txt"]);
        assert_eq!(
            found(&Query { dup_content: true, ..dup.clone() }, &root),
            ["", "x/same.txt", "x/two.txt", "y/same.txt", "y/two.txt"]
        );
        assert_eq!(
            found(&Query { dup_name: false, ..dup.clone() }, &root),
            ["", "x/same.txt", "x/two.txt", "y/other.txt", "y/same.txt", "y/two.txt", "z/same.txt"]
        );
        assert_eq!(
            found(&Query { dup_size: false, pat: "same.*".into(), ..dup.clone() }, &root),
            ["x/same.txt", "y/same.txt", "z/same.txt"]
        );
        // the same property and nothing else: here the name; with the box off all files are alike
        let name = props::PROPS.iter().find(|p| p.kind == props::Kind::Text).unwrap().en;
        let by = Query { dup_name: false, dup_size: false, dup_fields: true, dup_props: name.into(), ..dup.clone() };
        assert_eq!(found(&by, &root), ["", "x/same.txt", "x/two.txt", "y/same.txt", "y/two.txt", "z/same.txt"]);
        assert_eq!(found(&Query { dup_fields: false, ..by }, &root).len(), 7);

        // inside archives: by name and by text; the hit says where it is
        zip_of(&r.p("pack.zip"), &[("in/n.txt", "zipped needle"), ("top.txt", "plain")]);
        let pat = Query { pat: "*.txt".into(), archives: true, ..q() };
        assert_eq!(
            found(&Query { pat: "n.txt top.txt".into(), ..pat.clone() }, &root),
            ["pack.zip/in/n.txt", "pack.zip/top.txt"]
        );
        assert_eq!(found(&Query { text_on: true, text: "needle".into(), ..pat.clone() }, &root), ["pack.zip/in/n.txt"]);
        assert!(found(&Query { archives: false, pat: "n.txt".into(), ..q() }, &root).is_empty());
        let run = Run::start(&Query { pat: "n.txt".into(), ..pat }, vec![Hit::at(root.clone())], false, kit()).unwrap();
        while !run.done() {
            std::thread::sleep(Duration::from_millis(2));
        }
        let mut hits = Vec::new();
        run.fetch(&mut hits);
        assert_eq!(hits[0].arch, Some((r.p("pack.zip"), "in/n.txt".to_string())));
    }

    fn cmd(r: &mut Rig, line: &str) {
        r.text(line);
        r.key(Key::Enter, NONE);
    }

    fn win(r: &mut Rig) -> &mut Find {
        form::state::<Find>(&mut r.app.dlg).expect("the search window")
    }

    /// Lets the search of the window finish; what it lists, relative to the test folder.
    fn listed(r: &mut Rig) -> Vec<String> {
        for _ in 0..400 {
            if win(r).complete {
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
            r.settle();
        }
        assert!(win(r).complete, "the search did not finish");
        r.settle();
        let base = r.base.clone();
        let mut v: Vec<String> = win(r)
            .list
            .iter()
            .map(|h| h.path.strip_prefix(&base).unwrap().display().to_string().replace('\\', "/"))
            .collect();
        v.sort();
        v
    }

    #[test]
    fn search_window() {
        let mut r = Rig::plain(
            "find-window",
            &[
                ("a.txt", "one needle"),
                ("b.txt", "two"),
                ("s/c.txt", "three needle"),
                ("s/d.doc", "needle"),
                ("e/", ""),
            ],
        );
        r.key(Key::F7, ALT);
        let base = r.base.display().to_string();
        assert_eq!(win(&mut r).q.dirs, base);
        assert!(r.greyed("Nur im Markierten"));
        assert!(!r.sees(Role::Button, "gehe zu"));
        r.text("*.txt"); // the field for the name has the keys
        r.key(Key::Enter, NONE);
        assert_eq!(listed(&mut r), ["a.txt", "b.txt", "s/c.txt"]);
        assert!(r.sees(Role::Button, "[3 Dateien und 0 Verzeichnisse gefunden]"));

        // the text in the files; the earlier list is one step back
        r.click(Role::CheckBox, "Text suchen:", 0);
        r.fill(2, "needle");
        r.click(Role::Button, "Suche starten", 0);
        assert_eq!(listed(&mut r), ["a.txt", "s/c.txt"]);
        r.click(Role::Button, "<", 0);
        assert_eq!(listed(&mut r).len(), 3);
        assert!(r.greyed("<"));
        r.click(Role::Button, ">", 0);
        assert_eq!(listed(&mut r), ["a.txt", "s/c.txt"]);

        // F2: the next search asks only the files listed
        r.key(Key::F2, NONE);
        assert!(win(&mut r).within);
        r.fill(0, "c*");
        r.fill(2, "three");
        r.click(Role::Button, "Suche starten", 0);
        assert_eq!(listed(&mut r), ["s/c.txt"]);
        r.key(Key::F2, NONE);

        // the arrows walk the list, Enter goes to the hit
        r.key(Key::ArrowDown, NONE);
        assert_eq!(win(&mut r).sel, 1);
        r.key(Key::ArrowDown, NONE);
        r.key(Key::Home, NONE);
        assert_eq!(win(&mut r).sel, 0);
        r.key(Key::End, NONE);
        r.key(Key::Enter, NONE);
        assert!(r.calm());
        assert_eq!((r.dir(0), r.cur(0)), (r.p("s"), "c.txt"));
        r.go(0, "");

        // folders are found too; "anwenden" puts the list into the panel until it goes elsewhere
        r.key(Key::F7, ALT);
        r.text("*.doc e");
        r.click(Role::Button, "Suche starten", 0);
        assert_eq!(listed(&mut r), ["e", "s/d.doc"]);
        assert!(r.sees(Role::Button, "[1 Dateien und 1 Verzeichnisse gefunden]"));
        assert!(r.sees(Role::Button, &format!("[{}]", r.p("e").display())));
        r.click(Role::Button, "anwenden", 0);
        assert!(r.calm());
        assert_eq!(r.names(0), ["..", "e", &format!("s{}d.doc", std::path::MAIN_SEPARATOR)]);
        r.go(0, "s");
        r.go(0, "");
        assert_eq!(r.names(0).len(), 5);

        // a wrong folder is said; "Abbrechen" closes
        r.key(Key::F7, ALT);
        r.fill(1, "nowhere");
        r.click(Role::Button, "Suche starten", 0);
        assert!(r.info().1.ends_with("Verzeichnis nicht gefunden."));
        r.key(Key::Enter, NONE);
        assert!(win(&mut r).run.is_none());
        r.click(Role::Button, "Abbrechen", 0);
        assert!(r.calm());

        // only below what is marked
        r.mark(&["s"]);
        r.key(Key::F7, ALT);
        r.click(Role::CheckBox, "Nur im Markierten", 0);
        r.click(Role::Button, "Suche starten", 0);
        assert_eq!(listed(&mut r), ["s/c.txt", "s/d.doc"]);
        r.click(Role::Button, "neue Suche", 0);
        assert!(win(&mut r).run.is_none() && win(&mut r).q.only_marked);
        r.key(Key::Escape, NONE);
        assert!(r.calm());
    }

    #[test]
    fn saved_searches_and_selection_types() {
        let mut r = Rig::plain("find-saved", &[("a.txt", "x"), ("b.txt", "0123456789"), ("c.doc", "y"), ("d/", "")]);
        // the other tabs hold what they show
        r.key(Key::F7, ALT);
        r.click(Role::Button, "Erweitert", 0);
        r.click(Role::CheckBox, "Dateigröße:", 0);
        r.click(Role::CheckBox, "Geändert von – bis:", 0);
        assert!(win(&mut r).q.size_on && !win(&mut r).q.to.is_empty());
        r.click(Role::CheckBox, "Geändert von – bis:", 0);
        r.click(Role::CheckBox, "Attribute:", 0);
        r.click(Role::CheckBox, "Archiv", 0);
        r.click(Role::CheckBox, "Archiv", 0);
        assert_eq!(win(&mut r).q.attrs[0], Some(false));
        r.click(Role::CheckBox, "Attribute:", 0);
        r.click(Role::Button, "Plugins", 0);
        r.click(Role::Button, "Mehr Regeln", 0);
        assert_eq!(win(&mut r).q.rules.len(), 2);
        r.click(Role::Button, "Weniger Regeln", 0);
        r.click(Role::Button, "Weniger Regeln", 0);
        assert_eq!(win(&mut r).q.rules.len(), 1);
        win(&mut r).q.size_op = 1;
        win(&mut r).q.size_unit = 0;
        win(&mut r).q.size = 5;

        // saved under a name, without the folders unless asked for
        r.click(Role::Button, "Laden/Speichern", 0);
        assert!(r.greyed("Laden"));
        r.click(Role::Button, "Speichern", 0);
        r.text("Gross");
        r.key(Key::Enter, NONE);
        let all = saved(&r.app.set);
        assert_eq!((all.len(), all[0].0.as_str(), all[0].1.size, all[0].1.dirs.as_str()), (1, "Gross", 5, ""));
        r.click(Role::Button, "Speichern", 0);
        r.click(Role::CheckBox, "Suchpfad mit speichern", 0);
        r.fill(0, "Mit Pfad");
        r.click(Role::Button, "OK", 0);
        assert_eq!(saved(&r.app.set)[1].1.dirs, r.base.display().to_string());
        // loaded again; deleted
        win(&mut r).q = Query { dirs: "here".into(), ..q() };
        r.click(Role::Button, "Gross", 0);
        r.click(Role::Button, "Laden", 0);
        let w = win(&mut r);
        assert_eq!((w.q.size, w.q.dirs.as_str(), w.tab), (5, "here", 0));
        r.click(Role::Button, "Laden/Speichern", 0);
        r.click(Role::Button, "Mit Pfad", 0);
        r.click(Role::Button, "Löschen", 0);
        assert_eq!(saved(&r.app.set).len(), 1);
        r.key(Key::Escape, NONE);
        assert!(r.calm());

        // the search by its name
        cmd(&mut r, "LOADSEARCH gross");
        let base = r.base.display().to_string();
        assert!(win(&mut r).q.size_on && win(&mut r).q.dirs == base);
        r.click(Role::Button, "Suche starten", 0);
        assert_eq!(listed(&mut r), ["b.txt"]);
        r.key(Key::Escape, NONE);
        cmd(&mut r, "LOADSEARCH");
        assert_eq!(win(&mut r).q.pat, "");
        r.key(Key::Escape, NONE);

        // Num +: wildcards, a regular expression, a saved search as the type of files
        r.text("+");
        assert_eq!(r.input(), "*.*");
        r.text("<^[ac]");
        r.key(Key::Enter, NONE);
        assert_eq!(r.marked(0), ["a.txt", "c.doc"]);
        r.text("-");
        assert_eq!(r.input(), "<^[ac]");
        r.click(Role::Button, "Gross", 0);
        assert_eq!(r.input(), ">Gross");
        r.click(Role::Button, "OK", 0);
        assert_eq!(r.marked(0), ["a.txt", "c.doc"]);
        cmd(&mut r, "SELECTFILES >gross");
        assert_eq!(r.marked(0), ["a.txt", "b.txt", "c.doc"]);
        cmd(&mut r, "SELECTFILES >nix");
        assert!(r.info().1.ends_with("Diesen Auswahltyp gibt es nicht."));
        r.key(Key::Enter, NONE);
        cmd(&mut r, "SELECTFILES <(");
        assert!(r.info().1.starts_with("Fehler im regulären Ausdruck:"));
        r.key(Key::Enter, NONE);

        // a new type is defined from the window and is there to choose
        r.text("+");
        r.click(Role::Button, "Definieren...", 0);
        assert!(r.greyed("Laufwerke"));
        r.fill(0, "*.doc");
        r.click(Role::Button, "Speichern", 0);
        r.text("Briefe");
        r.key(Key::Enter, NONE);
        assert!(r.sees(Role::Button, "Briefe"));
        assert_eq!(saved(&r.app.set)[1].1.pat, "*.doc");
        r.click(Role::Button, "Abbrechen", 0);
        assert!(r.calm());

        // a list of files from a file
        fs::write(r.p("list.txt"), format!("a.txt\r\n{}\r\n\r\ngone.txt\r\n", r.p("c.doc").display())).unwrap();
        cmd(&mut r, "LOADLIST list.txt");
        assert_eq!(r.names(0), ["..", "a.txt", "c.doc"]);
        r.key(Key::B, CTRL);
        assert_eq!(r.names(0).len(), 6);
    }
}
