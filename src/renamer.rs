//! The multi-rename tool (Ctrl+M): the name and extension masks, search and replace, case, the
//! counter, saved settings, the list of files, the run with its undo and the result list.
//! `new_name` reads the masks for one file; the window draws the list and calls the engine.
use super::{conf, ctl, egui, pos2, props, tr, App, Dlg, HashMap, Out, Panel, Path, PathBuf, Rect};
use crate::more::Tip as _;
use crate::raw::{self, At, Raw};
use crate::{extra, form, fsops, mech, more, tools};
use chrono::TimeZone;
use rust_bausteine::look::{self, step};
use std::cell::RefCell;
use std::collections::HashSet;
use std::fmt::Write as _;
use std::io::Write as _;
use std::rc::Rc;
use std::sync::{atomic::Ordering, Mutex};
use std::time::UNIX_EPOCH;
use std::{fs, io};

/// The options of the tool as the window keeps them, and as the saved settings hold them.
#[derive(Clone, PartialEq, Debug)]
pub struct Rule {
    /// mask for the name
    pub name: String,
    /// mask for the extension
    pub ext: String,
    /// search terms separated by `|` ("" = off)
    pub find: String,
    /// replacements for the terms, separated by `|`
    pub replace: String,
    /// index of the case entry: 0 unchanged, 1 all lower, 2 all upper, 3 first letter upper,
    /// 4 first letter of each word upper, 5 English title rules
    pub case: usize,
    pub start: u32,
    pub step: u32,
    /// digits of the counter, 1 to 10; 0 = as many as the last number has
    pub digits: u8,
    /// the counter counts letters (a, b, c ...) instead of numbers
    pub letters: bool,
    /// "^": upper and lower case must match
    pub match_case: bool,
    /// "1x": only the first match is replaced
    pub once: bool,
    /// "[E]": the search works in the extension too
    pub in_ext: bool,
    pub regex: bool,
    /// "Subst.": with RegEx only the matched part is replaced, else the whole name
    pub subst: bool,
    /// the second and later files that get one name get a counter: `name-2.ext`
    pub number_dupes: bool,
}

impl Default for Rule {
    fn default() -> Rule {
        Rule {
            name: "[N]".into(),
            ext: "[E]".into(),
            find: String::new(),
            replace: String::new(),
            case: 0,
            start: 1,
            step: 1,
            digits: 1,
            letters: false,
            match_case: false,
            once: false,
            in_ext: true,
            regex: false,
            subst: false,
            number_dupes: false,
        }
    }
}

/// What a mask reads from one file.
pub struct Src<'a> {
    /// the folder of the file
    pub dir: &'a Path,
    /// the name now, with extension
    pub name: &'a str,
    /// time stamp, seconds since 1970
    pub mtime: i64,
    pub size: u64,
    pub is_dir: bool,
    /// position in the list (the counter counts from here) and how many files the list has
    pub index: usize,
    pub total: usize,
    /// milliseconds of `mtime` where they are known; None = the file is asked when a mask wants them
    pub ms: Option<u32>,
    /// the text of the clipboard for [X]; empty when there is none
    pub clip: &'a str,
}

/// How the text of a mask is written: as typed, upper, lower, or the first letter of each word upper.
#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Keep,
    Upper,
    Lower,
    Words,
}

/// Adds `text` in the case of the moment; `word` = the last character was a letter or digit.
fn push(out: &mut String, text: &str, mode: Mode, word: &mut bool) {
    for c in text.chars() {
        let alnum = c.is_alphanumeric();
        match mode {
            Mode::Keep => out.push(c),
            Mode::Upper => out.extend(c.to_uppercase()),
            Mode::Lower => out.extend(c.to_lowercase()),
            Mode::Words if alnum && !*word => out.extend(c.to_uppercase()),
            Mode::Words => out.push(c),
        }
        *word = alnum;
    }
}

/// The part of `text` that `spec` picks. A place is a number, with a minus counted from the end:
/// `2` one character, `2-5` and `2--3` from one place to another, `2-` and `-5-` to the end, `2,3`
/// and `-5,3` that many characters. In front of it a `0` or a space fills a short text up from the left.
/// None when the spec does not parse.
fn part(text: &str, spec: &str) -> Option<String> {
    if spec.is_empty() {
        return Some(text.into());
    }
    let b = spec.as_bytes();
    let pad = (b[0] == b' ' || (b[0] == b'0' && b.get(1).is_some_and(u8::is_ascii_digit))).then_some(b[0] as char);
    let chars: Vec<char> = text.chars().collect();
    let len = chars.len() as i64;
    let place = |s: &str| {
        let sign = s.starts_with('-') as usize;
        let end = s[sign..].find(|c: char| !c.is_ascii_digit()).map_or(s.len(), |e| e + sign);
        // more digits than a name can have characters are no place
        let n: i32 = s[sign..end].parse().ok()?;
        Some((i64::from(n), sign == 1, s[end..].to_string()))
    };
    let (a, from_end, tail) = place(&spec[pad.is_some() as usize..])?;
    let from = if from_end { len - a + 1 } else { a.max(1) };
    let to = match (tail.as_str(), tail.strip_prefix(','), tail.strip_prefix('-')) {
        ("", ..) => from,
        ("-", ..) => len,
        (_, Some(n), _) => from.max(1) + i64::from(n.parse::<u16>().ok()?) - 1,
        (_, _, Some(b)) => match place(b)? {
            (b, back, rest) if rest.is_empty() => {
                if back || from_end {
                    len - b + 1
                } else {
                    b
                }
            }
            _ => return None,
        },
        _ => return None,
    };
    let picked = chars.iter().zip(1..).filter(|(_, i)| (from..=to).contains(i)).map(|(c, _)| *c);
    let mut out: String = picked.collect();
    if let Some(p) = pad {
        let missing = (to - from + 1).clamp(0, 255) as usize;
        out = std::iter::repeat_n(p, missing.saturating_sub(out.chars().count())).collect::<String>() + &out;
    }
    Some(out)
}

/// A counter: the first number, how much is added after how many files, the digits (0 = as many as
/// the last number has), or letters (a, b, ... z, aa ...).
struct Counter {
    start: u64,
    step: u64,
    every: u64,
    digits: u8,
    letters: bool,
}

impl Counter {
    fn of(rule: &Rule) -> Counter {
        Counter {
            start: rule.start.into(),
            step: rule.step.into(),
            every: 1,
            digits: rule.digits,
            letters: rule.letters,
        }
    }

    /// The counter written into a mask, `[C10+5:3]`: start, step, digits. The start may be letters,
    /// the step a fraction (`1/100`: one more after every 100 files), the digits `a` for letters.
    /// Missing parts are 1.
    fn inline(spec: &str) -> Option<Counter> {
        let (head, digits) = spec.split_once(':').unwrap_or((spec, "1"));
        let (start, step) = head.split_once('+').unwrap_or((head, "1"));
        let (step, every) = step.split_once('/').unwrap_or((step, "1"));
        let word = !start.is_empty() && start.len() <= 8 && start.bytes().all(|b| b.is_ascii_lowercase());
        let start = match start {
            "" => 1,
            w if word => w.bytes().fold(0, |v, b| v * 26 + u64::from(b - b'a') + 1),
            n => n.parse().ok()?,
        };
        let letters = word || digits == "a";
        let digits = if letters { 1 } else { digits.parse::<u8>().ok().filter(|d| *d <= 10)? };
        Some(Counter {
            start,
            step: step.parse().ok()?,
            every: every.parse().ok().filter(|e| *e > 0)?,
            digits,
            letters,
        })
    }

    fn value(&self, n: usize) -> u64 {
        self.start.saturating_add((n as u64).saturating_mul(self.step) / self.every)
    }

    /// The counter of the `n`-th file of `total`.
    fn text(&self, n: usize, total: usize) -> String {
        let v = self.value(n);
        if !self.letters {
            let digits = match self.digits {
                0 => self.value(total.saturating_sub(1)).to_string().len(),
                d => d.into(),
            };
            return format!("{v:0digits$}");
        }
        let (mut v, mut s) = (v.max(1), Vec::new());
        while v > 0 {
            v -= 1;
            s.insert(0, (b'a' + (v % 26) as u8) as char);
            v /= 26;
        }
        s.into_iter().collect()
    }
}

/// A count with the digits the counter field asks for; 0 digits = as many as the number has.
fn count_text(n: u64, digits: u8) -> String {
    let width = if digits == 0 { n.to_string().len() } else { digits.into() };
    format!("{n:0width$}")
}

/// The milliseconds of the file's time stamp; the listing keeps seconds only, so the file is asked. 0 when it is gone.
fn millis(src: &Src) -> u32 {
    fs::metadata(src.dir.join(src.name))
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.subsec_millis())
}

/// `text` as a part of a name: what would lead into another folder or cannot be in a name becomes `_`.
fn clean(text: &str) -> String {
    let bad = if cfg!(windows) { "/\\:*?\"<>|" } else { "/" };
    text.chars().map(|c| if bad.contains(c) || c.is_control() { '_' } else { c }).collect()
}

/// The text of the clipboard as a part of a name, on every system without what Windows forbids in one:
/// each run of line breaks and each other bad character becomes `_`. More than a name can hold is cut.
fn clip_text(text: &str) -> String {
    let lines: Vec<&str> = text.split(['\r', '\n']).filter(|l| !l.is_empty()).collect();
    let bad = |c: char| c.is_control() || "/\\:*?\"<>|".contains(c);
    lines.join("_").chars().take(300).map(|c| if bad(c) { '_' } else { c }).collect()
}

/// `[=intern.<Property>]`: the value of a property of the file (the names of `props::PROPS`, English or German).
fn property(spec: &str, src: &Src) -> Option<String> {
    let (who, name) = spec.split_once('.')?;
    if who != props::SOURCE {
        return None;
    }
    let i =
        props::PROPS.iter().position(|p| p.en == name).or_else(|| props::PROPS.iter().position(|p| p.de == name))?;
    let path = src.dir.at(src.name);
    let Ok(md) = fs::metadata(&path) else {
        return Some(String::new());
    };
    Some(clean(&props::get(i, &path, &md, &mut props::Cx::default()).text))
}

/// `1_2-5`: the name of the folder `n` levels above the file (0 = its own), or with a plus the `n`-th
/// folder of the path from the left (0 = the drive), and a part of that name.
fn folder(dir: &Path, spec: &str) -> Option<String> {
    let (n, range) = spec.split_once('_').unwrap_or((spec, ""));
    let names: Vec<String> = dir
        .components()
        .filter(|c| !matches!(c, std::path::Component::RootDir))
        .map(|c| c.as_os_str().text().replace([':', '\\'], ""))
        .collect();
    let at: usize = n.trim_start_matches('+').parse().ok()?;
    let i = if n.starts_with('+') { at } else { names.len().wrapping_sub(at + 1) };
    part(names.get(i).map_or("", |s| s), range)
}

/// When a photo was taken: the earliest time stamp its camera data hold.
// ponytail: looks for the text of the time stamps in the first 256 KB instead of reading the tables
// of the camera data; a video has none of this text
fn taken(path: &Path) -> Option<i64> {
    use std::io::Read;
    let mut head = Vec::new();
    fs::File::open(path).ok()?.take(256 << 10).read_to_end(&mut head).ok()?;
    let is_tiff = head.starts_with(b"II*\0") || head.starts_with(b"MM\0*");
    let start = if is_tiff { 0 } else { head.windows(6).position(|w| w == b"Exif\0\0")? };
    static STAMP: std::sync::LazyLock<Option<regex::bytes::Regex>> =
        std::sync::LazyLock::new(|| regex::bytes::Regex::new(r"[12]\d{3}:[01]\d:[0-3]\d [0-2]\d:[0-5]\d:[0-5]\d").ok());
    let first = STAMP.as_ref()?.find_iter(&head[start..]).map(|m| m.as_bytes()).min()?;
    let t = chrono::NaiveDateTime::parse_from_str(std::str::from_utf8(first).ok()?, "%Y:%m:%d %H:%M:%S").ok()?;
    Some(chrono::Local.from_local_datetime(&t).earliest()?.timestamp())
}

/// The time stamp `at`, `n` units later: s, m, h, D, M or Y.
fn later(at: i64, n: i64, unit: &str) -> Option<i64> {
    use chrono::{Months, TimeDelta};
    let d = chrono::Local.timestamp_opt(at, 0).single()?;
    let months = |n: i64| {
        let m = Months::new(u32::try_from(n.unsigned_abs()).ok()?);
        if n < 0 {
            d.checked_sub_months(m)
        } else {
            d.checked_add_months(m)
        }
    };
    let to = match unit {
        "s" => d.checked_add_signed(TimeDelta::try_seconds(n)?),
        "m" => d.checked_add_signed(TimeDelta::try_minutes(n)?),
        "h" => d.checked_add_signed(TimeDelta::try_hours(n)?),
        "D" => d.checked_add_signed(TimeDelta::try_days(n)?),
        "M" => months(n),
        _ => months(n.checked_mul(12)?),
    };
    Some(to?.timestamp())
}

/// `[T1]` the time stamp of the file, `[T2]` and `[T3]` now, `[T4]` when a photo was taken; `[T1+90m]` is
/// moved. Outer None = no such placeholder, inner None = the file has no such time. With the time come its
/// milliseconds; None = the file is asked for them.
fn source(t: &str, src: &Src) -> Option<(Option<i64>, Option<u32>)> {
    let (which, shift) = t.split_at(t.find(['+', '-']).unwrap_or(t.len()));
    let mut ms = Some(0);
    let at = match which {
        "T1" => {
            ms = src.ms;
            Some(src.mtime)
        }
        "T2" | "T3" => {
            let now = chrono::Local::now();
            ms = Some(now.timestamp_subsec_millis());
            Some(now.timestamp())
        }
        "T4" => {
            // the list is worked out again with every letter typed: the files are read once
            thread_local! {
                static SEEN: RefCell<HashMap<(PathBuf, i64), Option<i64>>> = RefCell::default();
            }
            let path = src.dir.at(src.name);
            SEEN.with_borrow_mut(|m| *m.entry((path, src.mtime)).or_insert_with_key(|k| taken(&k.0)))
        }
        _ => return None,
    };
    if shift.is_empty() {
        return Some((at, ms));
    }
    let unit = &shift[shift.char_indices().last()?.0..];
    if !["s", "m", "h", "D", "M", "Y"].contains(&unit) {
        return None;
    }
    let n = shift[..shift.len() - unit.len()].parse().ok()?;
    Some((at.and_then(|at| later(at, n, unit)), ms))
}

/// The code of the milliseconds, always three digits.
const MILLIS: &str = "%3f";

/// The time stamp in `fmt` (chrono's strftime codes); None when the format is invalid.
/// An unreadable time stamp gives an empty text.
fn date_text(time: i64, ms: u32, fmt: &str) -> Option<String> {
    let mut s = String::new();
    if let Some(d) = chrono::Local.timestamp_opt(time, ms * 1_000_000).single() {
        write!(s, "{}", d.format(fmt)).ok()?;
    }
    Some(s)
}

/// `%NAME%` in the text between the placeholders becomes the value of that environment variable. An
/// unknown name stays as typed.
fn env_vars(text: &str) -> std::borrow::Cow<'_, str> {
    static NAME: std::sync::LazyLock<Option<regex::Regex>> =
        std::sync::LazyLock::new(|| regex::Regex::new(r"%(\w+)%").ok());
    let value = |c: &regex::Captures| std::env::var(&c[1]).unwrap_or_else(|_| c[0].to_string());
    NAME.as_ref().map_or(text.into(), |re| re.replace_all(text, value))
}

/// The date and time letters of the masks with their strftime codes.
const TIMES: [(char, &str); 11] = [
    ('Y', "%Y"),
    ('y', "%y"),
    ('M', "%m"),
    ('D', "%d"),
    ('h', "%H"),
    ('H', "%I"),
    ('i', "%P"),
    ('m', "%M"),
    ('s', "%S"),
    ('v', MILLIS),
    // a space between two of them, as in [YMD hms]
    (' ', " "),
];

/// What the masks of one file read from and what their switches have set.
struct Fill<'a> {
    src: &'a Src<'a>,
    rule: &'a Rule,
    base: &'a str,
    ext: &'a str,
    /// the time the date placeholders write, and its milliseconds (None = the file is asked)
    time: i64,
    ms: Option<u32>,
    /// a time was asked for that the file does not have: it keeps its name
    missing: bool,
}

