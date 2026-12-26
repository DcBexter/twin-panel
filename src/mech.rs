//! Rules and numbers of the lists: formats, sorting, masks, copy block sizes.
use crate::fsops::Entry;
use crate::raw::Raw;
use std::cmp::Ordering;

/// Copy blocks in kBytes: small files on the same disk and on another one, then big files likewise.
pub const COPY_BLOCKS: [u32; 4] = [1024, 1024, 10240, 1024];
/// The direct I/O threshold applies to the selected block, not just file length.
pub const DIRECT_MIN: [u64; 2] = [10 << 20, 256 << 10];
pub const HISTORY_MAX: usize = 200;
pub const CMD_HISTORY: usize = 20;
pub const COMBO_ITEMS: usize = 20;

/// How numbers, dates and times are written (settings page "Formate").
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Fmt {
    pub thousands: char,
    pub decimal: char,
    pub date_sep: char,
    pub time_sep: char,
    /// 0 day-month-year, 1 month-day-year, 2 year-month-day
    pub order: u8,
    pub century: bool,
    pub h12: bool,
    pub secs: bool,
}

/// A German system.
impl Default for Fmt {
    fn default() -> Fmt {
        Fmt {
            thousands: '.',
            decimal: ',',
            date_sep: '.',
            time_sep: ':',
            order: 0,
            century: true,
            h12: false,
            secs: false,
        }
    }
}

/// Size style 0: plain number with a separator every three digits.
pub fn thousands(n: u64, f: &Fmt) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(f.thousands);
        }
        out.push(c);
    }
    out
}

/// Size style 1: kilobytes, cut off (not rounded).
pub fn size_k(bytes: u64, f: &Fmt) -> String {
    format!("{} k", thousands(bytes / 1024, f))
}

/// Date and time of a list row. `date` is the listing's own text ("dd.mm.yyyy hh:mm"); it is shown
/// as it is when the format asks for nothing else or the entry has no real time stamp.
pub fn date_text(mtime: i64, date: &str, f: &Fmt) -> String {
    let plain = Fmt { thousands: f.thousands, decimal: f.decimal, ..Fmt::default() };
    let d = match crate::fsops::local(mtime) {
        Some(d) if mtime != 0 && *f != plain => d,
        _ => return date.to_string(),
    };
    let year = if f.century { format!("{:04}", d.year()) } else { format!("{:02}", d.year().rem_euclid(100)) };
    let (day, month) = (format!("{:02}", d.day()), format!("{:02}", d.month()));
    let parts = match f.order {
        1 => [month, day, year],
        2 => [year, month, day],
        _ => [day, month, year],
    };
    let (hour, tail) = match (f.h12, d.hour()) {
        (true, h) => ((h + 11) % 12 + 1, if h >= 12 { " PM" } else { " AM" }),
        (_, h) => (h, ""),
    };
    let mut s = format!("{} {hour:02}{}{:02}", parts.join(&f.date_sep.to_string()), f.time_sep, d.minute());
    if f.secs {
        s += &format!("{}{:02}", f.time_sep, d.second());
    }
    s + tail
}

/// Characters a row's date is longer than the plain "dd.mm.yyyy hh:mm".
pub fn date_extra(f: &Fmt) -> usize {
    (f.secs as usize * 3 + f.h12 as usize * 3).saturating_sub(!f.century as usize * 2)
}

/// A folder tab's title: the folder's name, with the drive in front when asked for, cut to `max` characters (0 = no limit).
pub fn tab_title(dir: &std::path::Path, drive: bool, max: usize) -> String {
    let mut s = match dir.file_name() {
        Some(n) if drive && cfg!(windows) => format!("{}:{}", crate::drive_name(dir), n.to_string_lossy()),
        Some(n) => n.text(),
        None => dir.text(),
    };
    if max > 0 && s.chars().count() > max {
        s = s.chars().take(max).collect::<String>() + "..";
    }
    s
}