impl Fill<'_> {
    /// The time of the moment in `fmt`; only a format with milliseconds may ask the file for them.
    fn date(&self, fmt: &str) -> Option<String> {
        let ms = if fmt.contains(MILLIS) { self.ms.unwrap_or_else(|| millis(self.src)) } else { 0 };
        date_text(self.time, ms, fmt)
    }

    /// What a placeholder `[t]` gives (without the brackets); None = not a placeholder.
    fn token(&mut self, t: &str) -> Option<String> {
        match t {
            "d" => return self.date("%d.%m.%Y"),
            "t" => return self.date("%H.%M.%S"),
            // "a" or "p" of am and pm
            "i1" => return self.date("%P").map(|s| s.chars().take(1).collect()),
            "S" => return Some(self.src.size.to_string()),
            "c" | "c1" => return Some(self.src.total.to_string()),
            "c2" => return Some(count_text(self.src.total as u64, self.rule.digits)),
            "c3" => return Some(Counter::of(self.rule).text(self.src.total.saturating_sub(1), self.src.total)),
            // without text on the clipboard [X] keeps the name, [X+] gives nothing
            "X" | "X+" => {
                let text = clip_text(self.src.clip);
                self.missing |= t == "X" && text.is_empty();
                return Some(text);
            }
            "I" => return Some(String::new()),
            _ => {}
        }
        // [T:fmt] is any strftime text, e.g. [T:%Y%m%d_%H%M]; an invalid format stays as typed
        if let Some(f) = t.strip_prefix("T:") {
            return self.date(f);
        }
        if let Some((at, ms)) = source(t, self.src) {
            self.missing |= at.is_none();
            (self.time, self.ms) = (at.unwrap_or(self.time), ms);
            return Some(String::new());
        }
        let codes: Option<Vec<&str>> =
            t.chars().map(|c| TIMES.iter().find(|x| x.0 == c && !t.starts_with(' ')).map(|x| x.1)).collect();
        if let Some(codes) = codes.filter(|c| !c.is_empty()) {
            return self.date(&codes.join("-").replace("- -", "_"));
        }
        self.name_part(t)
    }

    fn name_part(&self, t: &str) -> Option<String> {
        let first = t.chars().next()?;
        let rest = &t[first.len_utf8()..];
        match first {
            '=' => property(rest, self.src),
            'N' => part(self.base, rest),
            'E' => part(self.ext, rest),
            'A' if self.ext.is_empty() => part(self.base, rest),
            'A' => part(&format!("{}.{}", self.base, self.ext), rest),
            'P' => folder(self.src.dir, &format!("0_{rest}")),
            'G' => folder(self.src.dir, &format!("1_{rest}")),
            'B' => folder(self.src.dir, rest),
            '%' => {
                let (name, range) = rest.split_once('%')?;
                part(&std::env::var(name).ok()?, range)
            }
            'C' if rest.is_empty() => Some(Counter::of(self.rule).text(self.src.index, self.src.total)),
            'C' => Some(Counter::inline(rest)?.text(self.src.index, self.src.total)),
            _ => None,
        }
    }

    /// The mask with its placeholders filled in. `[U]` `[L]` `[F]` `[n]` switch the case
    /// of the text from there on; `[[]` and `[]]` are brackets.
    fn expand(&mut self, mask: &str) -> String {
        let (mut out, mut mode, mut word) = (String::new(), Mode::Keep, false);
        let mut rest = mask;
        while let Some(i) = rest.find('[') {
            push(&mut out, &env_vars(&rest[..i]), mode, &mut word);
            let after = &rest[i + 1..];
            // where the placeholder ends and what it gives; one that is unknown stays as typed
            let (end, text) = match after.find(']') {
                _ if after.starts_with("[]") => (2, Some("[".into())),
                _ if after.starts_with("]]") => (2, Some("]".into())),
                Some(j) => match &after[..j] {
                    m @ ("U" | "L" | "F" | "n") => {
                        mode = match m {
                            "U" => Mode::Upper,
                            "L" => Mode::Lower,
                            "F" => Mode::Words,
                            _ => Mode::Keep,
                        };
                        (j + 1, Some(String::new()))
                    }
                    t => (j + 1, self.token(t)),
                },
                None => (0, None),
            };
            push(&mut out, text.as_deref().unwrap_or("["), mode, &mut word);
            rest = if text.is_some() { &after[end..] } else { after };
        }
        push(&mut out, &env_vars(rest), mode, &mut word);
        out
    }
}

/// The replacement of a regular expression match: `$1` groups as usual, and `\U`, `\L` switch
/// the text that follows to upper or lower case, `\E` ends the switch.
fn expand_case(c: &regex::Captures, tpl: &str) -> String {
    let mut out = String::new();
    let (mut mode, mut from, mut i) = (Mode::Keep, 0, 0);
    let b = tpl.as_bytes();
    while i < b.len() {
        if b[i] == b'\\' && matches!(b.get(i + 1), Some(b'U' | b'L' | b'E')) {
            push_expanded(&mut out, c, &tpl[from..i], mode);
            mode = match b[i + 1] {
                b'U' => Mode::Upper,
                b'L' => Mode::Lower,
                _ => Mode::Keep,
            };
            i += 2;
            from = i;
        } else {
            i += 1;
        }
    }
    push_expanded(&mut out, c, &tpl[from..], mode);
    out
}

fn push_expanded(out: &mut String, c: &regex::Captures, piece: &str, mode: Mode) {
    let mut s = String::new();
    c.expand(piece, &mut s);
    push(out, &s, mode, &mut false);
}

/// Search and replace on one part of the new name. Plain terms are one alternation, so a
/// replacement never meets the next term (`a|b` with `b|a` swaps them).
fn search(s: &str, rule: &Rule) -> String {
    if rule.find.is_empty() {
        return s.into();
    }
    let flag = if rule.match_case { "" } else { "(?i)" };
    let limit = if rule.once { 1 } else { 0 };
    if rule.regex {
        let Ok(re) = regex::Regex::new(&format!("{flag}{}", rule.find)) else {
            return s.into();
        };
        if !rule.subst {
            // the whole part becomes the replacement of the first match
            return match re.captures(s) {
                Some(c) => expand_case(&c, &rule.replace),
                None => s.into(),
            };
        }
        return re.replacen(s, limit, |c: &regex::Captures| expand_case(c, &rule.replace)).into_owned();
    }
    let terms: Vec<(usize, &str)> = rule.find.split('|').enumerate().filter(|(_, t)| !t.is_empty()).collect();
    if terms.is_empty() {
        return s.into();
    }
    let reps: Vec<&str> = rule.replace.split('|').collect();
    let pat = terms.iter().map(|(_, t)| format!("({})", regex::escape(t))).collect::<Vec<_>>().join("|");
    let Ok(re) = regex::Regex::new(&format!("{flag}{pat}")) else {
        return s.into();
    };
    re.replacen(s, limit, |c: &regex::Captures| {
        let hit = (0..terms.len()).find(|k| c.get(k + 1).is_some());
        hit.map_or(String::new(), |k| reps.get(terms[k].0).copied().unwrap_or("").to_string())
    })
    .into_owned()
}

/// Upper case first letter, the rest lower case.
fn cap(w: &str) -> String {
    let mut c = w.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + &c.as_str().to_lowercase()).unwrap_or_default()
}

/// The words of `s` capitalised; with `title` the small words stay lower case except at the start.
fn words(s: &str, title: bool) -> String {
    const SMALL: [&str; 18] = [
        "a", "an", "and", "as", "at", "but", "by", "for", "from", "in", "nor", "of", "on", "or", "the", "to", "up",
        "with",
    ];
    // segments: runs of letters/digits (words) and of everything else
    let mut segs: Vec<(String, bool)> = Vec::new();
    for c in s.chars() {
        let w = c.is_alphanumeric();
        match segs.last_mut() {
            Some((t, k)) if *k == w => t.push(c),
            _ => segs.push((c.to_string(), w)),
        }
    }
    let mut n = 0;
    segs.iter()
        .map(|(t, w)| {
            if !*w {
                return t.clone();
            }
            n += 1;
            let low = t.to_lowercase();
            if title && n > 1 && SMALL.contains(&low.as_str()) {
                low
            } else {
                cap(t)
            }
        })
        .collect()
}

/// The case entry of the window, applied to the whole new name (the extension goes lower case with the title entries).
fn case(s: &str, mode: usize) -> String {
    match mode {
        1 => s.to_lowercase(),
        2 => s.to_uppercase(),
        3..=5 => {
            let f = |n: &str| match mode {
                3 => cap(n),
                4 => words(n, false),
                _ => words(n, true),
            };
            match mech::split_name(s) {
                (n, e) if !e.is_empty() => format!("{}.{}", f(n), e.to_lowercase()),
                _ => f(s),
            }
        }
        _ => s.into(),
    }
}

/// The new name of one file; it keeps its name when it lacks what the masks ask for.
pub fn new_name(rule: &Rule, src: &Src) -> String {
    made_name(rule, src).unwrap_or_else(|| src.name.into())
}

/// The name the masks make: masks, then search and replace, then the case entry. None = the file lacks what
/// they ask for (no photo for [T4], no text on the clipboard for [X]).
pub fn made_name(rule: &Rule, src: &Src) -> Option<String> {
    // [I]: the name of a folder has no extension
    let whole = src.is_dir && rule.name.contains("[I]");
    let (base, ext) = if whole { (src.name, "") } else { mech::split_name(src.name) };
    let mut fill = Fill { src, rule, base, ext, time: src.mtime, ms: src.ms, missing: false };
    let nm = fill.expand(&rule.name);
    let ex = fill.expand(&rule.ext);
    if fill.missing {
        return None;
    }
    // with [E] the search sees "name.ext" as one text, so a term may span the dot
    let s = if rule.in_ext {
        search(&if ex.is_empty() { nm } else { format!("{nm}.{ex}") }, rule)
    } else {
        let n = search(&nm, rule);
        if ex.is_empty() {
            n
        } else {
            format!("{n}.{ex}")
        }
    };
    Some(case(&s, rule.case))
}

/// Why the search cannot run (the regular expression does not compile), in words.
pub fn rule_error(rule: &Rule, de: bool) -> Option<String> {
    if !rule.regex || rule.find.is_empty() {
        return None;
    }
    let flag = if rule.match_case { "" } else { "(?i)" };
    regex::Regex::new(&format!("{flag}{}", rule.find)).err().map(|e| {
        let why = e.to_string().replace('\n', " ");
        format!("{}: {why}", tr(de, "Ungültiger regulärer Ausdruck", "Invalid regular expression"))
    })
}

/// The characters that separate folders in a new name: `/` everywhere, `\` too on Windows only.
fn separators() -> &'static [char] {
    if cfg!(windows) {
        &['/', '\\']
    } else {
        &['/']
    }
}

/// True for names the file system cannot hold. A new name may go into subfolders with a separator,
/// so every part is checked on its own: no empty part, no `.` or `..` (which would leave the folder).
pub fn bad_name(n: &str) -> bool {
    n.is_empty() || n.split(separators()).any(bad_part)
}

/// One part of a name. Windows refuses more characters, a trailing dot or space and device names
/// (CON, COM1 ...); Linux only takes the separator and NUL out.
fn bad_part(p: &str) -> bool {
    if p.is_empty() || p == "." || p == ".." || p.contains('\0') {
        return true;
    }
    if !cfg!(windows) {
        return false;
    }
    let stem = p.split('.').next().unwrap_or("").to_ascii_uppercase();
    let b = stem.as_bytes();
    let device = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (b.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && b[3].is_ascii_digit()
            && b[3] != b'0');
    p.ends_with(['.', ' ']) || device || p.contains(|c: char| c.is_control() || ":*?\"<>|".contains(c))
}

/// The key that tells two file names apart: the full path, without case on Windows only.
fn target_key(dir: &Path, n: &str) -> String {
    path_key(&dir.at(n))
}

fn path_key(p: &Path) -> String {
    let full: PathBuf = p.components().collect();
    if cfg!(windows) {
        full.text().to_lowercase()
    } else {
        full.text()
    }
}

/// The second, third ... file that gets a name already given to an earlier one gets a counter:
/// `name-2.ext`. Names taken by a file of the list or outside it are skipped.
fn number_dupes(items: &[Item], news: &mut [String], in_use: &mut dyn FnMut(&Path, &str) -> bool) {
    let mut count: HashMap<String, usize> = HashMap::new();
    for (it, n) in items.iter().zip(news.iter()) {
        *count.entry(target_key(&it.dir, n)).or_default() += 1;
    }
    let mut taken: HashSet<String> = items.iter().map(|it| target_key(&it.dir, &it.name)).collect();
    taken.extend(count.keys().cloned());
    // per name given more than once: the counter its next file starts with
    let mut next: HashMap<String, usize> = HashMap::new();
    for (it, n) in items.iter().zip(news.iter_mut()) {
        let k = target_key(&it.dir, n);
        if count[&k] < 2 {
            continue;
        }
        let Some(no) = next.get_mut(&k) else {
            next.insert(k, 2);
            continue;
        };
        let (base, ext) = mech::split_name(n);
        let (base, ext) = (base.to_string(), ext.to_string());
        loop {
            let cand = if ext.is_empty() { format!("{base}-{no}") } else { format!("{base}-{no}.{ext}") };
            let ck = target_key(&it.dir, &cand);
            *no += 1;
            if !taken.contains(&ck) && !in_use(&it.dir.at(&cand), &ck) {
                taken.insert(ck);
                *n = cand;
                break;
            }
        }
    }
}

/// One file of the list: the folder it is in, its name now, size and time.
#[derive(Clone, PartialEq, Debug)]
pub struct Item {
    pub dir: PathBuf,
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
    pub mtime: i64,
    /// position in the listing when the window opened (the reload button goes back to it)
    pub ord: usize,
}

impl Item {
    fn path(&self) -> PathBuf {
        self.dir.at(&self.name)
    }

    /// The file is at `path` now, maybe in another folder.
    fn put(&mut self, path: &Path) {
        self.dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
        self.name = base_name(path);
    }
}

/// The files of a panel named in `names`. A branch-view name carries its folder, so each file
/// stays in its own folder.
pub fn items(p: &Panel, names: &[String]) -> Vec<Item> {
    let wanted: HashSet<&str> = names.iter().map(String::as_str).collect();
    p.entries
        .iter()
        .filter(|e| wanted.contains(e.name.as_str()))
        .enumerate()
        .map(|(ord, e)| {
            let path = raw::path(&e.name);
            let dir = match path.parent() {
                Some(sub) if !sub.as_os_str().is_empty() => p.dir.join(sub),
                _ => p.dir.clone(),
            };
            Item {
                dir,
                name: path.file_name().map_or_else(|| e.name.clone(), |s| s.text()),
                is_dir: e.is_dir,
                size: e.size,
                mtime: e.mtime,
                ord,
            }
        })
        .collect()
}

/// What the list shows for one file: the new name and why it cannot be used (shown red).
#[derive(Clone, PartialEq, Debug)]
pub struct Row {
    pub new: String,
    pub bad: Option<&'static str>,
}

/// Lists shorter than this ask the disk for each name: that is quicker than reading a big folder.
const FEW: usize = 20;

/// The names (as `path_key`) in the folders the new names lead to, each folder read once: asking a network drive
/// for every file at every key takes seconds. None = the folder cannot be read, the disk is asked for each name.
/// `move_all` asks the disk again, so a name that came later stops the run and is never written over.
#[derive(Default)]
pub struct Taken(HashMap<PathBuf, Option<HashSet<String>>>);

impl Taken {
    /// `key`: the `path_key` of `p`.
    fn has(&mut self, p: &Path, key: &str) -> bool {
        let dir = p.parent().unwrap_or(p);
        if !self.0.contains_key(dir) {
            let names = match fs::read_dir(dir) {
                Ok(d) => d.map(|e| e.map(|e| path_key(&e.path()))).collect::<io::Result<_>>().ok(),
                Err(e) => (e.kind() == io::ErrorKind::NotFound).then(HashSet::new),
            };
            self.0.insert(dir.to_path_buf(), names);
        }
        match &self.0[dir] {
            Some(names) => names.contains(key),
            None => taken_name(p),
        }
    }
}

/// What stands against the new name of a file whose name changes. `under`: a folder it lies in is renamed too.
fn clash(
    it: &Item,
    (new, key): (&str, &str),
    under: bool,
    count: &HashMap<&str, usize>,
    olds: &HashSet<String>,
    in_use: &mut dyn FnMut(&Path, &str) -> bool,
    de: bool,
) -> Option<&'static str> {
    if bad_name(new) {
        return Some(tr(de, "ungültiger Name", "invalid name"));
    }
    if it.dir.at(new).starts_with(it.path()) {
        return Some(tr(de, "läge in sich selbst", "would lie in itself"));
    }
    if count[key] > 1 {
        return Some(tr(de, "doppelt", "duplicate"));
    }
    // the file's own old name is among them: only the case of its letters may change
    if !olds.contains(key) && in_use(&it.dir.at(new), key) {
        return Some(tr(de, "Name schon vergeben", "name taken"));
    }
    under.then(|| tr(de, "Ordner wird auch umbenannt", "its folder is renamed too"))
}