/// Quick search: does `name` fit what was typed? `begin`: the name must start with it; `end`: the part
/// before the extension must end with it; neither: it may stand anywhere. Case does not count; * and ? stand for
/// any characters and for one.
pub fn quick_match(name: &str, typed: &str, begin: bool, end: bool) -> bool {
    let (n, t) = (name.to_lowercase(), typed.to_lowercase());
    if t.contains(['*', '?']) {
        let pat = format!("{}{t}{}", if begin { "" } else { "*" }, if end { "" } else { "*" });
        let whole = if end { split_name(&n).0 } else { &n };
        return glob(&pat.chars().collect::<Vec<_>>(), &whole.chars().collect::<Vec<_>>());
    }
    (!begin || n.starts_with(&t)) && (!end || split_name(&n).0.ends_with(&t)) && (begin || end || n.contains(&t))
}

/// Size as the list shows it, in the ten styles of the settings window: 0 bytes, 1 kilobytes,
/// then the unit that fits: 2 "x k/M/G", 3 "x.x k/M/G", 4 "x k/M", 5 "x.x k/M", 6 "x k/M/G/T",
/// 7 "x.x k/M/G/T", 8 "x.xx k/M/G", 9 "x.xx k/M/G/T".
pub fn size_text(bytes: u64, fmt: u8, f: &Fmt) -> String {
    let (digits, top) = match fmt {
        0 => return thousands(bytes, f),
        1 => return size_k(bytes, f),
        2 => (0, 3),
        3 => (1, 3),
        4 => (0, 2),
        5 => (1, 2),
        6 => (0, 4),
        7 => (1, 4),
        8 => (2, 3),
        _ => (2, 4),
    };
    // Decimal thresholds choose the unit, binary divisors scale the number.
    let thresholds = [1_000, 1_000_000, 1_000_000_000, 1_000_000_000_000];
    match (1..=top).rev().find(|u| bytes >= thresholds[u - 1]) {
        Some(u) => {
            let n = bytes as f64 / (1u64 << (10 * u)) as f64;
            format!("{n:.digits$} {}", ["k", "M", "G", "T"][u - 1]).replace('.', &f.decimal.to_string())
        }
        None => thousands(bytes, f),
    }
}

/// An old 8.3 name: at most 8 + 3 characters, capital letters only, no blanks.
pub fn old83(name: &str) -> bool {
    let (stem, ext) = name.split_once('.').unwrap_or((name, ""));
    (1..=8).contains(&stem.len())
        && ext.len() <= 3
        && !ext.contains('.')
        && name.bytes().all(|b| b.is_ascii_graphic() && !b.is_ascii_lowercase())
        && name.bytes().any(|b| b.is_ascii_uppercase())
}

/// Name and extension as the list shows and sorts them: cut at the last dot, a leading dot does not count.
pub fn split_name(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(0) => (name, ""),
        Some(i) => (&name[..i], &name[i + 1..]),
        None => (name, ""),
    }
}

// ponytail: Latin-1 accents only; the system's language rules are the upgrade.
fn fold(c: char) -> char {
    match c {
        'à'..='å' => 'a',
        'ç' => 'c',
        'è'..='ë' => 'e',
        'ì'..='ï' => 'i',
        'ñ' => 'n',
        'ò'..='ö' => 'o',
        'ù'..='ü' => 'u',
        'ý' | 'ÿ' => 'y',
        c => c,
    }
}

/// Runs of digits compare as numbers, everything else sign by sign.
fn natural(a: &[u8], b: &[u8]) -> Ordering {
    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        if a[i].is_ascii_digit() && b[j].is_ascii_digit() {
            let run = |s: &[u8], from: usize| {
                let end = from + s[from..].iter().take_while(|c| c.is_ascii_digit()).count();
                let zeros = s[from..end].iter().take_while(|c| **c == b'0').count();
                (from + zeros.min(end - from - 1), end)
            };
            let ((a0, a1), (b0, b1)) = (run(a, i), run(b, j));
            let o = (a1 - a0).cmp(&(b1 - b0)).then_with(|| a[a0..a1].cmp(&b[b0..b1]));
            if o != Ordering::Equal {
                return o;
            }
            (i, j) = (a1, b1);
        } else {
            let order = a[i].to_ascii_lowercase().cmp(&b[j].to_ascii_lowercase());
            if order != Ordering::Equal {
                return order;
            }
            (i, j) = (i + 1, j + 1);
        }
    }
    (a.len() - i).cmp(&(b.len() - j))
}