/// The new names of the list with their clashes: two files with one name, a name that is taken
/// by a file outside the list, an invalid name, a file whose folder is renamed in the same run.
/// `manual` replaces the masks: line i is the new name of file i, an empty line keeps the name.
pub fn plan(
    items: &[Item],
    rule: &Rule,
    manual: Option<&[String]>,
    clip: &str,
    de: bool,
    taken: &mut Taken,
) -> Vec<Row> {
    let mut in_use = |p: &Path, key: &str| if items.len() < FEW { taken_name(p) } else { taken.has(p, key) };
    let mut news: Vec<String> = items
        .iter()
        .enumerate()
        .map(|(i, it)| match manual {
            Some(m) => {
                let s = m.get(i).map_or("", |s| s.trim());
                if s.is_empty() {
                    it.name.clone()
                } else {
                    s.to_string()
                }
            }
            None => {
                let (size, is_dir, total) = (it.size, it.is_dir, items.len());
                let (dir, name, mtime) = (it.dir.as_path(), it.name.as_str(), it.mtime);
                new_name(rule, &Src { dir, name, mtime, ms: None, size, is_dir, index: i, total, clip })
            }
        })
        .collect();
    if rule.number_dupes {
        number_dupes(items, &mut news, &mut in_use);
    }
    let keys: Vec<String> = items.iter().zip(&news).map(|(it, n)| target_key(&it.dir, n)).collect();
    let mut count: HashMap<&str, usize> = HashMap::new();
    for k in &keys {
        *count.entry(k).or_default() += 1;
    }
    let changed: Vec<bool> = items.iter().zip(&news).map(|(it, n)| *n != it.name).collect();
    // only a file whose name changes leaves its name in this run
    let olds: HashSet<String> =
        items.iter().zip(&changed).filter(|(_, c)| **c).map(|(it, _)| target_key(&it.dir, &it.name)).collect();
    // the folders renamed in this run, by their old path, with their index in the list
    let renamed: HashMap<PathBuf, usize> =
        items.iter().enumerate().filter(|(j, o)| changed[*j] && o.is_dir).map(|(j, o)| (o.path(), j)).collect();
    items
        .iter()
        .zip(&news)
        .enumerate()
        .map(|(i, (it, new))| {
            let under = changed[i] && inside_renamed(&renamed, &it.dir, i);
            let bad = changed[i].then(|| clash(it, (new, &keys[i]), under, &count, &olds, &mut in_use, de)).flatten();
            Row { new: new.clone(), bad }
        })
        .collect()
}

/// True when something has this name, be it a link that leads nowhere.
fn taken_name(p: &Path) -> bool {
    p.symlink_metadata().is_ok()
}

/// A file that is renamed while a folder it lies in is renamed too: its path would change under it.
/// `renamed` holds the folders of the run by path; one lookup per ancestor of `dir`.
fn inside_renamed(renamed: &HashMap<PathBuf, usize>, dir: &Path, i: usize) -> bool {
    dir.ancestors().any(|a| renamed.get(a).is_some_and(|&j| j != i))
}

fn base_name(p: &Path) -> String {
    p.file_name().map_or_else(String::new, |s| s.text())
}

/// One rename of a run: the index of its pair, from and to.
type Step = (usize, PathBuf, PathBuf);

/// The name a file waits under while another one of its ring leaves the new name. It says what the file was called,
/// so a run that was cut off can be put right.
fn aside(old: &Path) -> PathBuf {
    old.with_file_name(raw::path(&format!(".twin-rename-{}", base_name(old))))
}

/// The renames for `pairs`, in an order where each new name is free by then: a file whose new name (or a folder in
/// it) is the old name of another one waits for that one. Only in a ring (a swap, or a name that changes nothing but
/// its case) one file steps aside. `back`: the pairs lead back to the old names.
fn steps(pairs: &[(PathBuf, PathBuf)], back: bool) -> Vec<Step> {
    let at: HashMap<String, usize> = pairs.iter().enumerate().map(|(k, (from, _))| (path_key(from), k)).collect();
    let mut seen = vec![false; pairs.len()];
    let mut steps = Vec::with_capacity(pairs.len());
    for first in 0..pairs.len() {
        let (mut chain, mut next) = (Vec::new(), Some(first));
        while let Some(k) = next.filter(|k| !seen[*k]) {
            seen[k] = true;
            chain.push(k);
            next = pairs[k].1.ancestors().find_map(|a| at.get(&path_key(a)).copied());
        }
        let ring = next.filter(|k| chain.contains(k)).map(|k| {
            let (from, to) = &pairs[k];
            (k, aside(if back { to } else { from }))
        });
        if let Some((k, tmp)) = &ring {
            steps.push((*k, pairs[*k].0.clone(), tmp.clone()));
        }
        for k in chain.into_iter().rev() {
            let (from, to) = &pairs[k];
            let from = ring.as_ref().filter(|r| r.0 == k).map_or(from, |r| &r.1);
            steps.push((k, from.clone(), to.clone()));
        }
    }
    steps
}

/// Why a run stopped.
#[derive(Debug)]
pub struct Stopped {
    text: String,
    /// every file has its old name again
    whole: bool,
}

/// Moves every (from, to) pair (`back`: to the old names, for an undo). Folders the new names need are made on the
/// way. On the first error, or when `stop` is set, the moves made so far are taken back; the message says what happened.
pub fn move_all(
    pairs: &[(PathBuf, PathBuf)],
    back: bool,
    de: bool,
    stop: &tools::Stop,
    note: &Mutex<String>,
) -> Result<(), Stopped> {
    let steps = steps(pairs, back);
    let (mut done, mut made) = (0, Vec::new());
    let Err(e) = shift_all(&steps, &mut done, &mut made, stop, note) else {
        return Ok(());
    };
    let stuck = put_back(pairs, &steps[..done], de);
    for d in made.iter().rev() {
        // only an empty folder goes
        let _ = fs::remove_dir(d);
    }
    Err(Stopped { text: stop_message(de, &pairs[steps[done].0].0, &e, &stuck), whole: stuck.is_empty() })
}

/// Does the renames one after the other; `done` counts them. `made` gets the folders that were made for the new names.
fn shift_all(
    steps: &[Step],
    done: &mut usize,
    made: &mut Vec<PathBuf>,
    stop: &tools::Stop,
    note: &Mutex<String>,
) -> io::Result<()> {
    for (_, from, to) in steps {
        if stop.load(Ordering::Relaxed) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        extra::say(note, base_name(from));
        let missing: Vec<&Path> = to.ancestors().skip(1).take_while(|d| !d.exists()).collect();
        for d in missing.into_iter().rev() {
            fs::create_dir(d)?;
            made.push(d.to_path_buf());
        }
        if taken_name(to) {
            return Err(io::Error::other(format!("the name exists: {}", base_name(to))));
        }
        fs::rename(from, to)?;
        *done += 1;
    }
    Ok(())
}

/// Takes the renames back, the last one first. Returns the files that did not go back, each with its name now.
fn put_back(pairs: &[(PathBuf, PathBuf)], done: &[Step], de: bool) -> Vec<String> {
    let (mut stuck, mut left) = (Vec::new(), HashSet::new());
    for (k, from, to) in done.iter().rev() {
        // a name another file has is not written over
        if left.contains(k) || (!taken_name(from) && fs::rename(to, from).is_ok()) {
            continue;
        }
        left.insert(*k);
        let old = &pairs[*k].0;
        let now = to.strip_prefix(old.parent().unwrap_or(old)).unwrap_or(to).text();
        stuck.push(format!("{} ({} {now})", base_name(old), tr(de, "jetzt", "now")));
    }
    stuck
}

/// The message for a run that stopped at the file `from` with the error `e`.
fn stop_message(de: bool, from: &Path, e: &io::Error, stuck: &[String]) -> String {
    let why = if e.kind() == io::ErrorKind::Interrupted {
        tr(de, "Abgebrochen.", "Stopped.").to_string()
    } else {
        format!("{} {}: {e}.", tr(de, "Abgebrochen bei", "Stopped at"), base_name(from))
    };
    if stuck.is_empty() {
        return format!("{why} {}", tr(de, "Alle Namen sind unverändert.", "All names are unchanged."));
    }
    format!(
        "{why} {} {}. {}",
        tr(de, "Nicht zurückgesetzt:", "Could not put back:"),
        stuck.join(", "),
        tr(de, "„Rückgängig“ versucht es noch einmal.", "\"Undo\" tries again.")
    )
}

/// The text of the field `id` gets `s` at the cursor (at the end when the field never had one).
fn put(ctx: &egui::Context, id: egui::Id, text: &mut String, s: &str) {
    let len = text.chars().count();
    let at = egui::TextEdit::load_state(ctx, id)
        .and_then(|st| st.cursor.char_range())
        .map_or(len, |r| r.primary.index.into())
        .min(len);
    let byte = text.char_indices().nth(at).map_or(text.len(), |(b, _)| b);
    text.insert_str(byte, s);
    if let Some(mut st) = egui::TextEdit::load_state(ctx, id) {
        st.cursor.set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(at + s.chars().count()))));
        st.store(ctx, id);
    }
}

/// Saved settings: one record per name in `Settings::recs("renames")`.
pub fn to_rec(name: &str, r: &Rule) -> Vec<String> {
    let flags: String = [r.match_case, r.once, r.in_ext, r.regex, r.subst, r.number_dupes]
        .iter()
        .map(|&b| if b { '1' } else { '0' })
        .collect();
    let digits = if r.letters { "a".to_string() } else { r.digits.to_string() };
    let f = [
        name.to_string(),
        r.name.clone(),
        r.ext.clone(),
        r.find.clone(),
        r.replace.clone(),
        flags,
        r.case.to_string(),
        r.start.to_string(),
        r.step.to_string(),
        digits,
    ];
    f.map(|s| s.replace(['\t', '\n', '\r'], " ")).to_vec()
}

fn from_rec(v: &[String]) -> Option<Rule> {
    let [_, name, ext, find, replace, flags, case, start, step, digits] = v else {
        return None;
    };
    let f: Vec<bool> = flags.chars().map(|c| c == '1').collect();
    // records of older versions have five flags; the sixth (numbering) is then off
    if !(5..=6).contains(&f.len()) {
        return None;
    }
    let case: usize = case.parse().ok().filter(|c| *c <= 5)?;
    let (digits, letters) =
        if digits == "a" { (1, true) } else { (digits.parse::<u8>().ok().filter(|d| *d <= 10)?, false) };
    Some(Rule {
        name: name.clone(),
        ext: ext.clone(),
        find: find.clone(),
        replace: replace.clone(),
        case,
        start: start.parse().ok()?,
        step: step.parse().ok()?,
        digits,
        letters,
        match_case: f[0],
        once: f[1],
        in_ext: f[2],
        regex: f[3],
        subst: f[4],
        number_dupes: f.get(5).copied().unwrap_or(false),
    })
}

fn saved_names(set: &conf::Settings) -> Vec<String> {
    set.recs("renames").iter().filter_map(|r| r.first().cloned()).collect()
}

/// Saves `r` under `name` (an entry with that name is replaced).
pub fn store(set: &mut conf::Settings, name: &str, r: &Rule) {
    let mut recs = set.recs("renames");
    let rec = to_rec(name, r);
    match recs.iter_mut().find(|x| x.first().map(String::as_str) == Some(name)) {
        Some(x) => *x = rec,
        None => recs.push(rec),
    }
    set.set_recs("renames", &recs);
}

/// The settings saved under `name`.
pub fn load(set: &conf::Settings, name: &str) -> Option<Rule> {
    set.recs("renames").iter().find(|x| x.first().map(String::as_str) == Some(name)).and_then(|x| from_rec(x))
}

/// Deletes the saved settings `name`.
pub fn forget(set: &mut conf::Settings, name: &str) {
    let mut recs = set.recs("renames");
    recs.retain(|x| x.first().map(String::as_str) != Some(name));
    set.set_recs("renames", &recs);
}

/// One renamed file as the undo keeps it: where it was, where it is, and how the file looked
/// at the run, so an undo can see whether it was changed since (`ANY` for a folder, whose time
/// changes with what is in it).
#[derive(Clone, PartialEq, Debug)]
struct Undo {
    old: PathBuf,
    new: PathBuf,
    size: u64,
    mtime: i64,
}

const ANY: u64 = u64::MAX;
pub const UNDO_FILE: &str = "renames-undo.txt";
/// The line every run in the undo file starts with.
pub const UNDO_HEAD: &str = "twin-panel-undo 1";
/// how many runs can be taken back
const RUNS: usize = 20;
thread_local! {
    /// The runs when there is no settings folder (the picture mode keeps the person's files out).
    static LAST: RefCell<Vec<Vec<Undo>>> = const { RefCell::new(Vec::new()) };
}

fn mtime_secs(md: &fs::Metadata) -> i64 {
    md.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs() as i64)
}

/// The undo of the files a run is about to move.
fn undo_record(pairs: &[(PathBuf, PathBuf)]) -> Vec<Undo> {
    pairs
        .iter()
        .map(|(old, new)| {
            let (size, mtime) = match old.symlink_metadata() {
                Ok(m) if !m.is_dir() => (m.len(), mtime_secs(&m)),
                _ => (ANY, 0),
            };
            Undo { old: old.clone(), new: new.clone(), size, mtime }
        })
        .collect()
}

/// A path as a field of the undo file, and back: a tab or line break in a name would tear the line.
fn field(p: &Path) -> Option<String> {
    let text = p.text();
    // Windows has names that no text leads back to
    (raw::path(&text) == p).then_some(())?;
    Some(text.replace('%', "%25").replace('\t', "%09").replace('\n', "%0A").replace('\r', "%0D"))
}

fn unfield(s: &str) -> PathBuf {
    raw::path(&s.replace("%09", "\t").replace("%0A", "\n").replace("%0D", "\r").replace("%25", "%"))
}

/// The text of the undo file: per run its head and one line per file, tab-separated. None when a
/// path is no Unicode.
fn undo_text(runs: &[Vec<Undo>]) -> Option<String> {
    let mut s = String::new();
    for run in runs {
        let _ = writeln!(s, "{UNDO_HEAD}");
        for r in run {
            let _ = writeln!(s, "{}\t{}\t{}\t{}", r.size, r.mtime, field(&r.old)?, field(&r.new)?);
        }
    }
    Some(s)
}

/// The runs of the undo file; none when anything in it is not as it was written.
fn undo_parse(text: &str) -> Option<Vec<Vec<Undo>>> {
    let mut runs: Vec<Vec<Undo>> = Vec::new();
    for l in text.lines() {
        if l == UNDO_HEAD {
            runs.push(Vec::new());
            continue;
        }
        let mut f = l.split('\t');
        let size = f.next()?.parse().ok()?;
        let mtime = f.next()?.parse().ok()?;
        runs.last_mut()?.push(Undo { size, mtime, old: unfield(f.next()?), new: unfield(f.next()?) });
    }
    Some(runs)
}

/// The runs that can be taken back, the newest last: from the undo file beside the settings
/// (`dir`) or from memory when there is none.
fn runs(dir: Option<&Path>) -> Vec<Vec<Undo>> {
    match dir {
        Some(d) => fs::read_to_string(d.join(UNDO_FILE)).ok().and_then(|t| undo_parse(&t)).unwrap_or_default(),
        None => LAST.with_borrow(Clone::clone),
    }
}

/// Writes the last runs of `list` into the undo file, in one step.
fn write_runs(dir: &Path, list: &mut Vec<Vec<Undo>>) -> bool {
    list.drain(..list.len().saturating_sub(RUNS));
    undo_text(list).is_some_and(|t| {
        let tmp = dir.join(format!("{UNDO_FILE}.tmp"));
        // on the disk before the first file moves: a power cut must not take both
        let write = fs::File::create(&tmp).and_then(|mut f| f.write_all(t.as_bytes()).and_then(|()| f.sync_all()));
        write.and_then(|()| fs::rename(&tmp, dir.join(UNDO_FILE))).is_ok()
    })
}

/// Keeps `list` as the runs that can be taken back. The file is replaced in one step; when it
/// cannot be written it is removed, so an older run is never taken back by mistake.
fn keep_runs(dir: Option<&Path>, mut list: Vec<Vec<Undo>>) {
    let Some(d) = dir else {
        list.drain(..list.len().saturating_sub(RUNS));
        LAST.set(list);
        return;
    };
    if !write_runs(d, &mut list) {
        let _ = fs::remove_file(d.join(UNDO_FILE));
    }
}

/// True when `p` is still the file of the run: same size and time stamp.
fn as_left(p: &Path, r: &Undo) -> bool {
    p.symlink_metadata().is_ok_and(|m| r.size == ANY || (m.len() == r.size && mtime_secs(&m) == r.mtime))
}

/// The moves that take a run back, and the names of the files that are gone or were changed since. A run that was cut
/// off left files with their old name, which stay as they are, and maybe one that stepped aside.
fn way_back(run: &[Undo]) -> (Vec<(PathBuf, PathBuf)>, Vec<String>) {
    let pairs: Vec<(PathBuf, PathBuf)> = run.iter().map(|r| (r.old.clone(), r.new.clone())).collect();
    let (mut back, mut changed) = (Vec::new(), Vec::new());
    let (mut waits, mut unmoved) = (None, HashSet::new());
    // in the order of the run: a file whose new name still belongs to one that did not move did not move either
    for (k, _, to) in steps(&pairs, false) {
        let r = &run[k];
        if to != r.new {
            if as_left(&to, r) {
                waits = Some(k);
                back.push((to, r.old.clone()));
            }
        } else if waits == Some(k) {
            // stepped aside, see above
        } else if as_left(&to, r) && !(unmoved.contains(&path_key(&to)) && taken_name(&r.old)) {
            back.push((to, r.old.clone()));
        } else if as_left(&r.old, r) {
            unmoved.insert(path_key(&r.old));
        } else {
            changed.push(base_name(&to));
        }
    }
    back.reverse();
    (back, changed)
}

/// The message for the files an undo left alone.
fn changed_text(names: &[String], de: bool) -> String {
    format!(
        "{}\n\n{}{}",
        tr(
            de,
            "Diese Dateien fehlen oder wurden seit dem Umbenennen geändert. Sie behalten ihren Namen:",
            "These files are gone or were changed since the rename. They keep their names:"
        ),
        names[..names.len().min(12)].join("\n"),
        if names.len() > 12 { "\n..." } else { "" }
    )
}