/// Two names in the order of the settings' sorting method, ignoring case:
/// 0 alphabetical with accents next to their letter, 1 by character code, 2 natural by code, 3 natural alphabetical.
pub fn ci(a: &str, b: &str, method: u8) -> Ordering {
    if a == b {
        return Ordering::Equal;
    }
    // Common case: compare only through the first different byte, without allocating
    // two lowercase strings for every comparison in the sort.
    if a.is_ascii() && b.is_ascii() {
        if method >= 2 {
            let order = natural(a.as_bytes(), b.as_bytes());
            if order != Ordering::Equal {
                return order;
            }
        }
        return a.bytes().map(|x| x.to_ascii_lowercase()).cmp(b.bytes().map(|x| x.to_ascii_lowercase()));
    }
    fn key(s: &str, method: u8) -> impl Iterator<Item = char> + '_ {
        s.chars().flat_map(char::to_lowercase).map(move |c| if method == 0 || method == 3 { fold(c) } else { c })
    }
    let o = if method >= 2 {
        // UTF-8 preserves character order and all numeric runs here are ASCII.
        natural(key(a, method).collect::<String>().as_bytes(), key(b, method).collect::<String>().as_bytes())
    } else {
        key(a, method).cmp(key(b, method))
    };
    o.then_with(|| a.to_lowercase().cmp(&b.to_lowercase()))
}

/// mode: 0 name, 1 extension, 2 size, 3 date, 4 unsorted. `method`: see `ci`.
/// `dirs_like`: folders follow the chosen order too instead of always standing A-Z.
pub fn sort_cmp(a: &Entry, b: &Entry, mode: u8, desc: bool, method: u8, dirs_like: bool) -> Ordering {
    let r = entry_rank(a).cmp(&entry_rank(b));
    if r != Ordering::Equal {
        return r;
    }
    if mode == 4 {
        return a.order.cmp(&b.order);
    }
    if a.is_dir {
        return cmp_folders(a, b, mode, desc, method, dirs_like);
    }
    cmp_files(a, b, mode, desc, method)
}

/// Sort group: ".." first, then folders, then files.
fn entry_rank(e: &Entry) -> u8 {
    if e.name == ".." {
        0
    } else if e.is_dir {
        1
    } else {
        2
    }
}

fn flip(o: Ordering, desc: bool) -> Ordering {
    if desc {
        o.reverse()
    } else {
        o
    }
}

/// Folders: A-Z by full name, never reversed, unless they are sorted like files.
fn cmp_folders(a: &Entry, b: &Entry, mode: u8, desc: bool, method: u8, dirs_like: bool) -> Ordering {
    let by_name = ci(&a.name, &b.name, method).then_with(|| a.name.cmp(&b.name));
    match mode {
        _ if !dirs_like => by_name,
        3 => flip(a.mtime.cmp(&b.mtime), desc).then(by_name),
        2 => by_name,
        _ => flip(by_name, desc),
    }
}

fn cmp_files(a: &Entry, b: &Entry, mode: u8, desc: bool, method: u8) -> Ordering {
    let ci = |a: &str, b: &str| ci(a, b, method);
    if matches!(mode, 2 | 3) {
        let primary = if mode == 2 { a.size.cmp(&b.size) } else { a.mtime.cmp(&b.mtime) };
        if primary != Ordering::Equal {
            return flip(primary, desc);
        }
    }
    let (an, ae) = split_name(&a.name);
    let (bn, be) = split_name(&b.name);
    let by_name = || ci(an, bn).then_with(|| ci(ae, be));
    match mode {
        1 => flip(ci(ae, be).then_with(|| ci(an, bn)).then_with(|| a.name.cmp(&b.name)), desc),
        2 | 3 => by_name(),
        _ => flip(by_name().then_with(|| a.name.cmp(&b.name)), desc),
    }
}