/// The text of a file of names. A file over 1 MiB is no list of names and is not read.
fn read_names(path: &str, de: bool) -> Result<String, String> {
    let p = &raw::path(path.trim());
    let md = fs::metadata(p).map_err(|e| format!("{}: {e}", p.display()))?;
    if md.len() > 1 << 20 {
        return Err(tr(de, "Datei zu groß für eine Namenliste", "File too big for a name list").into());
    }
    let raw = fs::read(p).map_err(|e| format!("{}: {e}", p.display()))?;
    Ok(tools::note_text(&raw, false))
}

/// The folder of the settings file, where the undo file goes. None in the picture mode.
fn settings_dir(app: &App) -> Option<PathBuf> {
    if app.shot.is_some() {
        return None;
    }
    super::conf_path()?.parent().map(Path::to_path_buf)
}

const CASES: [&str; 6] = [
    "Unverändert",
    "Alles klein",
    "Alles GROSS",
    "Erster Buchstabe groß",
    "Erster pro Wort groß",
    "Wörter groß wie in englischen Titeln",
];
const CASES_EN: [&str; 6] = [
    "Unchanged",
    "All lower case",
    "ALL UPPER CASE",
    "First letter upper case",
    "First letter of each word upper",
    "First letter of each word upper (English titles)",
];
const DIGITS: [&str; 12] = ["auto", "1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "a"];
/// The placeholders of the menu "more": text, what it gives in German and English.
const MORE: [(&str, &str, &str); 24] = [
    ("[A]", "Name mit Erweiterung", "Name with extension"),
    ("[N-3-]", "die letzten 3 Zeichen", "the last 3 characters"),
    ("[N2--2]", "ohne das erste und letzte Zeichen", "without the first and last character"),
    ("[C10+5:3]", "Zähler ab 10, Schritt 5, 3 Stellen", "Counter from 10, step 5, 3 digits"),
    ("[C:0]", "Zähler, Stellen automatisch", "Counter, digits as needed"),
    ("[Ca]", "Zähler mit Buchstaben", "Counter with letters"),
    ("[c]", "Anzahl der Dateien", "Number of files"),
    ("[c2]", "Anzahl der Dateien, Stellen wie der Zähler", "Number of files, digits as the counter"),
    ("[c3]", "letzter Wert des Zählers", "Last value of the counter"),
    ("[v]", "Millisekunden", "Milliseconds"),
    ("[X]", "Text der Zwischenablage", "Text of the clipboard"),
    ("[S]", "Größe in Bytes", "Size in bytes"),
    ("[P]", "Name des Ordners", "Name of the folder"),
    ("[G]", "Name des Ordners darüber", "Name of the folder above it"),
    ("[B2]", "Ordner zwei Ebenen höher", "Folder two levels up"),
    ("[T4]", "Datum ab hier: Aufnahme des Fotos", "Date from here: when the photo was taken"),
    ("[T2]", "Datum ab hier: jetzt", "Date from here: now"),
    ("[T1+1h]", "Datum ab hier: Datei, eine Stunde später", "Date from here: the file's, an hour later"),
    ("[U]", "ab hier GROSS", "From here UPPER CASE"),
    ("[L]", "ab hier klein", "From here lower case"),
    ("[F]", "ab hier Wortanfänge Groß", "From here Capital Word Starts"),
    ("[n]", "ab hier wie geschrieben", "From here as typed"),
    ("%USERNAME%", "Umgebungsvariable", "Environment variable"),
    ("/", "Trenner: alles davor wird ein Unterordner", "Separator: what is before it becomes a subfolder"),
];
/// columns of the list: where each one starts, from the left edge
const COL: [f32; 6] = [0.0, 170.0, 210.0, 380.0, 440.0, 580.0];
/// columns of the list whose text is right-aligned
const RIGHT_COL: [bool; 6] = [false, false, false, true, false, false];

/// What a click on a button of the window asks for.
#[derive(Clone, Copy, PartialEq)]
enum Act {
    None,
    Start,
    Undo,
    Results,
    Help,
    Close,
}

/// The rule, the items, the list of names and the language the new names were worked out for, with the names.
type RowCache = (Rule, Vec<Item>, Option<Vec<String>>, bool, Rc<Vec<Row>>);

/// The window of the tool.
pub struct Renamer {
    items: Vec<Item>,
    rule: Rule,
    /// the file the keys (Shift+Up/Down) move
    sel: Option<usize>,
    /// the saved settings in use (None = the defaults)
    load: Option<String>,
    /// the part chooser: for the extension?, from, to
    range: Option<(bool, u32, u32)>,
    /// the name typed for "Einstellungen speichern"
    save: Option<String>,
    /// ids of the two mask fields (where the placeholder buttons write)
    ids: [egui::Id; 2],
    /// the new names for the rule, items and language they were worked out for
    cache: Option<RowCache>,
    /// the names in the target folders, until files were renamed or the list is loaded again
    taken: Taken,
    /// the masks when the clipboard was read last, and its text
    clip: (String, String),
    /// new names typed or loaded as a list, one per file in list order (None = the masks decide)
    manual: Option<Vec<String>>,
    /// the window for the list: its text and the file name it was loaded from
    list_win: Option<(String, String)>,
    /// the text file the list is edited in with the editor; it goes with the window
    list_file: Option<tempfile::TempPath>,
    /// whether the last run can be taken back (the undo file or the memory has one)
    can_undo: bool,
    /// the height of the rows of the list, and of all the rest of the window (it follows the font)
    list_h: f32,
    rest: f32,
    /// the lines of the last run: old -> new, and the error that stopped it
    result: Vec<String>,
    /// the status line: text, shown red when true
    status: Option<(String, bool)>,
    /// asked for by the command that opened the window: 1 rename at once, 2 and close after it
    auto: u8,
    /// the work the window was opened for is done: it closes
    quit: bool,
}

/// What a run or an undo hands back from its thread.
struct Ran {
    /// the moves that were made
    moved: Vec<(PathBuf, PathBuf)>,
    /// the runs that can be taken back now
    runs: Vec<Vec<Undo>>,
    /// the status line, shown red when true
    status: (String, bool),
    /// the lines for the result list; None = they stay
    result: Option<Vec<String>>,
    /// a message in front of the window
    told: Option<String>,
    quit: bool,
}

impl Ran {
    /// Back on the window: the panels, the list and the buttons follow the files.
    fn show(self, app: &mut App) {
        app.reload();
        if settings_dir(app).is_none() {
            keep_runs(None, self.runs.clone());
        }
        if let Some(w) = app.window::<Renamer>() {
            let at: HashMap<PathBuf, usize> = w.items.iter().enumerate().map(|(i, it)| (it.path(), i)).collect();
            for (from, to) in &self.moved {
                if let Some(i) = at.get(from) {
                    w.items[*i].put(to);
                }
            }
            (w.can_undo, w.status, w.quit) = (!self.runs.is_empty(), Some(self.status), self.quit);
            (w.cache, w.taken) = (None, Taken::default());
            if let Some(lines) = self.result {
                w.result = lines;
            }
        }
        if let Some(text) = self.told {
            // the window is back once the message is closed
            app.over_tool(Dlg::None);
            app.error(text);
        }
    }
}

/// What the mask fields asked for this frame: text to put in a mask, and the part chooser to open.
#[derive(Default)]
struct MaskEdits {
    /// (0 = name, 1 = extension, text)
    ins: Vec<(usize, String)>,
    /// Some(true) for the extension, Some(false) for the name
    range: Option<bool>,
}

/// Opens the window. `arg` is what was typed behind the command MULTIRENAME: the name of saved settings;
/// "=" in front renames at once, "==" also closes the window when that went well.
pub fn open(app: &mut App, items: Vec<Item>, arg: &str) {
    let arg = arg.trim();
    let name = arg.trim_start_matches('=');
    let auto = (arg.len() - name.len()).min(2) as u8;
    let mut w = Renamer::new(items);
    w.can_undo = !runs(settings_dir(app).as_deref()).is_empty();
    if !name.is_empty() {
        match load(&app.set, name) {
            Some(r) => (w.rule, w.load, w.auto) = (r, Some(name.into()), auto),
            // without its settings nothing is renamed unasked
            None if auto > 0 => {
                return app.error(format!(
                    "{}: {name}",
                    tr(app.de, "Diese Einstellungen gibt es nicht", "There are no such settings")
                ))
            }
            None => {}
        }
    }
    app.tool(w);
}

impl Renamer {
    pub fn new(items: Vec<Item>) -> Renamer {
        Renamer {
            items,
            rule: Rule::default(),
            sel: None,
            load: None,
            range: None,
            save: None,
            ids: [egui::Id::NULL; 2],
            cache: None,
            taken: Taken::default(),
            clip: Default::default(),
            manual: None,
            list_win: None,
            list_file: None,
            can_undo: false,
            list_h: 0.0,
            // as it is with the usual font, for the first frame
            rest: 322.0,
            result: Vec::new(),
            status: None,
            auto: 0,
            quit: false,
        }
    }

    /// The new names of the list, worked out again only when the masks or the list changed.
    fn rows(&mut self, de: bool) -> Rc<Vec<Row>> {
        // the messages of a row are in the language they were worked out in
        let fresh = matches!(&self.cache, Some((r, i, m, l, _))
            if *r == self.rule && *i == self.items && *m == self.manual && *l == de);
        if !fresh {
            // the clipboard is read when the masks change, so the names stay what the list shows
            let masks = format!("{}\n{}", self.rule.name, self.rule.ext);
            if self.clip.0 != masks {
                self.clip = (masks, super::clip::text_for(&[&self.rule.name, &self.rule.ext]));
            }
            let (manual, taken) = (self.manual.as_deref(), &mut self.taken);
            let rows = Rc::new(plan(&self.items, &self.rule, manual, &self.clip.1, de, taken));
            self.cache = Some((self.rule.clone(), self.items.clone(), self.manual.clone(), de, rows));
        }
        self.cache.as_ref().map_or_else(|| Rc::new(Vec::new()), |c| Rc::clone(&c.4))
    }

    /// Runs the renames of the list in a thread of its own; `Ran::show` ends it. `quit`: the window closes after it.
    fn start(&mut self, app: &mut App, quit: bool) {
        let de = app.de;
        let rows = self.rows(de);
        let pairs: Vec<(PathBuf, PathBuf)> = self
            .items
            .iter()
            .zip(rows.iter())
            .filter(|(it, r)| r.new != it.name)
            .map(|(it, r)| (it.path(), it.dir.at(&r.new)))
            .collect();
        if pairs.is_empty() {
            self.status = Some((tr(de, "Kein Name ändert sich.", "No name changes.").into(), false));
            self.quit = quit;
            return;
        }
        form::remember(&mut app.set, "renames.name", &self.rule.name);
        form::remember(&mut app.set, "renames.ext", &self.rule.ext);
        form::remember(&mut app.set, "renames.find", &self.rule.find);
        form::remember(&mut app.set, "renames.replace", &self.rule.replace);
        app.save_conf();
        let changed = self.items.iter().zip(rows.iter()).filter(|(it, r)| r.new != it.name);
        let lines: Vec<String> = changed.map(|(it, r)| format!("{} -> {}", it.name, r.new)).collect();
        let dir = settings_dir(app);
        let memory = dir.is_none().then(|| runs(None));
        app.spawn(tr(de, "Mehrere umbenennen", "Rename several files"), move |stop, note| {
            let mut all = memory.unwrap_or_else(|| runs(dir.as_deref()));
            let before = all.clone();
            all.push(undo_record(&pairs));
            // kept before the first file moves, so a run that is cut off can be taken back
            if dir.is_some() {
                keep_runs(dir.as_deref(), all.clone());
            }
            let ran = match move_all(&pairs, false, de, stop, note) {
                Ok(()) => {
                    let text = format!("{} {}", pairs.len(), tr(de, "Namen umbenannt.", "names renamed."));
                    Ran { moved: pairs, runs: all, status: (text, false), result: Some(lines), told: None, quit }
                }
                Err(e) => {
                    if e.whole {
                        all = before;
                        if dir.is_some() {
                            keep_runs(dir.as_deref(), all.clone());
                        }
                    }
                    let result = std::iter::once(e.text.clone()).chain(lines).collect();
                    let (status, told) = ((e.text.clone(), true), Some(e.text));
                    Ran { moved: Vec::new(), runs: all, status, result: Some(result), told, quit: false }
                }
            };
            Out::Then(Box::new(move |app: &mut App| ran.show(app)))
        });
    }

    /// Takes back the last run: the files get their old names again. The run is read from the undo
    /// file, so it works after the window was closed; the next click takes back the run before it.
    /// A file that is gone or was changed since keeps its new name.
    fn undo(&mut self, app: &mut App) {
        let de = app.de;
        let dir = settings_dir(app);
        let memory = dir.is_none().then(|| runs(None));
        app.spawn(tr(de, "Rückgängig", "Undo"), move |stop, note| {
            let mut all = memory.unwrap_or_else(|| runs(dir.as_deref()));
            let Some(run) = all.pop() else {
                return Out::Msg(String::new(), String::new(), false);
            };
            let (back, changed) = way_back(&run);
            let ran = match move_all(&back, true, de, stop, note) {
                Ok(()) => {
                    if dir.is_some() {
                        keep_runs(dir.as_deref(), all.clone());
                    }
                    let text = tr(de, "Letzte Umbenennung zurückgenommen.", "Last rename taken back.");
                    let told = (!changed.is_empty()).then(|| changed_text(&changed, de));
                    Ran { moved: back, runs: all, status: (text.into(), false), result: None, told, quit: false }
                }
                Err(e) => {
                    all.push(run);
                    let (status, told) = ((e.text.clone(), true), Some(e.text));
                    Ran { moved: Vec::new(), runs: all, status, result: None, told, quit: false }
                }
            };
            Out::Then(Box::new(move |app: &mut App| ran.show(app)))
        });
    }

    /// The mask fields with their placeholder buttons, the search and the counter.
    fn masks(&mut self, ui: &mut egui::Ui, app: &App, ctx: &egui::Context) {
        let de = app.de;
        let hist = |n: &str| form::history(&app.set, n);
        let (hn, he, hf, hr) =
            (hist("renames.name"), hist("renames.ext"), hist("renames.find"), hist("renames.replace"));
        let mut ids = self.ids;
        let mut edits = MaskEdits::default();
        ui.horizontal_top(|ui| {
            group(ui, 204.0, tr(de, "Neuer Name", "New name"), |ui| {
                ids[0] = self.name_mask(ui, de, &hn, &mut edits);
            });
            group(ui, 100.0, tr(de, "Erweiterung", "Extension"), |ui| {
                ids[1] = self.ext_mask(ui, de, &he, &mut edits);
            });
            group(ui, 240.0, tr(de, "Text ersetzen", "Replace text"), |ui| {
                self.search(ui, de, &hf, &hr);
            });
            group(ui, 138.0, tr(de, "Zähler [C]", "Counter [C]"), |ui| {
                self.counter(ui, de);
            });
        });
        self.ids = ids;
        for (k, t) in edits.ins {
            let text = if k == 0 { &mut self.rule.name } else { &mut self.rule.ext };
            put(ctx, ids[k], text, &t);
        }
        if let Some(ext) = edits.range {
            self.range = Some((ext, 1, 1));
        }
    }

    /// The name mask: its field, the placeholder buttons and the plugin menu. Returns the field's id.
    fn name_mask(&mut self, ui: &mut egui::Ui, de: bool, hist: &[String], edits: &mut MaskEdits) -> egui::Id {
        let id = form::field(ui, "renames.name", tr(de, "Neuer Name", "New name"), &mut self.rule.name, hist, 192.0).id;
        egui::Grid::new("renames.keys.name").num_columns(2).spacing([4.0, 3.0]).show(ui, |ui| {
            if key_btn(ui, "[N] Name") {
                edits.ins.push((0, "[N]".into()));
            }
            if key_btn(ui, tr(de, "[YMD] Datum", "[YMD] Date")) {
                edits.ins.push((0, "[YMD]".into()));
            }
            ui.end_row();
            if key_btn(ui, tr(de, "[N#-#] Teil", "[N#-#] Part")) {
                edits.range = Some(false);
            }
            if key_btn(ui, tr(de, "[hms] Zeit", "[hms] Time")) {
                edits.ins.push((0, "[hms]".into()));
            }
            ui.end_row();
            if key_btn(ui, tr(de, "[C] Zähler", "[C] Counter")) {
                edits.ins.push((0, "[C]".into()));
            }
            plugin_menu(ui, de, edits);
            ui.end_row();
            more_menu(ui, de, 0, edits);
            ui.end_row();
        });
        id
    }

    /// The extension mask: its field and the placeholder buttons. Returns the field's id.
    fn ext_mask(&mut self, ui: &mut egui::Ui, de: bool, hist: &[String], edits: &mut MaskEdits) -> egui::Id {
        let id = form::field(ui, "renames.ext", tr(de, "Erweiterung", "Extension"), &mut self.rule.ext, hist, 88.0).id;
        if key_btn(ui, tr(de, "[E] Erw.", "[E] Ext.")) {
            edits.ins.push((1, "[E]".into()));
        }
        if key_btn(ui, tr(de, "[E#-#] Teil", "[E#-#] Part")) {
            edits.range = Some(true);
        }
        if key_btn(ui, tr(de, "[C] Zähler", "[C] Counter")) {
            edits.ins.push((1, "[C]".into()));
        }
        more_menu(ui, de, 1, edits);
        id
    }

    /// The search and replace fields, the options and the case choice.
    fn search(&mut self, ui: &mut egui::Ui, de: bool, hf: &[String], hr: &[String]) {
        egui::Grid::new("renames.search").num_columns(2).spacing([4.0, 3.0]).show(ui, |ui| {
            ui.label(tr(de, "Suchen nach:", "Search for:"));
            form::field(ui, "renames.find", tr(de, "Suchen nach", "Search for"), &mut self.rule.find, hf, 170.0);
            ui.end_row();
            ui.label(tr(de, "Ersetzen durch:", "Replace with:"));
            form::field(
                ui,
                "renames.replace",
                tr(de, "Ersetzen durch", "Replace with"),
                &mut self.rule.replace,
                hr,
                170.0,
            );
            ui.end_row();
        });
        self.search_options(ui, de);
        ui.label(egui::RichText::new(tr(de, "Groß-/Kleinschreibung", "Upper and lower case")).small());
        let case_items: Vec<&str> = (0..6).map(|i| tr(de, CASES[i], CASES_EN[i])).collect();
        form::combo(ui, "renames.case", &mut self.rule.case, &case_items, 220.0);
    }

    /// The check boxes of the search: case, first only, extension, regex, substitution.
    fn search_options(&mut self, ui: &mut egui::Ui, de: bool) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = step::XS;
            ui.checkbox(&mut self.rule.match_case, "^").tip(tr(
                de,
                "Groß und klein unterscheiden",
                "Tell capitals from small letters",
            ));
            ui.checkbox(&mut self.rule.once, "1x").tip(tr(
                de,
                "Nur das erste Vorkommen ersetzen",
                "Replace only the first match",
            ));
            ui.checkbox(&mut self.rule.in_ext, "[E]").tip(tr(
                de,
                "Die Suche gilt auch für die Erweiterung",
                "The search works in the extension too",
            ));
            ui.checkbox(&mut self.rule.regex, "RegEx").tip(tr(
                de,
                "Suchen mit regulären Ausdrücken, $1 für Gruppen",
                "Regular expressions, $1 for groups",
            ));
            ui.add_enabled(self.rule.regex, egui::Checkbox::new(&mut self.rule.subst, "Subst.")).tip(tr(
                de,
                "Nur den gefundenen Teil ersetzen, sonst den ganzen Namen",
                "Replace only the found part, else the whole name",
            ));
        });
    }

    /// The start, step and digits of the counter [C].
    fn counter(&mut self, ui: &mut egui::Ui, de: bool) {
        egui::Grid::new("renames.counter").num_columns(2).spacing([4.0, 3.0]).show(ui, |ui| {
            ui.label(tr(de, "Starten bei:", "Start at:"));
            ui.add(egui::DragValue::new(&mut self.rule.start).range(0..=999_999));
            ui.end_row();
            ui.label(tr(de, "Schrittweite:", "Step:"));
            ui.add(egui::DragValue::new(&mut self.rule.step).range(1..=1000));
            ui.end_row();
            ui.label(tr(de, "Anz. Stellen:", "Digits:"));
            let mut idx = if self.rule.letters { 11 } else { self.rule.digits as usize };
            if form::combo(ui, "renames.digits", &mut idx, &DIGITS, 56.0) {
                self.rule.letters = idx == 11;
                self.rule.digits = if idx == 11 { 1 } else { idx as u8 };
            }
            ui.end_row();
        });
    }

    /// The list reload, the saved settings and the help button.
    fn options(&mut self, ui: &mut egui::Ui, app: &mut App, f2: bool) -> Act {
        let de = app.de;
        let mut act = Act::None;
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.rule.number_dupes, tr(de, "Doppelte nummerieren", "Number duplicates")).tip(tr(
                de,
                "Gleiche neue Namen bekommen -2, -3 ... vor der Erweiterung",
                "Equal new names get -2, -3 ... before the extension",
            ));
            if ui.button(tr(de, "Namenliste", "Name list")).clicked() {
                let rows = self.rows(de);
                self.list_win =
                    Some((rows.iter().map(|r| r.new.as_str()).collect::<Vec<_>>().join("\n"), String::new()));
            }
            ui.add_space(step::M);
            if ui
                .button("⟲")
                .tip(tr(de, "Liste neu laden: alte Reihenfolge", "Reload the list: original order"))
                .clicked()
            {
                self.items.sort_by_key(|x| x.ord);
                self.sel = None;
                (self.cache, self.taken) = (None, Taken::default());
            }
            ui.add_space(step::M);
            // saved settings: the hint (does nothing), the defaults,
            // the names, then save and delete. The box shows the entry in use again on the next frame.
            let names = saved_names(&app.set);
            let (lst, save_at) = saved_entries(de, &names);
            let mut cur = self.saved_index(&names);
            let refs: Vec<&str> = lst.iter().map(String::as_str).collect();
            let chosen = form::combo(ui, "renames.load", &mut cur, &refs, 170.0);
            if f2 {
                // the popup id of the combo: its button id (from the same salt) with "popup"
                egui::Popup::open_id(ui.ctx(), ui.make_persistent_id(egui::IdSalt::new("renames.load")).with("popup"));
            }
            if chosen {
                self.saved_choice(app, &names, cur, save_at);
            }
            if ui.button("?").tip(tr(de, "Platzhalter erklären", "Explain the placeholders")).clicked() {
                act = Act::Help;
            }
        });
        act
    }

    /// The position of the saved settings in use in the box (1 = the defaults).
    fn saved_index(&self, names: &[String]) -> usize {
        match &self.load {
            None => 1,
            Some(n) => names.iter().position(|x| x == n).map_or(1, |p| p + 2),
        }
    }

    /// Acts on the entry the box picked: the defaults, save, delete, or load one of the saved settings.
    fn saved_choice(&mut self, app: &mut App, names: &[String], cur: usize, save_at: usize) {
        if cur == 1 {
            self.load = None;
            self.rule = Rule::default();
        } else if cur == save_at {
            self.save = Some(self.load.clone().unwrap_or_default());
        } else if cur == save_at + 1 {
            if let Some(n) = self.load.take() {
                forget(&mut app.set, &n);
                app.save_conf();
            }
        } else if cur >= 2 {
            if let Some(r) = load(&app.set, &names[cur - 2]) {
                self.rule = r;
                self.load = Some(names[cur - 2].clone());
            }
        }
    }

    /// The list of files: old name, new extension, new name, size, date, folder.
    fn list(&mut self, ui: &mut egui::Ui, de: bool) {
        more::sheet(ui, |ui| self.list_rows(ui, de));
    }

    fn list_rows(&mut self, ui: &mut egui::Ui, de: bool) {
        // the keys first: the rows are worked out for the order on screen
        self.move_selected(ui);
        let rows = self.rows(de);
        let w = ui.available_width();
        let painter = ui.painter().clone();
        let high = row_height(ui);
        let (hdr, click) = ui.allocate_exact_size(egui::vec2(w, high), egui::Sense::click());
        if let (true, Some(at)) = (click.clicked(), click.interact_pointer_pos()) {
            self.sort((0..COL.len()).rfind(|c| at.x >= hdr.left() + COL[*c]).unwrap_or(0));
        }
        let head = [
            tr(de, "Alter Name", "Old name"),
            tr(de, "Erw.", "Ext."),
            tr(de, "Neuer Name", "New name"),
            tr(de, "Größe", "Size"),
            tr(de, "Datum", "Date"),
            tr(de, "Verzeichnis", "Folder"),
        ];
        let text_col = ui.visuals().text_color();
        more::heads(ui, hdr);
        let font = egui::TextStyle::Body.resolve(ui.style());
        for (i, t) in head.iter().enumerate() {
            cell(&painter, hdr, w, i, t, &font, text_col);
        }
        // as high as the files need, as far as the program's window has room beside the rest of this one
        let room = ui.ctx().content_rect().height() - self.rest - 2.0 * step::L;
        let h = room.min(self.items.len() as f32 * high).max(100.0);
        self.list_h = h;
        let items = &self.items;
        let sel = &mut self.sel;
        // at once, not a little more each frame
        let area = egui::ScrollArea::vertical().min_scrolled_height(h).max_height(h);
        area.auto_shrink([false, false]).show_rows(ui, high, items.len(), |ui, range| {
            for i in range {
                list_row(ui, w, sel, i, &items[i], &rows[i], text_col);
            }
        });
    }

    /// A click on a column head sorts the list by it; a second click turns it round. The counter follows.
    fn sort(&mut self, col: usize) {
        let before: Vec<usize> = self.items.iter().map(|i| i.ord).collect();
        let name = |i: &Item| i.name.to_lowercase();
        match col {
            0 | 2 => self.items.sort_by_cached_key(name),
            1 => self.items.sort_by_cached_key(|i| (mech::split_name(&i.name).1.to_lowercase(), name(i))),
            3 => self.items.sort_by_key(|i| i.size),
            4 => self.items.sort_by_key(|i| i.mtime),
            _ => self.items.sort_by_cached_key(|i| (i.dir.clone(), name(i))),
        }
        if self.items.iter().map(|i| i.ord).eq(before) {
            self.items.reverse();
        }
        self.sel = None;
    }

    /// Shift+Up and Shift+Down move the selected file one place in the list; Del takes it out of it.
    fn move_selected(&mut self, ui: &egui::Ui) {
        let Some(s) = self.sel.filter(|s| *s < self.items.len()) else { return };
        let typing = ui.ctx().egui_wants_keyboard_input();
        if !typing && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Delete)) {
            self.items.remove(s);
            if let Some(m) = self.manual.as_mut().filter(|m| s < m.len()) {
                m.remove(s);
            }
            self.sel = (!self.items.is_empty()).then(|| s.min(self.items.len() - 1));
            return;
        }
        if ui.input_mut(|i| i.consume_key(egui::Modifiers::SHIFT, egui::Key::ArrowUp)) && s > 0 {
            self.items.swap(s, s - 1);
            self.sel = Some(s - 1);
        } else if ui.input_mut(|i| i.consume_key(egui::Modifiers::SHIFT, egui::Key::ArrowDown))
            && s + 1 < self.items.len()
        {
            self.items.swap(s, s + 1);
            self.sel = Some(s + 1);
        }
    }

    /// The status line and the buttons under the list.
    fn bottom(&mut self, ui: &mut egui::Ui, de: bool) -> Act {
        let rows = self.rows(de);
        let err = rule_error(&self.rule, de);
        let bad = rows.iter().any(|r| r.bad.is_some());
        let changes = self.items.iter().zip(rows.iter()).any(|(it, r)| r.new != it.name);
        let start_ok = !self.items.is_empty() && changes && !bad && err.is_none();
        let (text, red) = self.status_line(de, err, bad);
        let color = if red { ui.visuals().error_fg_color } else { ui.visuals().text_color() };
        let mut act = Act::None;
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                // the buttons first: the text gets what they leave
                act = self.buttons(ui, de, start_ok);
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.add(egui::Label::new(egui::RichText::new(text).color(color)).truncate());
                });
            });
        });
        act
    }

    /// The text of the status line and whether it is shown red: the rule error, the bad-name hint,
    /// the last status, or the hint to press Start.
    fn status_line(&self, de: bool, err: Option<String>, bad: bool) -> (String, bool) {
        match (err, bad, &self.status) {
            (Some(e), _, _) => (e, true),
            (None, true, _) => (
                tr(
                    de,
                    "Rot: ungültiger, doppelter oder schon vergebener Name.",
                    "Red: invalid, duplicate or taken name.",
                )
                .into(),
                true,
            ),
            (None, false, Some((s, e))) => (s.clone(), *e),
            _ => (tr(de, "Umbenannt wird erst mit „Start!“.", "Nothing is renamed before \"Start!\".").into(), false),
        }
    }

    /// The buttons at the right end of the bottom line.
    fn buttons(&mut self, ui: &mut egui::Ui, de: bool, start_ok: bool) -> Act {
        let mut act = Act::None;
        if more::push(ui, tr(de, "Schließen", "Close")) {
            act = Act::Close;
        }
        if ui.button(tr(de, "Resultatliste", "Result list")).clicked() {
            act = Act::Results;
        }
        if ui.add_enabled(self.can_undo, egui::Button::new(tr(de, "Rückgängig", "Undo"))).clicked() {
            act = Act::Undo;
        }
        if ui.add_enabled(start_ok, egui::Button::new("Start!")).clicked() {
            act = Act::Start;
        }
        if ui.button("↶").tip(tr(de, "Masken zurücksetzen", "Reset the masks")).clicked() {
            self.rule = Rule::default();
        }
        act
    }

    /// The small windows over the tool: the part chooser, the name list and the name for saved settings.
    fn sub(&mut self, ctx: &egui::Context, app: &mut App) {
        let de = app.de;
        self.part_window(ctx, de);
        self.list_window(ctx, &app.opts.editor, de);
        self.save_window(ctx, app, de);
    }

    /// The name list: one new name per line in the order of the list, typed, loaded from a file or
    /// written in the editor.
    fn list_window(&mut self, ctx: &egui::Context, editor: &str, de: bool) {
        let Some((mut text, mut path)) = self.list_win.take() else {
            return;
        };
        let (mut ok, mut quit, mut load, mut edit, mut unlist) = (false, false, false, false, false);
        let on = self.manual.is_some();
        let closed = form::window(ctx, "renamer.list", tr(de, "Namenliste", "Name list"), 440.0, |ui| {
            ui.label(tr(
                de,
                "Ein neuer Name pro Zeile, in der Reihenfolge der Liste. Eine leere Zeile lässt den Namen.",
                "One new name per line, in the order of the list. An empty line keeps the name.",
            ));
            egui::ScrollArea::both().max_height(220.0).show(ui, |ui| {
                ui.add(egui::TextEdit::multiline(&mut text).desired_rows(12).desired_width(420.0));
            });
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut path)
                        .hint_text(tr(de, "Textdatei mit Namen", "Text file with names"))
                        .desired_width(250.0),
                );
                load = ui.button(tr(de, "Laden", "Load")).clicked();
                edit = ui
                    .button(tr(de, "Im Editor", "In the editor"))
                    .tip(tr(
                        de,
                        "Öffnet die Liste im Editor. Dort speichern, dann hier \"Laden\".",
                        "Opens the list in the editor. Save it there, then \"Load\" here.",
                    ))
                    .clicked();
            });
            if let Some((s, true)) = &self.status {
                ui.colored_label(ui.visuals().error_fg_color, s);
            }
            more::buttons(ui, |ui| {
                ok = more::push(ui, "OK");
                unlist = more::push_if(ui, on, tr(de, "Wieder Masken", "Use the masks"));
                quit = more::push(ui, tr(de, "Abbrechen", "Cancel"));
            });
        });
        let told = if load {
            read_names(&path, de).map(|t| text = t)
        } else if edit {
            self.edit_list(&text, editor).map(|p| path = p).map_err(|e| e.to_string())
        } else {
            Ok(())
        };
        if load || edit {
            self.status = told.err().map(|e| (e, true));
        }
        if ok {
            self.manual = Some(text.lines().map(str::to_string).collect());
        } else if unlist {
            self.manual = None;
        } else if !(quit || closed) {
            self.list_win = Some((text, path));
        }
    }

    /// Writes the list to a text file of its own and opens that in the editor. Returns its path.
    fn edit_list(&mut self, text: &str, editor: &str) -> io::Result<String> {
        let p = tempfile::Builder::new().prefix("twin-panel-").suffix(".txt").tempfile()?.into_temp_path();
        // with a byte order mark every editor reads the umlauts
        fs::write(&p, format!("\u{feff}{text}\n"))?;
        fsops::edit(&p, editor)?;
        let path = p.text();
        self.list_file = Some(p);
        Ok(path)
    }

    /// The part chooser: from and to of the name or the extension, inserted as [N#-#] or [E#-#].
    fn part_window(&mut self, ctx: &egui::Context, de: bool) {
        let Some((ext, mut from, mut to)) = self.range else {
            return;
        };
        let (mut ok, mut quit) = (false, false);
        let closed = form::window(ctx, "renamer.range", tr(de, "Teil wählen", "Choose a part"), 300.0, |ui| {
            ui.horizontal(|ui| {
                ui.label(tr(de, "Von:", "From:"));
                ui.add(egui::DragValue::new(&mut from).range(1..=255));
                ui.label(tr(de, "bis:", "to:"));
                ui.add(egui::DragValue::new(&mut to).range(1..=255));
            });
            more::buttons(ui, |ui| {
                ok = ui.button(tr(de, "Einfügen", "Insert")).clicked();
                quit = more::push(ui, tr(de, "Abbrechen", "Cancel"));
            });
        });
        if ok {
            let (a, b) = (from.min(to), from.max(to));
            let text = format!("[{}{a}-{b}]", if ext { 'E' } else { 'N' });
            let k = ext as usize;
            let buf = if k == 0 { &mut self.rule.name } else { &mut self.rule.ext };
            put(ctx, self.ids[k], buf, &text);
            self.range = None;
        } else if quit || closed {
            self.range = None;
        } else {
            self.range = Some((ext, from, to));
        }
    }

    /// The name window for saved settings: stores the rule under the typed name.
    fn save_window(&mut self, ctx: &egui::Context, app: &mut App, de: bool) {
        let Some(mut name) = self.save.take() else {
            return;
        };
        let (mut ok, mut quit) = (false, false);
        let closed =
            form::window(ctx, "renamer.save", tr(de, "Einstellungen speichern", "Save settings"), 300.0, |ui| {
                let field = ui.add(
                    egui::TextEdit::singleline(&mut name)
                        .hint_text(tr(de, "Name der Einstellung", "Name of the settings"))
                        .desired_width(280.0),
                );
                let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                more::buttons(ui, |ui| {
                    let can = !name.trim().is_empty();
                    ok = more::push_if(ui, can, tr(de, "Speichern", "Save")) || (enter && can);
                    quit = more::push(ui, tr(de, "Abbrechen", "Cancel"));
                });
            });
        if ok {
            let name = name.trim().replace(['\t', '\n', '\r'], " ");
            store(&mut app.set, &name, &self.rule);
            app.save_conf();
            self.load = Some(name);
        } else if !(quit || closed) {
            self.save = Some(name);
        }
    }

    fn body(&mut self, ui: &mut egui::Ui, app: &mut App, f2: bool) -> Act {
        let ctx = ui.ctx().clone();
        self.masks(ui, app, &ctx);
        let mut act = self.options(ui, app, f2);
        self.list(ui, app.de);
        let b = self.bottom(ui, app.de);
        if b != Act::None {
            act = b;
        }
        act
    }
}

impl form::Tool for Renamer {
    fn show(&mut self, app: &mut App, ctx: &egui::Context, _enter: bool) -> bool {
        let de = app.de;
        let auto = std::mem::take(&mut self.auto);
        if auto > 0 {
            self.start(app, auto > 1);
        }
        if self.quit || auto > 0 {
            return !self.quit;
        }
        let f2 = ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::F2));
        let title = tr(de, "Mehrere umbenennen", "Rename several files");
        let mut act = Act::None;
        let closed = form::window(ctx, "renamer", title, 720.0, |ui| act = self.body(ui, app, f2));
        if let Some(r) = ctx.memory(|m| m.area_rect(egui::Id::unique("renamer"))) {
            self.rest = r.height() - self.list_h;
        }
        self.sub(ctx, app);
        match act {
            Act::Start => self.start(app, false),
            Act::Undo => self.undo(app),
            Act::Help => {
                app.info(tr(de, "Platzhalter", "Placeholders"), help(de));
                return true;
            }
            Act::Results => {
                let text = if self.result.is_empty() {
                    tr(de, "Noch nichts umbenannt.", "Nothing renamed yet.").to_string()
                } else {
                    self.result.join("\n")
                };
                app.info(tr(de, "Resultatliste", "Result list"), text);
                return true;
            }
            _ => {}
        }
        !closed && act != Act::Close
    }
}