/// Picking the active order flips it; a new order starts descending for size and date.
/// Orders from 10 on are columns of the user's own.
pub fn next_sort(cur: (u8, bool), new: u8) -> (u8, bool) {
    if cur.0 == new {
        (new, !cur.1)
    } else {
        (new, new > 1 && new != 5 && new < 10)
    }
}

fn glob(p: &[char], n: &[char]) -> bool {
    let (mut pi, mut ni, mut star, mut mark) = (0, 0, None, 0);
    while ni < n.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == n[ni]) {
            pi += 1;
            ni += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = ni;
            pi += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ni = mark;
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|c| *c == '*')
}

/// One wildcard entry against one name.
pub fn wild_one(pat: &str, name: &str) -> bool {
    if pat == "*.*" {
        return true;
    }
    let p: Vec<char> = pat.to_lowercase().chars().collect();
    let n: Vec<char> = name.to_lowercase().chars().collect();
    matches_token(&p, &n)
}

fn matches_token(p: &[char], n: &[char]) -> bool {
    if p == ['*', '.', '*'] || glob(p, n) {
        return true;
    }
    if p.ends_with(&['.', '*']) {
        return glob(&p[..p.len() - 2], n);
    }
    if p.ends_with(&['.']) {
        // estimated: an entry ending in a dot means "no extension"
        return !n.contains(&'.') && glob(&p[..p.len() - 1], n);
    }
    false
}

pub fn tokens(s: &str) -> Vec<String> {
    let (mut out, mut cur, mut quoted) = (Vec::new(), String::new(), false);
    for c in s.chars() {
        match c {
            '"' => quoted = !quoted,
            ' ' | ';' if !quoted => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            _ => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// One parsed mask per worker, shared across calls for a directory or search.
/// Only the last pattern is retained. No filenames or match results are cached.
#[derive(Default)]
struct Mask {
    pattern: String,
    include: Vec<Vec<char>>,
    exclude: Vec<Vec<char>>,
}

impl Mask {
    fn new(pattern: &str) -> Self {
        let compile = |s| tokens(s).into_iter().map(|t| t.to_lowercase().chars().collect()).collect();
        let (inc, exc) = pattern.split_once('|').unwrap_or((pattern, ""));
        Self { pattern: pattern.into(), include: compile(inc), exclude: compile(exc) }
    }

    fn matches(&self, name: &str) -> bool {
        let n: Vec<char> = if name.is_ascii() {
            name.bytes().map(|c| c.to_ascii_lowercase() as char).collect()
        } else {
            name.to_lowercase().chars().collect()
        };
        (self.include.is_empty() || self.include.iter().any(|p| matches_token(p, &n)))
            && !self.exclude.iter().any(|p| matches_token(p, &n))
    }
}

/// Full pattern: `include include | exclude exclude`, entries split by space or `;`.
pub fn wild(pat: &str, name: &str) -> bool {
    if pat.is_empty() || pat == "*.*" {
        return true;
    }
    thread_local! {
        static LAST: std::cell::RefCell<Mask> = std::cell::RefCell::default();
    }
    LAST.with_borrow_mut(|mask| {
        if mask.pattern != pat {
            *mask = Mask::new(pat);
        }
        mask.matches(name)
    })
}

/// Status line under a panel. `fixed`: totals to show instead of the list's own.
pub fn footer(
    entries: &crate::listing::Entries,
    de: bool,
    style: u8,
    f: &Fmt,
    count_dirs: bool,
    fixed: Option<(u64, u64, u64)>,
) -> String {
    let (all, (sb, sf, sd)) = entries.counts();
    let (tb, tf, td) = fixed.unwrap_or(all);
    let (files, dirs) = if de { ("Datei(en)", "Verzeichnis(sen)") } else { ("file(s)", "dir(s)") };
    let mut s = format!("{} / {} in {sf} / {tf} {files}", size_text(sb, style, f), size_text(tb, style, f));
    if td > 0 && count_dirs {
        s += &format!(", {sd} / {td} {dirs}");
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_names() {
        for n in ["README.TXT", "A", "AUTOEXEC.BAT", "X1.H"] {
            assert!(old83(n), "{n}");
        }
        for n in ["Readme.TXT", "LONGFILENAME.TXT", "A.HTML", "A B.TXT", "A.B.C", "123.456", ".GIT", ""] {
            assert!(!old83(n), "{n}");
        }
    }

    fn e(name: &str, is_dir: bool, size: u64) -> Entry {
        Entry { name: name.into(), is_dir, size, ..Default::default() }
    }

    #[test]
    fn sizes_match_the_capture() {
        let f = Fmt::default();
        assert_eq!(thousands(112496, &f), "112.496");
        assert_eq!(thousands(999, &f), "999");
        assert_eq!(thousands(1000, &f), "1.000");
        assert_eq!(size_k(112496 + 12288 + 68120, &f), "188 k");
        let big = 5 * (1u64 << 40) + (1 << 39);
        let styles = [
            "6.047.313.952.768",
            "5.905.580.032 k",
            "5632 G",
            "5632,0 G",
            "5767168 M",
            "5767168,0 M",
            "6 T",
            "5,5 T",
            "5632,00 G",
            "5,50 T",
        ];
        for (fmt, want) in styles.iter().enumerate() {
            assert_eq!(size_text(big, fmt as u8, &f), *want);
        }
        assert_eq!(size_text(1536, 3, &f), "1,5 k");
        for fmt in 2..=9 {
            assert_eq!(size_text(999, fmt, &f), "999");
            for (limit, unit) in [(1_000, " k"), (1_000_000, " M"), (1_000_000_000, " G"), (1_000_000_000_000, " T")] {
                if unit == " G" && matches!(fmt, 4 | 5) || unit == " T" && !matches!(fmt, 6 | 7 | 9) {
                    continue;
                }
                assert!(!size_text(limit - 1, fmt, &f).ends_with(unit));
                assert!(size_text(limit, fmt, &f).ends_with(unit));
            }
        }
        assert_eq!(size_text(1023, 3, &f), "1,0 k");
        let us = Fmt { thousands: ',', decimal: '.', ..f };
        assert_eq!(size_text(1536, 3, &us), "1.5 k");
        assert_eq!(size_text(1234567, 0, &us), "1,234,567");
        let mut v =
            vec![e("appverifUI.dll", false, 112496), e("DumpStack.log", false, 12288), e("vfcompat.dll", false, 68120)];
        v.extend((0..11).map(|i| e(&format!("d{i}"), true, 0)));
        let v = v.into();
        assert_eq!(footer(&v, true, 1, &f, true, None), "0 k / 188 k in 0 / 3 Datei(en), 0 / 11 Verzeichnis(sen)");
        assert_eq!(footer(&v, true, 0, &f, false, None), "0 / 192.904 in 0 / 3 Datei(en)");
    }

    #[test]
    fn dates_follow_the_format() {
        let t = crate::fsops::local_stamp(2024, 3, 9, 15, 4, 5);
        let f = Fmt::default();
        let d = |f: Fmt| date_text(t, "09.03.2024 15:04", &f);
        assert_eq!(d(f), "09.03.2024 15:04");
        assert_eq!(d(Fmt { order: 1, date_sep: '/', ..f }), "03/09/2024 15:04");
        assert_eq!(d(Fmt { order: 2, date_sep: '-', century: false, ..f }), "24-03-09 15:04");
        assert_eq!(d(Fmt { h12: true, secs: true, time_sep: '.', ..f }), "09.03.2024 03.04.05 PM");
        for (hour, want) in [(0, "12:30 AM"), (11, "11:30 AM"), (12, "12:30 PM"), (23, "11:30 PM")] {
            let t = crate::fsops::local_stamp(2024, 3, 9, hour, 30, 0);
            assert_eq!(date_text(t, "", &Fmt { h12: true, ..f }), format!("09.03.2024 {want}"));
        }
        // no time stamp (an archive's implied folder): the listing's text stays
        assert_eq!(date_text(0, "", &Fmt { order: 2, ..f }), "");
    }

    #[test]
    fn quick_search_and_tab_titles() {
        assert!(quick_match("Readme.txt", "rea", true, false));
        assert!(!quick_match("Readme.txt", "adm", true, false));
        assert!(quick_match("Readme.txt", "adm", false, false));
        assert!(quick_match("Readme.txt", "me", false, true));
        assert!(!quick_match("Readme.txt", "txt", false, true));
        assert!(quick_match("aba.txt", "a", true, true));
        assert!(!quick_match("ab.txt", "a", true, true));
        let f = Fmt::default();
        assert_eq!(date_extra(&f), 0);
        assert_eq!(date_extra(&Fmt { secs: true, h12: true, ..f }), 6);
        assert_eq!(date_extra(&Fmt { century: false, ..f }), 0);
        let d = std::path::Path::new("some").join("long folder");
        assert_eq!(tab_title(&d, false, 0), "long folder");
        assert_eq!(tab_title(&d, false, 4), "long..");
    }

    #[test]
    fn names_split_like_the_list() {
        assert_eq!(split_name("a.b.txt"), ("a.b", "txt"));
        assert_eq!(split_name(".gitignore"), (".gitignore", ""));
        assert_eq!(split_name("DumpStack"), ("DumpStack", ""));
    }

    #[test]
    fn sorting_rules() {
        let mut v =
            [e("b.txt", false, 5), e("Zeta", true, 0), e("a.txt", false, 9), e("alpha", true, 0), e("..", true, 0)];
        v.sort_by(|a, b| sort_cmp(a, b, 0, true, 0, false));
        let names: Vec<_> = v.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["..", "alpha", "Zeta", "b.txt", "a.txt"]); // folders stay A-Z
        v.sort_by(|a, b| sort_cmp(a, b, 2, true, 0, false));
        assert_eq!(v[3].name, "a.txt"); // biggest first
        v.sort_by(|a, b| sort_cmp(a, b, 0, true, 0, true));
        assert_eq!(v[1].name, "Zeta"); // folders like files: Z-A as well
                                       // the four sorting methods
        let order = |names: [&str; 4], method| {
            let mut v = names.to_vec();
            v.sort_by(|a, b| ci(a, b, method));
            v.join(" ")
        };
        assert_eq!(order(["z", "ä", "b", "a"], 0), "a ä b z");
        assert_eq!(order(["z", "ä", "b", "a"], 1), "a b z ä");
        assert_eq!(order(["a10", "a9", "A2", "a010"], 1), "a010 a10 A2 a9");
        assert_eq!(order(["a10", "a9", "A2", "a010"], 2), "A2 a9 a010 a10");
        assert_eq!(order(["ä2", "b1", "a10", "ä1"], 3), "ä1 ä2 a10 b1");
        assert_eq!(order(["Ö10", "o0002", "Ö1", "o2"], 3), "Ö1 o0002 o2 Ö10");
        assert_eq!(order(["日10", "a", "日2", "Á"], 2), "a Á 日2 日10");
        assert_eq!(next_sort((0, false), 0), (0, true));
        assert_eq!(next_sort((0, false), 1), (1, false));
        assert_eq!(next_sort((0, false), 2), (2, true));
        assert_eq!(next_sort((0, false), 3), (3, true));
    }

    #[test]
    fn wildcard_rules() {
        assert!(wild("*.*", "noext"));
        assert!(wild("*.TXT", "a.txt"));
        assert!(!wild("*.txt", "a.doc"));
        assert!(wild("abc.*", "abc"));
        assert!(wild("a?c*", "abcdef"));
        assert!(wild("*.txt;*.doc", "a.doc"));
        assert!(wild("*.txt *.doc", "a.doc"));
        assert!(!wild("*.* | *.bak", "a.bak"));
        assert!(wild("| *.bak", "a.txt"));
        assert!(wild("\"my file.*\"", "my file.txt"));
        assert!(wild("*.", "README"));
        assert!(!wild("*.", "a.txt"));
        assert!(wild("*a*b*", "xxaxxbxx"));
        assert!(!wild("*a*b", "xxaxxbxx"));
        for pat in ["?.txt|x.*", "*.zip", "?.txt|x.*"] {
            assert_eq!(wild(pat, "Ä.TXT"), pat != "*.zip");
            assert!(!wild(pat, "X.txt"));
        }
    }
}