/// The height of a list row: it follows the font like the rows on a `more::sheet`, but lies closer.
fn row_height(ui: &egui::Ui) -> f32 {
    ui.text_style_height(&egui::TextStyle::Body).ceil().max(18.0)
}

/// Paints one cell of a list row: column `i` of the row `rect`, `w` wide at most, with the text `t`.
fn cell(p: &egui::Painter, rect: Rect, w: f32, i: usize, t: &str, font: &egui::FontId, color: egui::Color32) {
    let x0 = rect.left() + COL[i];
    let x1 = rect.left() + COL.get(i + 1).copied().unwrap_or(w);
    let clip = Rect::from_min_max(pos2(x0, rect.top()), pos2((x1 - 4.0).max(x0), rect.bottom()));
    let (x, align) =
        if RIGHT_COL[i] { (x1 - 8.0, egui::Align2::RIGHT_CENTER) } else { (x0 + 4.0, egui::Align2::LEFT_CENTER) };
    p.with_clip_rect(clip).text(pos2(x, rect.center().y), align, t, font.clone(), color);
}

/// Paints row `i` of the list (the file `it` with its new name `row`) and selects it on a click.
fn list_row(
    ui: &mut egui::Ui,
    w: f32,
    sel: &mut Option<usize>,
    i: usize,
    it: &Item,
    row: &Row,
    text_col: egui::Color32,
) {
    let label = if row.new == it.name { it.name.clone() } else { format!("{} -> {}", it.name, row.new) };
    let (rect, _) = ui.allocate_exact_size(egui::vec2(w, row_height(ui)), egui::Sense::hover());
    let resp = ctl(ui, rect, ("renamer.row", i), egui::Sense::click(), egui::Role::ListBoxOption, &label);
    let p = ui.painter().clone();
    if *sel == Some(i) {
        p.rect_filled(rect, 0.0, ui.visuals().selection.bg_fill);
    }
    if resp.clicked() {
        *sel = Some(i);
    }
    let font = egui::TextStyle::Body.resolve(ui.style());
    let red = if row.bad.is_some() { ui.visuals().error_fg_color } else { text_col };
    for (c, t) in list_texts(it, row).iter().enumerate() {
        cell(&p, rect, w, c, t, &font, if c == 2 { red } else { text_col });
    }
}

/// The cells of a list row: old name, new extension, new name, size, date and folder.
fn list_texts(it: &Item, row: &Row) -> [String; 6] {
    let old_ext = mech::split_name(&it.name).1;
    let new_ext = mech::split_name(&row.new).1;
    let ext = if old_ext == new_ext { String::new() } else { new_ext.to_string() };
    let size = if it.is_dir { "<DIR>".to_string() } else { it.size.to_string() };
    let date = chrono::Local
        .timestamp_opt(it.mtime, 0)
        .single()
        .map(|d| d.format("%d.%m.%Y %H:%M:%S").to_string())
        .unwrap_or_default();
    [it.name.clone(), ext, row.new.clone(), size, date, it.dir.text()]
}

/// The entries of the saved-settings box: the hint, the defaults, the saved names, save and delete.
/// Also returns the index of "save".
fn saved_entries(de: bool, names: &[String]) -> (Vec<String>, usize) {
    let mut lst: Vec<String> =
        vec![tr(de, "F2 Vorlagen", "F2 Presets").into(), tr(de, "<Standard>", "<Default>").into()];
    lst.extend(names.iter().cloned());
    let save_at = lst.len();
    lst.push(tr(de, "Einstellungen speichern", "Save settings").into());
    lst.push(tr(de, "Eintrag löschen", "Delete entry").into());
    (lst, save_at)
}

/// The plugin menu of the name mask: each property puts its placeholder into the name.
fn plugin_menu(ui: &mut egui::Ui, de: bool, edits: &mut MaskEdits) {
    let b = egui::Button::new("[=?] Plugin").min_size(egui::vec2(94.0, 20.0));
    // in a row of its own: the text stands in the middle then
    ui.horizontal(|ui| {
        let b = ui.add(b);
        egui::Popup::menu(&b).show(|ui| {
            look::menu_rows(ui, Some(b.rect), |ui| {
                for (i, name) in props::names(de, false) {
                    if ui.button(name).clicked() {
                        edits.ins.push((0, format!("[={}.{}]", props::SOURCE, props::PROPS[i].en)));
                        ui.close();
                    }
                }
            })
        })
    });
}

/// The menu with all the other placeholders of mask `k`.
fn more_menu(ui: &mut egui::Ui, de: bool, k: usize, edits: &mut MaskEdits) {
    let b = egui::Button::new(tr(de, "Weitere ...", "More ...")).min_size(egui::vec2(94.0, 20.0));
    // in a row of its own: the text stands in the middle then
    ui.horizontal(|ui| {
        let b = ui.add(b);
        egui::Popup::menu(&b).show(|ui| {
            look::menu_rows(ui, Some(b.rect), |ui| {
                for (t, g, e) in MORE {
                    if ui.button(format!("{t}   {}", tr(de, g, e))).clicked() {
                        edits.ins.push((k, t.into()));
                        ui.close();
                    }
                }
            })
        })
    });
}

/// A button of a key row of the masks, as wide as the row.
fn key_btn(ui: &mut egui::Ui, label: &str) -> bool {
    // look: a little lower than the button, as the rows stand close; it grows with the font like the button does
    let high = ui.spacing().interact_size.y - 6.0;
    ui.add_sized([94.0, high], egui::Button::new(label)).clicked()
}

/// A titled box of the window with a fixed width.
fn group(ui: &mut egui::Ui, w: f32, title: &str, body: impl FnOnce(&mut egui::Ui)) {
    ui.vertical(|ui| {
        ui.set_width(w);
        ui.label(egui::RichText::new(title).small());
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.set_width(w - 14.0);
            body(ui);
        });
    });
}

fn help(de: bool) -> &'static str {
    tr(
        de,
        "[N] Name, [E] Erweiterung, [A] beides; [P] Ordner, [G] Ordner darüber, [B2] zwei Ebenen höher, [B+1] erster Ordner nach dem Laufwerk\n\
         [N2-5] Zeichen 2 bis 5, [N2,5] 5 Zeichen ab Zeichen 2, [N2-] ab Zeichen 2, [N2--3] bis zum drittletzten\n\
         [N-5-] die letzten 5, [N-5,2] 2 Zeichen ab dem fünftletzten, [N-5] nur das fünftletzte; ebenso bei E, A, P, G und [B2_1-3]\n\
         [N01-4] füllt kurze Teile links mit Nullen auf, [N 1-4] mit Leerzeichen\n\
         [C] Zähler, [C10+5:3] ab 10, Schritt 5, 3 Stellen, [C:0] Stellen automatisch, [Ca] Buchstaben, [C1+1/10] zählt alle 10 Dateien weiter, [c] Anzahl\n\
         [Y] [y] [M] [D] Jahr, Jahr kurz, Monat, Tag; [h] [H] [i] Stunde, 12-Stunden-Uhr, am/pm; [m] [s] Minute, Sekunde; [YMD] [hms] zusammen\n\
         [d] Datum als Text, [t] Uhrzeit als Text, [T:%Y%m%d] beliebiges Datumsformat\n\
         [T1] [T2] [T4] ab hier zählt: Dateidatum, jetzt, Aufnahme des Fotos (ohne sie bleibt der Name); [T1+90m] verschoben um s, m, h, D, M, Y\n\
         [U] [L] [F] [n] ab hier groß, klein, Wortanfänge groß, wie geschrieben\n\
         [S] Größe in Bytes, [=intern.Größe] Eigenschaft der Datei, [I] Ordner haben keine Erweiterung\n\
         [[] und []] eckige Klammern; %VAR% und [%VAR%1-5] Umgebungsvariable\n\
         Ein / (unter Windows auch \\) im neuen Namen legt Unterordner an.\n\
         RegEx beim Ersetzen: $1 Gruppe, \\U \\L \\E ab hier groß, klein, wieder normal\n\
         Liste: Klick auf den Spaltenkopf sortiert, Umschalt+Pfeil verschiebt, Entf nimmt die Datei heraus",
        "[N] name, [E] extension, [A] both; [P] folder, [G] folder above it, [B2] two levels up, [B+1] first folder after the drive\n\
         [N2-5] characters 2 to 5, [N2,5] 5 characters from 2, [N2-] from 2 to the end, [N2--3] up to the third from the end\n\
         [N-5-] the last 5, [N-5,2] 2 characters from the fifth last, [N-5] only that one; the same with E, A, P, G and [B2_1-3]\n\
         [N01-4] fills short parts up with zeros on the left, [N 1-4] with spaces\n\
         [C] counter, [C10+5:3] from 10, step 5, 3 digits, [C:0] digits as needed, [Ca] letters, [C1+1/10] one more every 10 files, [c] number of files\n\
         [Y] [y] [M] [D] year, short year, month, day; [h] [H] [i] hour, 12-hour clock, am/pm; [m] [s] minute, second; [YMD] [hms] together\n\
         [d] date as text, [t] time as text, [T:%Y%m%d] any date format\n\
         [T1] [T2] [T4] from here on: the file's date, now, when the photo was taken (without it the name stays); [T1+90m] moved by s, m, h, D, M, Y\n\
         [U] [L] [F] [n] from here upper, lower, word starts upper, as typed\n\
         [S] size in bytes, [=intern.Size] a property of the file, [I] folders have no extension\n\
         [[] and []] square brackets; %VAR% and [%VAR%1-5] environment variable\n\
         A / (on Windows \\ too) in the new name makes subfolders.\n\
         RegEx replacement: $1 group, \\U \\L \\E from here upper, lower, back to normal\n\
         List: click a column head to sort, Shift+arrow moves, Del takes the file out",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::e2e::*;
    use crate::Dlg;
    use eframe::egui::Key;
    use egui::Role;

    fn stamp() -> i64 {
        chrono::Local.with_ymd_and_hms(2024, 3, 5, 14, 7, 9).unwrap().timestamp()
    }

    /// The new name of `name` (in folder "", list position 0) with the rule.
    fn ren(rule: &Rule, name: &str) -> String {
        at(name, 0, rule)
    }

    fn at(name: &str, index: usize, rule: &Rule) -> String {
        new_name(rule, &src(Path::new(""), name, index))
    }

    fn src<'a>(dir: &'a Path, name: &'a str, index: usize) -> Src<'a> {
        Src { dir, name, mtime: stamp(), ms: None, size: 5, is_dir: false, index, total: 12, clip: "" }
    }

    fn plan(items: &[Item], rule: &Rule, manual: Option<&[String]>, clip: &str, de: bool) -> Vec<Row> {
        super::plan(items, rule, manual, clip, de, &mut Taken::default())
    }

    fn move_all(pairs: &[(PathBuf, PathBuf)], back: bool) -> Result<(), Stopped> {
        super::move_all(pairs, back, true, &tools::Stop::default(), &Mutex::default())
    }

    /// Does only the first `n` renames, like a run that was cut off.
    fn cut_off(pairs: &[(PathBuf, PathBuf)], back: bool, n: usize) {
        let all = steps(pairs, back);
        shift_all(&all[..n], &mut 0, &mut Vec::new(), &tools::Stop::default(), &Mutex::default()).unwrap();
    }

    fn mask(name: &str, ext: &str) -> Rule {
        Rule { name: name.into(), ext: ext.into(), ..Rule::default() }
    }

    #[test]
    fn counts_clipboard_and_milliseconds() {
        // 12 files, counter from 1: the last value is 12; [c2] with 3 digits
        assert_eq!(ren(&mask("[c2]", "[E]"), "a.txt"), "12.txt");
        assert_eq!(ren(&Rule { digits: 3, ..mask("[c2]", "[E]") }, "a.txt"), "012.txt");
        assert_eq!(ren(&Rule { digits: 4, ..mask("[c3]", "[E]") }, "a.txt"), "0012.txt");
        assert_eq!(ren(&mask("[c3]", "[E]"), "a.txt"), "12.txt");
        assert_eq!(ren(&Rule { start: 10, step: 5, ..mask("[c1]-[c3]", "[E]") }, "a.txt"), "12-65.txt");
        let with = |clip: &str| new_name(&mask("[X]", "[E]"), &Src { clip, ..src(Path::new(""), "a.txt", 0) });
        assert_eq!(with("ab?c\\[N]\r\nrest\r\n"), "ab_c_[N]_rest.txt", "bad characters go, brackets are text");
        assert_eq!(with(""), "a.txt", "no text on the clipboard: the name stays");
        assert_eq!(with("\r\n"), "a.txt");
        let plus = new_name(&mask("x[X+]", "[E]"), &Src { clip: "", ..src(Path::new(""), "a.txt", 0) });
        assert_eq!(plus, "x.txt", "[X+] gives nothing without text");
        assert_eq!(ren(&mask("[v]", "[E]"), "gone-file.txt"), "000.txt", "no file: no milliseconds");
        // the milliseconds belong to the time that is written: the file's, or another one from its switch on
        let d = std::env::temp_dir().join(format!("twin-renamer-millis-{}", std::process::id()));
        fs::create_dir_all(&d).unwrap();
        let f = fs::File::create(d.join("a.txt")).unwrap();
        f.set_modified(UNIX_EPOCH + std::time::Duration::from_millis(stamp() as u64 * 1000 + 789)).unwrap();
        let of = |m: &str| new_name(&mask(m, ""), &src(&d, "a.txt", 0));
        assert_eq!(of("[v]"), "789");
        assert!(of("[hms].[v]").ends_with(".789") && of("[sv]").ends_with("-789"));
        assert_eq!(new_name(&mask("[v]", ""), &Src { ms: Some(7), ..src(&d, "a.txt", 0) }), "007");
        let now: Vec<String> = (0..3)
            .map(|_| {
                std::thread::sleep(std::time::Duration::from_millis(3));
                of("[T2][v]")
            })
            .collect();
        assert!(now[0] != now[1] || now[1] != now[2], "[T2]: the milliseconds of now, not of the file: {now:?}");
        assert_eq!(of("[T2][T1][v]"), "789");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn ranges_pick_characters() {
        let r = mask("[N2-4]-[N3]-[N9-12]x[N0-2]", "[E]");
        assert_eq!(ren(&r, "abcdef.txt"), "bcd-c-xab.txt");
        assert_eq!(ren(&mask("[N2,3]", "[E]"), "abcdef.txt"), "bcd.txt");
        assert_eq!(ren(&mask("[N4-]", "[E]"), "abcdef.txt"), "def.txt");
        assert_eq!(ren(&mask("[N-2-]", "[E]"), "abcdef.txt"), "ef.txt");
        assert_eq!(ren(&mask("[N-3,2]", "[E]"), "abcdef.txt"), "de.txt");
        assert_eq!(ren(&mask("[N-9-]", "[E]"), "ab.txt"), "ab.txt");
        assert_eq!(ren(&mask("[N-2]_[N2--2]_[N-4--3]", "[E]"), "abcdef.txt"), "e_bcde_cd.txt");
        assert_eq!(ren(&mask("[N01-4]_[N 1-3]_[N-5]", "[E]"), "ab.txt"), "00ab_ ab_.txt");
        assert_eq!(ren(&mask("[E3-9]", "[N]"), "ab.txt"), "t.ab");
        assert_eq!(ren(&mask("[A2-3]", "[E]"), "abcd.txt"), "bc.txt");
    }

    #[test]
    fn unknown_brackets_stay_and_literal_brackets_work() {
        assert_eq!(ren(&mask("[Q][N][", "[E]"), "ab.txt"), "[Q]ab[.txt");
        assert_eq!(ren(&mask("[[][N][]]", "[E]"), "ab.txt"), "[ab].txt");
        assert_eq!(ren(&mask("[N-5x]", "[E]"), "ab.txt"), "[N-5x].txt");
        assert_eq!(ren(&Rule::default(), ".gitignore"), ".gitignore");
        assert_eq!(ren(&mask("[N]", "bak"), ".gitignore"), ".gitignore.bak");
    }

    #[test]
    fn date_and_time_fields() {
        assert_eq!(ren(&mask("[Y]-[M]-[D] [h]h[m]m[s]", ""), "x.txt"), "2024-03-05 14h07m09");
        assert_eq!(ren(&mask("[YMD]_[hms]", ""), "x.txt"), "2024-03-05_14-07-09");
        assert_eq!(ren(&mask("[d] [t]", ""), "x.txt"), "05.03.2024 14.07.09");
        let no_date = Src { mtime: i64::MIN, ..src(Path::new(""), "x.txt", 0) };
        assert_eq!(new_name(&mask("[Y]-[M]-[D] [h]h[m]", ""), &no_date), "-- h");
    }

    #[test]
    fn counter_group_and_inline() {
        let r = Rule { name: "[N]_[C]".into(), digits: 3, start: 5, step: 2, ..Rule::default() };
        assert_eq!(at("photo.JPG", 1, &r), "photo_007.JPG");
        assert_eq!(at("q.txt", 0, &mask("[C]", "[E]")), "1.txt");
        assert_eq!(at("q.txt", 2, &mask("[C10+5:3]", "[E]")), "020.txt");
        assert_eq!(at("q.txt", 1, &mask("[C+2]", "[E]")), "3.txt", "a step without a start counts from 1");
        assert_eq!(at("q.txt", 3, &Rule { letters: true, ..mask("[C]", "") }), "d");
        assert_eq!(at("q.txt", 0, &mask("[C:a]", "")), "a");
        assert_eq!(at("q.txt", 1, &mask("[Cz]", "")), "aa");
        assert_eq!(at("q.txt", 0, &mask("[C:0]", "")), "01", "as many digits as the twelfth file needs");
        assert_eq!(at("q.txt", 9, &mask("[C1+1/5:2]-[c]", "")), "02-12");
        assert_eq!(at("q.txt", 0, &mask("[C10:11]", "")), "[C10:11]", "up to 10 digits only");
    }

    #[test]
    fn case_placeholders_and_case_entries() {
        assert_eq!(ren(&mask("[U][N]x[n]y", "[E]"), "ab.txt"), "ABXy.txt");
        assert_eq!(ren(&mask("[L][N]", "[E]"), "AbC.TXT"), "abc.TXT");
        assert_eq!(ren(&mask("[F][N]", "[E]"), "hello big-world.txt"), "Hello Big-World.txt");
        assert_eq!(ren(&mask("[U]a[]]b", ""), "x.txt"), "A]B", "the bracket is upper case too");
        let c = |case: usize, s: &str| ren(&Rule { case, ..Rule::default() }, s);
        assert_eq!(c(0, "hELLO.TXT"), "hELLO.TXT");
        assert_eq!(c(1, "HeLLo.TXT"), "hello.txt");
        assert_eq!(c(2, "hello.txt"), "HELLO.TXT");
        assert_eq!(c(3, "hELLO.TXT"), "Hello.txt");
        assert_eq!(c(4, "the QUICK brown-fox.TXT"), "The Quick Brown-Fox.txt");
        assert_eq!(c(5, "the lord of the rings.txt"), "The Lord of the Rings.txt");
        assert_eq!(c(5, "a man in the sea.txt"), "A Man in the Sea.txt");
        assert_eq!(c(3, "ÄL-ÖL.txt"), "Äl-öl.txt", "umlauts take the case too");
    }

    #[test]
    fn plain_search_and_replace() {
        let s = |find: &str, replace: &str| Rule { find: find.into(), replace: replace.into(), ..Rule::default() };
        assert_eq!(ren(&s("a", "o"), "banana.txt"), "bonono.txt");
        assert_eq!(ren(&s("A", "o"), "banana.txt"), "bonono.txt", "without ^ upper and lower case match");
        assert_eq!(ren(&Rule { match_case: true, ..s("A", "o") }, "banana.txt"), "banana.txt");
        assert_eq!(ren(&s("a|n", "n|a"), "banana.txt"), "bnanan.txt", "the terms swap in one pass");
        assert_eq!(ren(&s("a|b", "x"), "abc.txt"), "xc.txt", "a missing replacement is empty");
        assert_eq!(ren(&s("a", "$1"), "banana.txt"), "b$1n$1n$1.txt", "$ is text here");
        assert_eq!(ren(&Rule { once: true, ..s("a", "o") }, "banana.txt"), "bonana.txt");
        assert_eq!(
            ren(&Rule { in_ext: false, ..s("t", "T") }, "text.txt"),
            "TexT.txt",
            "without [E] the extension stays"
        );
        assert_eq!(ren(&Rule { in_ext: true, ..s("t", "T") }, "text.txt"), "TexT.TxT");
        assert_eq!(ren(&s("(", "x"), "a(b.txt"), "axb.txt", "special characters are plain text");
        assert_eq!(ren(&s("", "x"), "ab.txt"), "ab.txt");
        assert_eq!(ren(&s(".jpeg", ".jpg"), "a.jpeg"), "a.jpg", "a term may span the dot");
        assert_eq!(
            ren(&Rule { once: true, ..s("t", "T") }, "text.txt"),
            "Text.txt",
            "1x: only the first match of the whole name"
        );
    }

    #[test]
    fn regex_search_and_replace() {
        let rx = |find: &str, replace: &str, subst: bool| Rule {
            find: find.into(),
            replace: replace.into(),
            regex: true,
            subst,
            ..Rule::default()
        };
        assert_eq!(ren(&rx(r"(\d+)", "<$1>", true), "img12_3.jpg"), "img<12>_<3>.jpg");
        assert_eq!(
            ren(&rx(r"(\d+)", "<$1>", false), "img12.jpg"),
            "<12>",
            "without Subst. the whole name is the replacement"
        );
        assert_eq!(
            ren(&Rule { in_ext: false, ..rx(r"(\d+)", "<$1>", false) }, "img12.jpg"),
            "<12>.jpg",
            "without [E] only the name is"
        );
        assert_eq!(ren(&rx(r"\.txt$", "", true), "a.txt"), "a", "an anchored search sees the extension");
        assert_eq!(ren(&rx(r"zzz", "<$1>", false), "img12.jpg"), "img12.jpg", "no match, no change");
        assert_eq!(ren(&rx("x|y", "-", true), "axbyc.doc"), "a-b-c.doc", "| is alternation in RegEx");
        assert_eq!(ren(&rx("[a-c]", "_", true), "abcd.txt"), "___d.txt");
        assert_eq!(
            ren(&Rule { once: true, ..rx("[a-z]", "_", true) }, "abc.txt"),
            "_bc.txt",
            "1x counts across the whole name"
        );
        assert!(rule_error(&rx("(", "", true), true).is_some());
        assert!(
            rule_error(&Rule { find: "(".into(), ..Rule::default() }, true).is_none(),
            "plain text is never invalid"
        );
    }

    #[test]
    fn saved_settings_round_trip() {
        let mut set = conf::Settings::default();
        let r = Rule {
            name: "[C]_[N2-]".into(),
            ext: "bak".into(),
            find: "a|b".into(),
            replace: "x|\ty".into(),
            case: 4,
            start: 10,
            step: 5,
            digits: 3,
            letters: false,
            match_case: true,
            once: true,
            in_ext: false,
            regex: true,
            subst: true,
            number_dupes: true,
        };
        store(&mut set, "mine", &r);
        assert_eq!(load(&set, "mine"), Some(Rule { replace: "x| y".into(), ..r.clone() }), "tabs become spaces");
        let r2 = Rule { letters: true, ..Rule::default() };
        store(&mut set, "mine", &r2);
        assert_eq!(saved_names(&set), ["mine"], "same name replaces the entry");
        assert_eq!(load(&set, "mine"), Some(r2));
        store(&mut set, "other", &Rule::default());
        forget(&mut set, "mine");
        assert_eq!(saved_names(&set), ["other"]);
        assert_eq!(load(&set, "mine"), None);
        // a damaged record is skipped, not read as something else
        set.set_recs("renames", &[vec!["bad".into(), "[N]".into()]]);
        assert_eq!(load(&set, "bad"), None);
    }

    #[test]
    fn names_that_cannot_be_used() {
        assert!(bad_name(""));
        assert!(bad_name("/abs"), "a leading separator would leave the folder");
        assert!(bad_name("a/../b"), "a dot part would leave the folder");
        assert!(bad_name("a//b"));
        assert!(!bad_name("sub/a-b.txt"), "a subfolder is a valid new name");
        assert!(!bad_name("a-b.txt"));
        if cfg!(windows) {
            assert!(bad_name("a:b"));
            assert!(bad_name("x."));
            assert!(bad_name("x "));
            assert!(bad_name("CON.txt"));
            assert!(bad_name("lpt3"));
            assert!(!bad_name("sub\\a"), "a backslash is a separator on Windows too");
            assert!(bad_name("sub\\..\\a"), "and a dot part is refused");
            assert!(!bad_name("COM0"));
            assert!(!bad_name("CONSOLE.txt"));
        } else {
            assert!(!bad_name("a:b"), "Linux takes colons");
            assert!(!bad_name("x "));
            assert!(!bad_name("CON.txt"));
            assert!(!bad_name("a\\b"), "a backslash is an ordinary character on Linux");
            assert!(bad_name("a\0b"));
        }
    }

    #[test]
    fn env_values_and_dated_text() {
        std::env::set_var("TWIN_RENAME_TEST", "xy");
        assert_eq!(ren(&mask("%TWIN_RENAME_TEST%-[N]", "[E]"), "a.txt"), "xy-a.txt");
        assert_eq!(ren(&mask("%TWIN_NO_SUCH_VAR_X%", ""), "a.txt"), "%TWIN_NO_SUCH_VAR_X%", "unknown stays as typed");
        assert_eq!(ren(&mask("50%%-[N]", "[E]"), "a.txt"), "50%%-a.txt");
        assert_eq!(ren(&mask("[T:%Y%m%d_%H%M]", ""), "a.txt"), "20240305_1407");
        assert_eq!(ren(&mask("[T:%Q]", ""), "a.txt"), "[T:%Q]", "an invalid format stays as typed");
    }

    #[test]
    fn regex_case_switches() {
        let rx = |find: &str, replace: &str| Rule {
            find: find.into(),
            replace: replace.into(),
            regex: true,
            subst: true,
            ..Rule::default()
        };
        assert_eq!(ren(&rx(r"(\w+)", r"\U$1\E!"), "abc.txt"), "ABC!.TXT!", "every match, the extension too");
        assert_eq!(ren(&rx(r"(\w)(\w+)", r"\U$1\L$2"), "hELLO.txt"), "Hello.Txt", "every word matches");
        assert_eq!(ren(&rx(r"(\w+)", r"\L$1"), "ABC.txt"), "abc.txt");
    }

    #[test]
    fn numbering_and_lists() {
        let base = std::env::temp_dir().join(format!("twin-renamer-num-{}", std::process::id()));
        let b = base.to_str().unwrap().to_string();
        let list = vec![it(&b, "a.txt", 0), it(&b, "b.txt", 1), it(&b, "c.txt", 2)];
        let numbered = Rule { name: "x".into(), number_dupes: true, ..Rule::default() };
        let names: Vec<String> = plan(&list, &numbered, None, "", true).into_iter().map(|r| r.new).collect();
        assert_eq!(names, ["x.txt", "x-2.txt", "x-3.txt"]);
        // a name a file outside the list already has is skipped
        fs::create_dir_all(&base).unwrap();
        fs::write(base.join("x-2.txt"), "t").unwrap();
        let names: Vec<String> = plan(&list[..2], &numbered, None, "", true).into_iter().map(|r| r.new).collect();
        assert_eq!(names, ["x.txt", "x-3.txt"]);
        let _ = fs::remove_dir_all(&base);
        // a list gives the names in its order; an empty line keeps the name
        let lines = vec!["one.txt".to_string(), String::new(), " three.txt ".to_string()];
        let rows = plan(&list, &Rule::default(), Some(&lines), "", true);
        assert_eq!(rows.iter().map(|r| r.new.as_str()).collect::<Vec<_>>(), ["one.txt", "b.txt", "three.txt"]);
    }

    #[test]
    fn folders_sizes_and_other_times() {
        let dir = if cfg!(windows) { Path::new("C:\\alben\\2024\\meer") } else { Path::new("/alben/2024/meer") };
        let new = |m: &str| new_name(&mask(m, ""), &src(dir, "a.txt", 0));
        assert_eq!(new("[P]_[G]_[B0]_[B2]"), "meer_2024_meer_alben");
        assert_eq!(new("[P1-2]_[G-2-]_[B2_1]_[B9]"), "me_24_a_");
        assert_eq!(new("[B+1]"), if cfg!(windows) { "alben" } else { "2024" });
        assert_eq!(new("[S]_[y]_[H][i]"), "5_24_02pm");
        assert_eq!(new("[YMD hms]"), "2024-03-05_14-07-09");
        assert_eq!(new("[T1+60m][h]_[T1-5D][M][D]_[T1+1Y][Y]"), "15_0229_2025");
        assert_eq!(new("[T1+1x]"), "[T1+1x]");
        let folder = Src { is_dir: true, ..src(dir, "v1.2", 0) };
        assert_eq!(new_name(&mask("[N]-x[I]", "[E]"), &folder), "v1.2-x");
        assert_eq!(new_name(&mask("[N]-x", "[E]"), &folder), "v1-x.2");
    }

    #[test]
    fn photo_time_comes_from_the_camera_data() {
        let d = std::env::temp_dir().join(format!("twin-renamer-exif-{}", std::process::id()));
        fs::create_dir_all(&d).unwrap();
        let data = b"\xFF\xD8..Exif\0\0II*\0..2023:07:01 09:00:00\0..2022:06:30 18:15:00\0";
        fs::write(d.join("p.jpg"), data).unwrap();
        fs::write(d.join("q.jpg"), "2022:06:30 18:15:00 but no camera data").unwrap();
        let m = mask("[T4][YMD]", "[E]");
        assert_eq!(new_name(&m, &src(&d, "p.jpg", 0)), "2022-06-30.jpg");
        assert_eq!(new_name(&m, &src(&d, "q.jpg", 0)), "q.jpg", "without a time the name stays");
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn undo_file_keeps_several_runs() {
        let d = std::env::temp_dir().join(format!("twin-renamer-undo-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("old%09.txt"), "abc").unwrap();
        let one = undo_record(&[(d.join("old%09.txt"), d.join("new.txt"))]);
        fs::rename(d.join("old%09.txt"), d.join("new.txt")).unwrap();
        let two = undo_record(&[(d.clone(), PathBuf::from("a\tb"))]);
        assert_eq!(two[0].size, ANY, "a folder may change inside");
        let both = vec![one.clone(), two];
        assert_eq!(undo_parse(&undo_text(&both).unwrap()), Some(both.clone()));
        keep_runs(Some(&d), vec![both.clone(); RUNS].concat());
        assert_eq!(runs(Some(&d)).len(), RUNS, "the oldest runs go");
        assert!(as_left(&one[0].new, &one[0]));
        fs::write(d.join("new.txt"), "abcdef").unwrap();
        assert!(!as_left(&one[0].new, &one[0]), "changed after the run");
        assert!(!as_left(&d.join("gone"), &one[0]));
        assert!(undo_parse("other header\n").is_none());
        let _ = fs::remove_dir_all(&d);
    }

    fn it(dir: &str, name: &str, ord: usize) -> Item {
        Item { dir: PathBuf::from(dir), name: name.into(), is_dir: false, size: 1, mtime: stamp(), ord }
    }

    #[test]
    fn plan_finds_clashes() {
        let rule = |n: &str| Rule { name: n.into(), ..Rule::default() };
        let base = std::env::temp_dir().join(format!("twin-renamer-plan-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("sub")).unwrap();
        fs::write(base.join("taken.txt"), "x").unwrap();
        let b = base.to_str().unwrap().to_string();
        let list = vec![it(&b, "a.txt", 0), it(&b, "b.txt", 1)];
        // a swap of two names is no clash: each name leaves in the same run
        let swap = vec![it(&b, "b.txt", 0), it(&b, "a.txt", 1)];
        let p = plan(&swap, &rule("[N]"), None, "", true);
        assert!(p.iter().all(|r| r.bad.is_none()), "{p:?}");
        // two files, one name
        let p = plan(&list, &rule("z"), None, "", true);
        assert!(p.iter().all(|r| r.bad == Some("doppelt")), "{p:?}");
        // a name taken by a file outside the list
        let p = plan(&list[..1], &rule("taken"), None, "", true);
        assert_eq!(p[0].bad, Some("Name schon vergeben"));
        // a case-only change of a file is no clash
        let p = plan(&[it(&b, "taken.txt", 0)], &rule("TAKEN"), None, "", true);
        assert!(p[0].bad.is_none());
        // the same name in another folder is fine
        let sub = base.join("sub").to_str().unwrap().to_string();
        let other = vec![it(&b, "a.txt", 0), it(&sub, "b.txt", 1)];
        let p = plan(&other, &rule("same"), None, "", true);
        assert!(p.iter().all(|r| r.bad.is_none()), "{p:?}");
        // invalid names
        let p = plan(&list, &rule("x//y"), None, "", true);
        assert!(p.iter().all(|r| r.bad == Some("ungültiger Name")));
        let p = plan(&list[..1], &rule("a.txt/x"), None, "", true);
        assert_eq!(p[0].bad, Some("läge in sich selbst"));
        // a folder renamed together with a file inside it
        let mut tree = vec![it(&b, "sub", 0), it(&sub, "in.txt", 1)];
        tree[0].is_dir = true;
        let p = plan(&tree, &rule("[N]2"), None, "", true);
        assert_eq!(p[1].bad, Some("Ordner wird auch umbenannt"));
        // two levels down: the renamed folder is an ancestor of the file's folder
        let deep = base.join("sub").join("deep").to_str().unwrap().to_string();
        let mut tree = vec![it(&b, "sub", 0), it(&deep, "d.txt", 1)];
        tree[0].is_dir = true;
        let p = plan(&tree, &rule("[N]2"), None, "", true);
        assert_eq!(p[1].bad, Some("Ordner wird auch umbenannt"), "{p:?}");
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn move_all_swaps_and_rolls_back() {
        let d = std::env::temp_dir().join(format!("twin-renamer-move-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("a"), "A").unwrap();
        fs::write(d.join("b"), "B").unwrap();
        let swap = vec![(d.join("a"), d.join("b")), (d.join("b"), d.join("a"))];
        move_all(&swap, false).unwrap();
        assert_eq!(
            (fs::read_to_string(d.join("a")).unwrap(), fs::read_to_string(d.join("b")).unwrap()),
            ("B".into(), "A".into())
        );
        // the second target exists outside the run: nothing may stay moved
        fs::write(d.join("taken"), "T").unwrap();
        let bad = vec![(d.join("a"), d.join("c")), (d.join("b"), d.join("taken"))];
        let err = move_all(&bad, false).unwrap_err();
        assert!(err.whole && err.text.contains("unverändert"), "{err:?}");
        assert_eq!(fs::read_to_string(d.join("a")).unwrap(), "B");
        assert_eq!(fs::read_to_string(d.join("b")).unwrap(), "A");
        assert_eq!(fs::read_to_string(d.join("taken")).unwrap(), "T");
        assert!(!d.join("c").exists());
        let names: Vec<String> =
            fs::read_dir(&d).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        assert!(names.iter().all(|n| !n.starts_with(".twin")), "{names:?}");
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn property_placeholder_reads_the_file() {
        let d = std::env::temp_dir().join(format!("twin-renamer-prop-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        let inner = d.join("outer").join("inner");
        fs::create_dir_all(&inner).unwrap();
        fs::write(inner.join("five.txt"), "12345").unwrap();
        let src = src(&inner, "five.txt", 0);
        assert_eq!(new_name(&mask("[=intern.Size]", "[E]"), &src), "5.txt");
        assert_eq!(new_name(&mask("[P]_[G]", "[E]"), &src), "inner_outer.txt");
        // an unknown source or property stays as written
        assert_eq!(new_name(&mask("[=xx.Size]", ""), &src), "[=xx.Size]");
        assert_eq!(new_name(&mask("[=intern.Nope]", ""), &src), "[=intern.Nope]");
        fs::remove_dir_all(&d).unwrap();
    }

    /// Marks these names in the active panel and opens the tool with Ctrl+M.
    fn open(r: &mut Rig, names: &[&str]) {
        r.mark(names);
        r.key(egui::Key::M, CTRL);
        assert!(matches!(r.app.dlg, Dlg::Tool(_)), "the tool is not open");
    }

    #[test]
    fn tool_renames_undoes_and_reports() {
        let mut r = Rig::plain("renamer-run", &[("one.txt", "1"), ("two.txt", "2"), ("keep.doc", "k")]);
        open(&mut r, &["one.txt", "two.txt"]);
        r.fill(0, "img[C]");
        r.fill(1, "[E]");
        assert!(r.sees(Role::ListBoxOption, "one.txt -> img1.txt"), "{:?}", r.labels(Role::ListBoxOption));
        assert!(r.sees(Role::ListBoxOption, "two.txt -> img2.txt"));
        r.click(Role::Button, "Start!", 0);
        r.wait();
        assert!(matches!(r.app.dlg, Dlg::Tool(_)), "the window stays open after Start!");
        assert_eq!(r.names(0), ["..", "img1.txt", "img2.txt", "keep.doc"]);
        assert_eq!(r.read("img1.txt"), "1");
        assert!(!r.has("one.txt"));
        // undo puts the names back
        r.click(Role::Button, "Rückgängig", 0);
        r.wait();
        assert_eq!(r.names(0), ["..", "keep.doc", "one.txt", "two.txt"]);
        assert_eq!(r.read("two.txt"), "2");
        // the result list shows the last run
        r.click(Role::Button, "Start!", 0);
        r.wait();
        r.click(Role::Button, "Resultatliste", 0);
        let (_, text) = r.info();
        assert!(text.contains("one.txt -> img1.txt"), "{text}");
        r.key(Key::Enter, NONE);
        r.click(Role::Button, "Schließen", 0);
        assert!(r.calm());
        assert_eq!(r.names(0), ["..", "img1.txt", "img2.txt", "keep.doc"]);
    }

    #[test]
    fn tool_blocks_clashes_and_bad_masks() {
        let mut r = Rig::plain("renamer-block", &[("a.txt", "a"), ("b.txt", "b")]);
        open(&mut r, &["a.txt", "b.txt"]);
        r.fill(0, "same");
        r.fill(1, "[E]");
        assert!(!r.sees(Role::Button, "Start!"), "two files, one name: no start");
        r.fill(0, "[N]//x");
        assert!(!r.sees(Role::Button, "Start!"), "a folder without a name is refused");
        r.fill(0, "[C]");
        assert!(r.sees(Role::Button, "Start!"));
        r.click(Role::CheckBox, "RegEx", 0);
        r.fill(2, "(");
        assert!(!r.sees(Role::Button, "Start!"), "an invalid regular expression blocks the run");
        r.key(Key::Escape, NONE);
        assert!(r.calm());
        assert_eq!(r.names(0), ["..", "a.txt", "b.txt"]);
    }

    #[test]
    fn tool_keys_order_and_saved_settings() {
        let mut r = Rig::plain("renamer-order", &[("a.txt", "a"), ("b.txt", "b"), ("c.txt", "c")]);
        open(&mut r, &["a.txt", "b.txt", "c.txt"]);
        r.fill(0, "f[C]");
        r.click(Role::ListBoxOption, "a.txt -> f1.txt", 0);
        r.key(Key::ArrowDown, SHIFT);
        assert!(
            r.sees(Role::ListBoxOption, "b.txt -> f1.txt"),
            "the counter follows the order: {:?}",
            r.labels(Role::ListBoxOption)
        );
        assert!(r.sees(Role::ListBoxOption, "a.txt -> f2.txt"));
        // F2 opens the list of saved settings
        r.key(Key::F2, NONE);
        assert!(r.popup());
        r.key(Key::Escape, NONE);
        r.click(Role::Button, "Schließen", 0);
        assert!(r.calm());
    }

    #[test]
    fn a_long_list_knows_the_names_in_the_folder() {
        let d = std::env::temp_dir().join(format!("twin-renamer-taken-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        let b = d.to_str().unwrap().to_string();
        let list: Vec<Item> = (0..FEW).map(|i| it(&b, &format!("{i}.txt"), i)).collect();
        for i in &list {
            fs::write(i.path(), "x").unwrap();
        }
        fs::write(d.join("Taken.txt"), "x").unwrap();
        let mut names: Vec<String> = (1..=FEW).map(|i| format!("{i}.txt")).collect();
        names[3] = "Taken.txt".into();
        names[4] = "taken.TXT".into();
        names[5] = "new/6.txt".into();
        let mut taken = Taken::default();
        let mut bad = |names: &[String]| -> Vec<usize> {
            let rows = super::plan(&list, &Rule::default(), Some(names), "", true, &mut taken);
            rows.iter().enumerate().filter(|(_, r)| r.bad.is_some()).map(|(i, _)| i).collect()
        };
        // 1.txt to 19.txt leave in the same run
        assert_eq!(bad(&names), if cfg!(windows) { vec![3, 4] } else { vec![3] });
        names[4] = "free.txt".into();
        assert_eq!(bad(&names), [3], "a name in use is found once more without reading the folder again");
        let _ = fs::remove_dir_all(&d);
    }

    /// What file `k` of `mixed` holds: its own name. Those of the chain are as big as each other.
    fn text_of(old: &str, k: usize) -> String {
        old.repeat(k.max(2) + 1)
    }

    /// A folder with files of the same age, and pairs of it: a chain, a swap, a new case, a subfolder.
    fn mixed(name: &str) -> (PathBuf, Vec<(PathBuf, PathBuf)>) {
        let d = std::env::temp_dir().join(format!("twin-renamer-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        let names = [("1", "2"), ("2", "3"), ("3", "4"), ("a", "b"), ("b", "a"), ("case", "CASE"), ("x", "sub/y")];
        for (k, (old, _)) in names.iter().enumerate() {
            let mut f = fs::File::create(d.join(old)).unwrap();
            f.write_all(text_of(old, k).as_bytes()).unwrap();
            f.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000)).unwrap();
        }
        (d.clone(), names.iter().map(|(a, b)| (d.join(a), d.join(b))).collect())
    }

    /// The files of `mixed` have their names again, and nothing else is there.
    fn as_before(d: &Path, pairs: &[(PathBuf, PathBuf)]) {
        for (k, (old, _)) in pairs.iter().enumerate() {
            assert_eq!(fs::read_to_string(old).unwrap(), text_of(&base_name(old), k));
        }
        let files = fs::read_dir(d).unwrap().filter(|e| e.as_ref().unwrap().path().is_file()).count();
        assert_eq!(files, pairs.len());
    }

    #[test]
    fn only_a_ring_needs_another_name_on_the_way() {
        let (d, pairs) = mixed("steps");
        let waits: Vec<String> = steps(&pairs, false)
            .iter()
            .filter(|(k, _, to)| *to != pairs[*k].1)
            .map(|(_, from, to)| format!("{} {}", base_name(from), base_name(to)))
            .collect();
        let case = cfg!(windows).then_some("case .twin-rename-case");
        assert_eq!(waits, ["a .twin-rename-a"].into_iter().chain(case).collect::<Vec<_>>());
        move_all(&pairs, false).unwrap();
        assert_eq!(fs::read_to_string(d.join("4")).unwrap(), "333");
        assert_eq!(fs::read_to_string(d.join("sub").join("y")).unwrap(), "xxxxxxx");
        assert!(fs::read_dir(&d).unwrap().any(|e| e.unwrap().file_name() == "CASE"));
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_run_that_was_cut_off_can_be_taken_back() {
        let (d, pairs) = mixed("cut");
        let run = undo_record(&pairs);
        let undo = || {
            let (back, changed) = way_back(&run);
            assert!(changed.is_empty(), "{changed:?}");
            back
        };
        for n in 0..=steps(&pairs, false).len() {
            cut_off(&pairs, false, n);
            // the undo can be cut off too
            let back = undo();
            cut_off(&back, true, steps(&back, true).len() / 2);
            move_all(&undo(), true).unwrap();
            as_before(&d, &pairs);
        }
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_failed_run_puts_swapped_files_back() {
        let (d, mut pairs) = mixed("back");
        fs::create_dir(d.join("in the way")).unwrap();
        pairs[6].1 = d.join("in the way");
        let e = move_all(&pairs, false).unwrap_err();
        assert!(e.whole && e.text.contains("in the way"), "{e:?}");
        as_before(&d, &pairs);
        // the button that stops it
        let stop = tools::Stop::default();
        stop.store(true, Ordering::Relaxed);
        let e = super::move_all(&pairs, false, true, &stop, &Mutex::default()).unwrap_err();
        assert_eq!((e.whole, e.text.as_str()), (true, "Abgebrochen. Alle Namen sind unverändert."));
        // a name that was given away meanwhile stays, and the message says what the file is called now
        let swap = &pairs[3..5];
        cut_off(swap, false, 1);
        fs::write(&swap[0].0, "new").unwrap();
        assert_eq!(put_back(swap, &steps(swap, false)[..1], true), ["a (jetzt .twin-rename-a)"]);
        assert_eq!(fs::read_to_string(&swap[0].0).unwrap(), "new");
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_run_works_beside_the_window() {
        let mut r = Rig::plain("renamer-thread", &[("one.txt", "1"), ("two.txt", "2")]);
        open(&mut r, &["one.txt", "two.txt"]);
        r.fill(0, "img[C]");
        // another program takes the name before the run
        fs::write(r.p("img2.txt"), "other").unwrap();
        let (id, _) = r.find(Role::Button, "Start!", 0).unwrap();
        let click = egui::accesskit::ActionRequest {
            action: egui::accesskit::Action::Click,
            target_tree: egui::accesskit::TreeId::ROOT,
            target_node: id,
            data: None,
        };
        r.run(vec![egui::Event::AccessKitActionRequest(click)], NONE);
        assert!(r.app.busy.is_some(), "the run has a thread of its own");
        r.wait();
        assert!(r.info().1.contains("Alle Namen sind unverändert"));
        r.key(Key::Enter, NONE);
        // the window is back with its masks, and sees the other file now
        assert!(r.sees(Role::ListBoxOption, "two.txt -> img2.txt") && !r.sees(Role::Button, "Start!"));
        assert_eq!(
            (r.read("one.txt"), r.read("two.txt"), r.read("img2.txt")),
            ("1".into(), "2".into(), "other".into())
        );
    }

    #[test]
    fn the_list_is_as_high_as_the_window_allows() {
        let files: Vec<String> = (10..60).map(|i| format!("f{i}.txt")).collect();
        let mut r = Rig::plain("renamer-height", &files.iter().map(|f| (f.as_str(), "x")).collect::<Vec<_>>());
        r.mark(&files.iter().map(String::as_str).collect::<Vec<_>>());
        r.key(Key::M, CTRL);
        r.fill(0, "x[N]");
        let mut high = vec![];
        for (size, dpi) in [((1084.0, 761.0), "96"), ((900.0, 600.0), "96"), ((1084.0, 761.0), "154")] {
            r.size = size.into();
            r.dpi(dpi);
            high.push(r.find(Role::ListBoxOption, "f11.txt -> xf11.txt", 0).unwrap().1.height());
            // the buttons below the list end the dialog, which leaves only an edge of the window free
            let last = r.find(Role::Button, "Schließen", 0).unwrap().1.bottom();
            let edge = size.1 - 3.0 * step::L..size.1 - step::L;
            assert!(edge.contains(&last), "{size:?}, {dpi} dpi: the buttons end at {last}, not in {edge:?}");
        }
        assert!(high[2] > high[0], "the rows follow the font: {high:?}");
    }

    #[test]
    fn nothing_lies_on_top_of_each_other_with_a_big_font() {
        let mut r = Rig::plain("renamer-font", &[("a.txt", "x"), ("b.txt", "x")]);
        r.mark(&["a.txt", "b.txt"]);
        r.key(Key::M, CTRL);
        // two files with one name: the longest of the texts in front of the buttons
        r.fill(0, "same");
        for dpi in ["96", "154", "192"] {
            r.dpi(dpi);
            let at = |role, name| r.find(role, name, 0).unwrap_or_else(|| panic!("no {name}")).1.shrink(1.0);
            let button = |name| at(Role::Button, name);
            assert!(!button("[C] Zähler").intersects(button("Weitere ...")), "{dpi} dpi: the placeholders");
            assert!(!button("[hms] Zeit").intersects(button("[=?] Plugin")), "{dpi} dpi: the placeholders");
            let text = at(Role::Label, "Rot: ungültiger, doppelter oder schon vergebener Name.");
            assert!(!text.intersects(button("↶")), "{dpi} dpi: the text at {text:?}");
        }
    }
}
