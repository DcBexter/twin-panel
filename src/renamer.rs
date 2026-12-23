//! The multi-rename tool (Ctrl+M): the name and extension masks, search and replace, case, the
//! counter, saved settings, the list of files, the run with its undo and the result list.
//! `new_name` reads the masks for one file; the window draws the list and calls the engine.
use super::{conf, ctl, egui, pos2, props, tr, App, HashMap, Panel, Path, PathBuf, Rect, RED};
use crate::form;
use chrono::TimeZone;
use std::collections::HashSet;
use std::fmt::Write as _;
use std::rc::Rc;
use std::sync::Mutex;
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
    /// digits of the counter, 1 to 10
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
    /// position in the list: the counter counts from here
    pub index: usize,
}

/// Split at the last dot; a leading dot does not count.
fn split_ext(s: &str) -> (&str, &str) {
    match s.rfind('.') {
        Some(i) if i > 0 => (&s[..i], &s[i + 1..]),
        _ => (s, ""),
    }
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

/// The date and time fields of a time stamp in local time: day, month, year, hour, minute, second.
fn fields(mtime: i64) -> [String; 6] {
    match chrono::Local.timestamp_opt(mtime, 0).single() {
        Some(d) => ["%d", "%m", "%Y", "%H", "%M", "%S"].map(|f| d.format(f).to_string()),
        None => Default::default(),
    }
}

/// The part of `text` that `spec` picks: `2` (one character), `2-5`, `2-` (to the end), `2,3`
/// (three from the second), `-5-` (the last five), `-5,3` (three, starting five from the end).
/// None when the spec does not parse.
fn part(text: &str, spec: &str) -> Option<String> {
    if spec.is_empty() {
        return Some(text.into());
    }
    let l = text.chars().count();
    let (back, body) = match spec.strip_prefix('-') {
        Some(b) => (true, b),
        None => (false, spec),
    };
    let end = body.find(|c: char| !c.is_ascii_digit()).unwrap_or(body.len());
    let a: usize = body[..end].parse().ok()?;
    let tail = &body[end..];
    let (start, count) = if back {
        let start = l.saturating_sub(a);
        match tail {
            "-" => (start, usize::MAX),
            _ => (start, tail.strip_prefix(',')?.parse().ok()?),
        }
    } else {
        let from = a.max(1) - 1;
        match tail {
            "" => (from, 1),
            "-" => (from, usize::MAX),
            _ => match (tail.strip_prefix('-'), tail.strip_prefix(',')) {
                (Some(b), _) => {
                    let b: usize = b.parse().ok()?;
                    (from, (b + 1).saturating_sub(from + 1))
                }
                (_, Some(n)) => (from, n.parse().ok()?),
                _ => return None,
            },
        }
    };
    Some(text.chars().skip(start).take(count).collect())
}

/// The counter value of the `n`-th file: `start`, then `step` more each time, with `digits` digits,
/// or letters (a, b, ... z, aa ...).
fn count(start: u64, step: u64, digits: u8, letters: bool, n: usize) -> String {
    let v = start + step * n as u64;
    if letters {
        let mut v = v.max(1);
        let mut s = Vec::new();
        while v > 0 {
            v -= 1;
            s.push(b'a' + (v % 26) as u8);
            v /= 26;
        }
        s.reverse();
        String::from_utf8(s).unwrap_or_default()
    } else {
        format!("{v:0w$}", w = digits as usize)
    }
}

/// An inline counter `[C10+5:3]`: start, step, digits (or `a` for letters). Missing parts are 1.
fn inline(spec: &str) -> Option<(u64, u64, u8, bool)> {
    let (head, digits) = match spec.split_once(':') {
        Some((h, d)) => (h, Some(d)),
        None => (spec, None),
    };
    let (start, step) = match head.split_once('+') {
        Some((s, p)) => (s, Some(p)),
        None => (head, None),
    };
    let start = if start.is_empty() { 1 } else { start.parse().ok()? };
    let step = match step {
        Some(p) => p.parse().ok()?,
        None => 1,
    };
    let (digits, letters) = match digits {
        None => (1, false),
        Some("a") => (1, true),
        Some(d) => (d.parse::<u8>().ok().filter(|d| (1..=10).contains(d))?, false),
    };
    Some((start, step, digits, letters))
}

/// `[=intern.<Property>]`: the value of a property of the file (the names of `props::PROPS`, English or German).
fn property(spec: &str, src: &Src) -> Option<String> {
    let (who, name) = spec.split_once('.')?;
    if who != props::SOURCE {
        return None;
    }
    let i =
        props::PROPS.iter().position(|p| p.en == name).or_else(|| props::PROPS.iter().position(|p| p.de == name))?;
    let path = src.dir.join(src.name);
    let Ok(md) = fs::metadata(&path) else {
        return Some(String::new());
    };
    Some(props::get(i, &path, &md, &mut props::Cx::default()).text)
}

/// The name of the folder of the file (`grand` = the folder above it).
fn folder(dir: &Path, grand: bool) -> String {
    let d = if grand { dir.parent().unwrap_or(Path::new("")) } else { dir };
    d.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

/// The time stamp in `fmt` (chrono's strftime codes); None when the format is invalid.
/// An unreadable time stamp gives an empty text.
fn date_text(mtime: i64, fmt: &str) -> Option<String> {
    let mut s = String::new();
    if let Some(d) = chrono::Local.timestamp_opt(mtime, 0).single() {
        write!(s, "{}", d.format(fmt)).ok()?;
    }
    Some(s)
}

/// `%NAME%` in a mask becomes the value of that environment variable. An unknown name stays as typed.
// ponytail: the value goes into the mask before the brackets are read, so a value with "[" is read as a placeholder
fn env_vars(mask: &str) -> String {
    let mut out = String::new();
    let mut rest = mask;
    while let Some(i) = rest.find('%') {
        let after = &rest[i + 1..];
        let name = after.find('%').map(|j| (j, &after[..j]));
        match name {
            Some((j, n)) if !n.is_empty() && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') => {
                out.push_str(&rest[..i]);
                match std::env::var(n) {
                    Ok(v) => out.push_str(&v),
                    Err(_) => out.push_str(&rest[i..i + j + 2]),
                }
                rest = &after[j + 1..];
            }
            _ => {
                out.push_str(&rest[..=i]);
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// What a placeholder `[t]` gives (without the brackets); None = not a placeholder.
fn token(t: &str, src: &Src, rule: &Rule, base: &str, ext: &str) -> Option<String> {
    match t {
        "d" => return date_text(src.mtime, "%d.%m.%Y"),
        "t" => return date_text(src.mtime, "%H.%M.%S"),
        _ => {}
    }
    // [T:fmt] is any strftime text, e.g. [T:%Y%m%d_%H%M]; an invalid format stays as typed
    if let Some(f) = t.strip_prefix("T:") {
        return date_text(src.mtime, f);
    }
    if !t.is_empty() && t.chars().all(|c| "YMDhms".contains(c)) {
        let f = fields(src.mtime);
        let at = |c| match c {
            'D' => 0,
            'M' => 1,
            'Y' => 2,
            'h' => 3,
            'm' => 4,
            _ => 5,
        };
        return Some(t.chars().map(|c| f[at(c)].as_str()).collect::<Vec<_>>().join("-"));
    }
    let first = t.chars().next()?;
    let rest = &t[first.len_utf8()..];
    let full = if ext.is_empty() { base.to_string() } else { format!("{base}.{ext}") };
    match first {
        '=' => property(rest, src),
        'N' => part(base, rest),
        'E' => part(ext, rest),
        'A' => part(&full, rest),
        'P' | 'G' if rest.is_empty() => Some(folder(src.dir, first == 'G')),
        'C' if rest.is_empty() => {
            Some(count(rule.start as u64, rule.step as u64, rule.digits, rule.letters, src.index))
        }
        'C' => {
            let (start, step, digits, letters) = inline(rest)?;
            Some(count(start, step, digits, letters, src.index))
        }
        _ => None,
    }
}

/// The mask of one file with its placeholders filled in. `[U]` `[L]` `[F]` `[n]` switch the case
/// of the text from there on; `[[]` and `[]]` are brackets.
fn expand(mask: &str, src: &Src, rule: &Rule, base: &str, ext: &str) -> String {
    let (mut out, mut mode, mut word) = (String::new(), Mode::Keep, false);
    let mut rest = mask;
    while let Some(i) = rest.find('[') {
        push(&mut out, &rest[..i], mode, &mut word);
        let after = &rest[i + 1..];
        if let Some(r) = after.strip_prefix("[]") {
            push(&mut out, "[", mode, &mut word);
            rest = r;
            continue;
        }
        if let Some(r) = after.strip_prefix("]]") {
            push(&mut out, "]", mode, &mut word);
            rest = r;
            continue;
        }
        let Some(j) = after.find(']') else {
            rest = &rest[i..];
            break;
        };
        let t = &after[..j];
        let switch = match t {
            "U" => Some(Mode::Upper),
            "L" => Some(Mode::Lower),
            "F" => Some(Mode::Words),
            "n" => Some(Mode::Keep),
            _ => None,
        };
        if let Some(m) = switch {
            mode = m;
        } else if let Some(s) = token(t, src, rule, base, ext) {
            push(&mut out, &s, mode, &mut word);
        } else {
            // not a placeholder: the bracket stays, the text after it is read as usual
            push(&mut out, "[", mode, &mut word);
            rest = after;
            continue;
        }
        rest = &after[j + 1..];
    }
    push(&mut out, rest, mode, &mut word);
    out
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
            match split_ext(s) {
                (n, e) if !e.is_empty() => format!("{}.{}", f(n), e.to_lowercase()),
                _ => f(s),
            }
        }
        _ => s.into(),
    }
}

/// The new name of one file: masks, then search and replace, then the case entry.
pub fn new_name(rule: &Rule, src: &Src) -> String {
    let (base, ext) = split_ext(src.name);
    let nm = expand(&env_vars(&rule.name), src, rule, base, ext);
    let ex = expand(&env_vars(&rule.ext), src, rule, base, ext);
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
    case(&s, rule.case)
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
    let full: PathBuf = dir.join(n).components().collect();
    let s = full.to_string_lossy();
    if cfg!(windows) {
        s.to_lowercase()
    } else {
        s.into_owned()
    }
}

/// The second, third ... file that gets a name already given to an earlier one gets a counter:
/// `name-2.ext`. Names taken by a file of the list or outside it are skipped.
fn number_dupes(items: &[Item], news: &mut [String]) {
    let mut count: HashMap<String, usize> = HashMap::new();
    for (it, n) in items.iter().zip(news.iter()) {
        *count.entry(target_key(&it.dir, n)).or_default() += 1;
    }
    let mut taken: HashSet<String> = items.iter().map(|it| target_key(&it.dir, &it.name)).collect();
    taken.extend(count.keys().cloned());
    let mut seen: HashSet<String> = HashSet::new();
    for (it, n) in items.iter().zip(news.iter_mut()) {
        let k = target_key(&it.dir, n);
        if count[&k] < 2 || seen.insert(k) {
            continue;
        }
        let (base, ext) = split_ext(n);
        let (base, ext) = (base.to_string(), ext.to_string());
        let mut no = 2;
        loop {
            let cand = if ext.is_empty() { format!("{base}-{no}") } else { format!("{base}-{no}.{ext}") };
            let ck = target_key(&it.dir, &cand);
            if !taken.contains(&ck) && !it.dir.join(&cand).exists() {
                taken.insert(ck);
                *n = cand;
                break;
            }
            no += 1;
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
        self.dir.join(&self.name)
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
            let path = Path::new(&e.name);
            let dir = match path.parent() {
                Some(sub) if !sub.as_os_str().is_empty() => p.dir.join(sub),
                _ => p.dir.clone(),
            };
            Item {
                dir,
                name: path.file_name().map_or_else(|| e.name.clone(), |s| s.to_string_lossy().into_owned()),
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

/// The new names of the list with their clashes: two files with one name, a name that is taken
/// by a file outside the list, an invalid name, a file whose folder is renamed in the same run.
/// `manual` replaces the masks: line i is the new name of file i, an empty line keeps the name.
pub fn plan(items: &[Item], rule: &Rule, manual: Option<&[String]>, de: bool) -> Vec<Row> {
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
            None => new_name(rule, &Src { dir: &it.dir, name: &it.name, mtime: it.mtime, index: i }),
        })
        .collect();
    if rule.number_dupes {
        number_dupes(items, &mut news);
    }
    let key = target_key;
    let mut count: HashMap<String, usize> = HashMap::new();
    for (it, n) in items.iter().zip(&news) {
        *count.entry(key(&it.dir, n)).or_default() += 1;
    }
    let changed: Vec<bool> = items.iter().zip(&news).map(|(it, n)| *n != it.name).collect();
    // only a file whose name changes leaves its name in this run
    let olds: HashSet<String> =
        items.iter().zip(&changed).filter(|(_, c)| **c).map(|(it, _)| key(&it.dir, &it.name)).collect();
    // the folders renamed in this run, by their old path, with their index in the list
    let renamed: HashMap<PathBuf, usize> =
        items.iter().enumerate().filter(|(j, o)| changed[*j] && o.is_dir).map(|(j, o)| (o.path(), j)).collect();
    items
        .iter()
        .zip(&news)
        .enumerate()
        .map(|(i, (it, new))| {
            let bad = if !changed[i] {
                None
            } else if bad_name(new) {
                Some(tr(de, "ungültiger Name", "invalid name"))
            } else if count[&key(&it.dir, new)] > 1 {
                Some(tr(de, "doppelt", "duplicate"))
            } else if key(&it.dir, new) != key(&it.dir, &it.name)
                && !olds.contains(&key(&it.dir, new))
                && it.dir.join(new).exists()
            {
                Some(tr(de, "Name schon vergeben", "name taken"))
            } else if inside_renamed(&renamed, &it.dir, i) {
                Some(tr(de, "Ordner wird auch umbenannt", "its folder is renamed too"))
            } else {
                None
            };
            Row { new: new.clone(), bad }
        })
        .collect()
}

/// A file that is renamed while a folder it lies in is renamed too: its path would change under it.
/// `renamed` holds the folders of the run by path; one lookup per ancestor of `dir`.
fn inside_renamed(renamed: &HashMap<PathBuf, usize>, dir: &Path, i: usize) -> bool {
    dir.ancestors().any(|a| renamed.get(a).is_some_and(|&j| j != i))
}

fn base_name(p: &Path) -> String {
    p.file_name().map_or_else(String::new, |s| s.to_string_lossy().into_owned())
}

/// Moves every (from, to) pair. Each name goes through a temporary name first, so swaps work.
/// On the first error the moves made so far are taken back; the message says what happened.
pub fn move_all(pairs: &[(PathBuf, PathBuf)], de: bool) -> Result<(), String> {
    let tmp: Vec<PathBuf> = pairs
        .iter()
        .enumerate()
        .map(|(k, (f, _))| f.with_file_name(format!(".twin-rename-{}-{k}", std::process::id())))
        .collect();
    // per pair: 0 untouched, 1 at the temporary name, 2 at the new name
    let mut at = vec![0u8; pairs.len()];
    let Err((k, e)) = shift_all(pairs, &tmp, &mut at) else {
        return Ok(());
    };
    let stuck = put_back(pairs, &tmp, &at);
    Err(stop_message(de, &pairs[k].0, &e, &stuck))
}

/// Moves every file to its temporary name, then each of those to its new name. `at` records how far each got.
fn shift_all(pairs: &[(PathBuf, PathBuf)], tmp: &[PathBuf], at: &mut [u8]) -> Result<(), (usize, io::Error)> {
    for (k, (from, _)) in pairs.iter().enumerate() {
        if tmp[k].exists() {
            return Err((k, io::Error::other("temporary name taken")));
        }
        fs::rename(from, &tmp[k]).map_err(|e| (k, e))?;
        at[k] = 1;
    }
    for (k, (_, to)) in pairs.iter().enumerate() {
        if to.exists() {
            return Err((k, io::Error::other("the name exists")));
        }
        fs::rename(&tmp[k], to).map_err(|e| (k, e))?;
        at[k] = 2;
    }
    Ok(())
}

/// Puts the moved files back where they came from, last one first. Returns the names that did not go back.
fn put_back(pairs: &[(PathBuf, PathBuf)], tmp: &[PathBuf], at: &[u8]) -> Vec<String> {
    let mut stuck = Vec::new();
    for j in (0..pairs.len()).rev() {
        let back = match at[j] {
            2 => fs::rename(&pairs[j].1, &pairs[j].0),
            1 => fs::rename(&tmp[j], &pairs[j].0),
            _ => continue,
        };
        if back.is_err() {
            stuck.push(base_name(&pairs[j].0));
        }
    }
    stuck
}

/// The message for a run that stopped at the file `from` with the error `e`.
fn stop_message(de: bool, from: &Path, e: &io::Error, stuck: &[String]) -> String {
    let at_name = base_name(from);
    if stuck.is_empty() {
        format!(
            "{} {at_name}: {e}. {}",
            tr(de, "Abgebrochen bei", "Stopped at"),
            tr(de, "Alle Namen sind unverändert.", "All names are unchanged.")
        )
    } else {
        format!(
            "{} {at_name}: {e}. {} {}",
            tr(de, "Abgebrochen bei", "Stopped at"),
            tr(de, "Nicht zurückgesetzt:", "Could not put back:"),
            stuck.join(", ")
        )
    }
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
fn to_rec(name: &str, r: &Rule) -> Vec<String> {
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
        if digits == "a" { (1, true) } else { (digits.parse::<u8>().ok().filter(|d| (1..=10).contains(d))?, false) };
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

/// One renamed file as the undo keeps it: where it was, where it is, and how the new file looked
/// after the run, so an undo can see whether it was changed since.
#[derive(Clone, PartialEq, Debug)]
struct Undo {
    old: PathBuf,
    new: PathBuf,
    size: u64,
    mtime: i64,
}

const UNDO_FILE: &str = "renames-undo.txt";
const UNDO_HEAD: &str = "twin-panel-undo 1";
/// The last run when there is no settings folder (the picture mode keeps the person's files out).
static LAST: Mutex<Vec<Undo>> = Mutex::new(Vec::new());

fn mtime_secs(md: &fs::Metadata) -> i64 {
    md.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs() as i64)
}

/// The undo of the files a run has just moved. A file that cannot be read now gets a size that never matches.
fn undo_record(pairs: &[(PathBuf, PathBuf)]) -> Vec<Undo> {
    pairs
        .iter()
        .map(|(old, new)| {
            let (size, mtime) = fs::metadata(new).map_or((u64::MAX, 0), |m| (m.len(), mtime_secs(&m)));
            Undo { old: old.clone(), new: new.clone(), size, mtime }
        })
        .collect()
}

/// The text of the undo file: one line per file, tab-separated. None when a path holds a tab or a line break.
fn undo_text(recs: &[Undo]) -> Option<String> {
    let mut s = format!("{UNDO_HEAD}\n");
    for r in recs {
        let (o, n) = (r.old.to_str()?, r.new.to_str()?);
        if [o, n].iter().any(|p| p.contains(['\t', '\n', '\r'])) {
            return None;
        }
        let _ = writeln!(s, "{}\t{}\t{o}\t{n}", r.size, r.mtime);
    }
    Some(s)
}

fn undo_parse(text: &str) -> Option<Vec<Undo>> {
    let mut lines = text.lines();
    if lines.next()? != UNDO_HEAD {
        return None;
    }
    lines
        .map(|l| {
            let mut f = l.splitn(4, '\t');
            let size = f.next()?.parse().ok()?;
            let mtime = f.next()?.parse().ok()?;
            Some(Undo { size, mtime, old: f.next()?.into(), new: f.next()?.into() })
        })
        .collect()
}

/// The last run, from the undo file beside the settings (`dir`) or from memory when there is none.
fn last_run(dir: Option<&Path>) -> Vec<Undo> {
    match dir {
        Some(d) => fs::read_to_string(d.join(UNDO_FILE)).ok().and_then(|t| undo_parse(&t)).unwrap_or_default(),
        None => LAST.lock().map_or_else(|e| e.into_inner().clone(), |g| g.clone()),
    }
}

/// Keeps `recs` as the last run. The file is replaced in one step; when it cannot be written it is
/// removed, so an old run is never taken back by mistake.
fn keep_run(dir: Option<&Path>, recs: Vec<Undo>) {
    match dir {
        Some(d) => {
            let path = d.join(UNDO_FILE);
            let written = undo_text(&recs).is_some_and(|t| {
                let tmp = d.join(format!("{UNDO_FILE}.tmp"));
                fs::write(&tmp, t).and_then(|()| fs::rename(&tmp, &path)).is_ok()
            });
            if !written {
                let _ = fs::remove_file(&path);
            }
        }
        None => *LAST.lock().unwrap_or_else(|e| e.into_inner()) = recs,
    }
}

/// Each file must still be the one the run left: same size and time stamp.
fn check_undo(recs: &[Undo], de: bool) -> Result<(), String> {
    if recs.is_empty() {
        return Err(tr(de, "Nichts zum Zurücknehmen.", "Nothing to take back.").into());
    }
    let changed: Vec<String> = recs
        .iter()
        .filter(|r| !fs::metadata(&r.new).is_ok_and(|m| m.len() == r.size && mtime_secs(&m) == r.mtime))
        .map(|r| base_name(&r.new))
        .collect();
    if changed.is_empty() {
        return Ok(());
    }
    Err(format!(
        "{}: {}",
        tr(de, "Seit der Umbenennung geändert, nicht zurückgenommen", "Changed since the rename, not taken back"),
        changed.join(", ")
    ))
}

/// The text of a file of names. A file over 1 MiB is no list of names and is not read.
fn read_names(path: &str, de: bool) -> Result<String, String> {
    let p = Path::new(path.trim());
    let md = fs::metadata(p).map_err(|e| format!("{}: {e}", p.display()))?;
    if md.len() > 1 << 20 {
        return Err(tr(de, "Datei zu groß für eine Namenliste", "File too big for a name list").into());
    }
    fs::read_to_string(p).map_err(|e| format!("{}: {e}", p.display()))
}

/// The folder of the settings file, where the undo file goes. None in the picture mode.
fn settings_dir(app: &App) -> Option<PathBuf> {
    if app.shot.is_some() {
        return None;
    }
    super::conf_path()?.parent().map(Path::to_path_buf)
}

/// Creates the folders that the new names of `pairs` need.
fn make_dirs(pairs: &[(PathBuf, PathBuf)], de: bool) -> Result<(), String> {
    for (_, to) in pairs {
        if let Some(p) = to.parent().filter(|p| !p.exists()) {
            fs::create_dir_all(p).map_err(|e| format!("{}: {e}", tr(de, "Ordner anlegen", "Cannot create folder")))?;
        }
    }
    Ok(())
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
const DIGITS: [&str; 11] = ["1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "a"];
/// columns of the list: where each one starts, from the left edge
const COL: [f32; 6] = [0.0, 170.0, 210.0, 380.0, 440.0, 580.0];
const ROW: f32 = 18.0;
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
    /// new names typed or loaded as a list, one per file in list order (None = the masks decide)
    manual: Option<Vec<String>>,
    /// the window for the list: its text and the file name it was loaded from
    list_win: Option<(String, String)>,
    /// whether the last run can be taken back (the undo file or the memory has one)
    can_undo: bool,
    /// the lines of the last run: old -> new, and the error that stopped it
    result: Vec<String>,
    /// the status line: text, shown red when true
    status: Option<(String, bool)>,
    /// asked for by the command that opened the window: 1 rename at once, 2 and close after it
    auto: u8,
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
// ponytail: the undo here lives as long as the window
pub fn open(app: &mut App, items: Vec<Item>, arg: &str) {
    let arg = arg.trim();
    let name = arg.trim_start_matches('=');
    let auto = (arg.len() - name.len()).min(2) as u8;
    let mut w = Renamer::new(items);
    w.can_undo = !last_run(settings_dir(app).as_deref()).is_empty();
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
            manual: None,
            list_win: None,
            can_undo: false,
            result: Vec::new(),
            status: None,
            auto: 0,
        }
    }

    /// The new names of the list, worked out again only when the masks or the list changed.
    fn rows(&mut self, de: bool) -> Rc<Vec<Row>> {
        // the messages of a row are in the language they were worked out in
        let fresh = matches!(&self.cache, Some((r, i, m, l, _))
            if *r == self.rule && *i == self.items && *m == self.manual && *l == de);
        if !fresh {
            let rows = Rc::new(plan(&self.items, &self.rule, self.manual.as_deref(), de));
            self.cache = Some((self.rule.clone(), self.items.clone(), self.manual.clone(), de, rows));
        }
        self.cache.as_ref().map_or_else(|| Rc::new(Vec::new()), |c| Rc::clone(&c.4))
    }

    /// Runs the renames of the list. Returns the message when it failed.
    fn start(&mut self, app: &mut App) -> Option<String> {
        let de = app.de;
        let rows = self.rows(de);
        let pairs: Vec<(PathBuf, PathBuf)> = self
            .items
            .iter()
            .zip(rows.iter())
            .filter(|(it, r)| r.new != it.name)
            .map(|(it, r)| (it.path(), it.dir.join(&r.new)))
            .collect();
        if pairs.is_empty() {
            self.status = Some((tr(de, "Kein Name ändert sich.", "No name changes.").into(), false));
            return None;
        }
        let n = pairs.len();
        form::remember(&mut app.set, "renames.name", &self.rule.name);
        form::remember(&mut app.set, "renames.ext", &self.rule.ext);
        form::remember(&mut app.set, "renames.find", &self.rule.find);
        form::remember(&mut app.set, "renames.replace", &self.rule.replace);
        app.save_conf();
        let lines: Vec<String> = pairs.iter().map(|(a, b)| format!("{} -> {}", base_name(a), base_name(b))).collect();
        let res = make_dirs(&pairs, de).and_then(|()| move_all(&pairs, de));
        app.reload();
        match res {
            Ok(()) => {
                for (it, row) in self.items.iter_mut().zip(rows.iter()) {
                    if row.new != it.name {
                        it.name = row.new.clone();
                    }
                }
                self.status = Some((format!("{n} {}", tr(de, "Namen umbenannt.", "names renamed.")), false));
                keep_run(settings_dir(app).as_deref(), undo_record(&pairs));
                self.can_undo = true;
                self.result = lines;
                None
            }
            Err(e) => {
                self.status = Some((e.clone(), true));
                self.result = std::iter::once(e.clone()).chain(lines).collect();
                Some(e)
            }
        }
    }

    /// Takes back the last run: the files get their old names again. The run is read from the undo
    /// file, so it works after the window was closed; nothing moves when a file changed since.
    fn undo(&mut self, app: &mut App) -> Option<String> {
        let de = app.de;
        let dir = settings_dir(app);
        let recs = last_run(dir.as_deref());
        let back: Vec<(PathBuf, PathBuf)> = recs.iter().rev().map(|r| (r.new.clone(), r.old.clone())).collect();
        let res = check_undo(&recs, de).and_then(|()| move_all(&back, de));
        app.reload();
        match res {
            Ok(()) => {
                for r in &recs {
                    if let Some(it) = self.items.iter_mut().find(|it| it.path() == r.new) {
                        it.name = base_name(&r.old);
                    }
                }
                keep_run(dir.as_deref(), Vec::new());
                self.can_undo = false;
                self.status =
                    Some((tr(de, "Letzte Umbenennung zurückgenommen.", "Last rename taken back.").into(), false));
                None
            }
            Err(e) => {
                self.status = Some((e.clone(), true));
                Some(e)
            }
        }
    }

    /// The mask fields with the buttons that write placeholders into them.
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
                ids[1] = self.ext_mask(ui, &he, &mut edits);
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
        let id = form::field(ui, "renames.name", &mut self.rule.name, hist, 192.0).id;
        egui::Grid::new("renames.keys.name").num_columns(2).spacing([4.0, 3.0]).show(ui, |ui| {
            if key_btn(ui, "[N] Name") {
                edits.ins.push((0, "[N]".into()));
            }
            if key_btn(ui, "[YMD] Datum") {
                edits.ins.push((0, "[YMD]".into()));
            }
            ui.end_row();
            if key_btn(ui, "[N#-#] Teil") {
                edits.range = Some(false);
            }
            if key_btn(ui, "[hms] Zeit") {
                edits.ins.push((0, "[hms]".into()));
            }
            ui.end_row();
            if key_btn(ui, "[C] Zähler") {
                edits.ins.push((0, "[C]".into()));
            }
            plugin_menu(ui, de, edits);
            ui.end_row();
        });
        id
    }

    /// The extension mask: its field and the placeholder buttons. Returns the field's id.
    fn ext_mask(&mut self, ui: &mut egui::Ui, hist: &[String], edits: &mut MaskEdits) -> egui::Id {
        let id = form::field(ui, "renames.ext", &mut self.rule.ext, hist, 88.0).id;
        if key_btn(ui, "[E] Erw.") {
            edits.ins.push((1, "[E]".into()));
        }
        if key_btn(ui, "[E#-#] Teil") {
            edits.range = Some(true);
        }
        if key_btn(ui, "[C] Zähler") {
            edits.ins.push((1, "[C]".into()));
        }
        id
    }

    /// The search and replace fields, the options and the case choice.
    fn search(&mut self, ui: &mut egui::Ui, de: bool, hf: &[String], hr: &[String]) {
        egui::Grid::new("renames.search").num_columns(2).spacing([4.0, 3.0]).show(ui, |ui| {
            ui.label(tr(de, "Suchen nach:", "Search for:"));
            form::field(ui, "renames.find", &mut self.rule.find, hf, 170.0);
            ui.end_row();
            ui.label(tr(de, "Ersetzen durch:", "Replace with:"));
            form::field(ui, "renames.replace", &mut self.rule.replace, hr, 170.0);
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
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.checkbox(&mut self.rule.match_case, "^").on_hover_text(tr(
                de,
                "Groß und klein unterscheiden",
                "Tell capitals from small letters",
            ));
            ui.checkbox(&mut self.rule.once, "1x").on_hover_text(tr(
                de,
                "Nur das erste Vorkommen ersetzen",
                "Replace only the first match",
            ));
            ui.checkbox(&mut self.rule.in_ext, "[E]").on_hover_text(tr(
                de,
                "Die Suche gilt auch für die Erweiterung",
                "The search works in the extension too",
            ));
            ui.checkbox(&mut self.rule.regex, "RegEx").on_hover_text(tr(
                de,
                "Suchen mit regulären Ausdrücken, $1 für Gruppen",
                "Regular expressions, $1 for groups",
            ));
            ui.add_enabled(self.rule.regex, egui::Checkbox::new(&mut self.rule.subst, "Subst.")).on_hover_text(tr(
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
            let mut idx = if self.rule.letters { 10 } else { self.rule.digits.max(1) as usize - 1 };
            if form::combo(ui, "renames.digits", &mut idx, &DIGITS, 56.0) {
                self.rule.letters = idx == 10;
                self.rule.digits = if idx == 10 { 1 } else { idx as u8 + 1 };
            }
            ui.end_row();
        });
    }

    /// The list reload, the saved settings and the help button.
    fn options(&mut self, ui: &mut egui::Ui, app: &mut App, f2: bool) -> Act {
        let de = app.de;
        let mut act = Act::None;
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.rule.number_dupes, tr(de, "Doppelte nummerieren", "Number duplicates"))
                .on_hover_text(tr(
                    de,
                    "Gleiche neue Namen bekommen -2, -3 ... vor der Erweiterung",
                    "Equal new names get -2, -3 ... before the extension",
                ));
            if ui.button(tr(de, "Namenliste", "Name list")).clicked() {
                self.list_win = Some((self.manual.as_ref().map_or_else(String::new, |m| m.join("\n")), String::new()));
            }
            ui.add_space(12.0);
            if ui
                .button("⟲")
                .on_hover_text(tr(de, "Liste neu laden: alte Reihenfolge", "Reload the list: original order"))
                .clicked()
            {
                self.items.sort_by_key(|x| x.ord);
                self.sel = None;
            }
            ui.add_space(12.0);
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
            if ui.button("?").on_hover_text(tr(de, "Platzhalter erklären", "Explain the placeholders")).clicked() {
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
        // the keys first: the rows are worked out for the order on screen
        self.move_selected(ui);
        let rows = self.rows(de);
        let w = ui.available_width();
        let painter = ui.painter().clone();
        let (hdr, _) = ui.allocate_exact_size(egui::vec2(w, ROW), egui::Sense::hover());
        let head = [
            tr(de, "Alter Name", "Old name"),
            tr(de, "Erw.", "Ext."),
            tr(de, "Neuer Name", "New name"),
            tr(de, "Größe", "Size"),
            tr(de, "Datum", "Date"),
            tr(de, "Verzeichnis", "Folder"),
        ];
        let text_col = ui.visuals().text_color();
        for (i, t) in head.iter().enumerate() {
            cell(&painter, hdr, w, i, t, text_col);
        }
        let h = (ui.available_height() - 36.0).max(100.0);
        let items = &self.items;
        let sel = &mut self.sel;
        egui::ScrollArea::vertical().max_height(h).auto_shrink([false, false]).show_rows(
            ui,
            ROW,
            items.len(),
            |ui, range| {
                for i in range {
                    list_row(ui, w, sel, i, &items[i], &rows[i], text_col);
                }
            },
        );
    }

    /// Shift+Up and Shift+Down move the selected file one place in the list.
    fn move_selected(&mut self, ui: &egui::Ui) {
        let Some(s) = self.sel else { return };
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
        let color = if red { RED } else { ui.visuals().text_color() };
        let mut act = Act::None;
        ui.horizontal(|ui| {
            ui.add(egui::Label::new(egui::RichText::new(text).color(color)).truncate());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                act = self.buttons(ui, de, start_ok);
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
            _ => (
                tr(de, "Drücken Sie 'Start!', um mit dem Umbenennen zu beginnen!", "Press 'Start!' to begin renaming!")
                    .into(),
                false,
            ),
        }
    }

    /// The buttons at the right end of the bottom line.
    fn buttons(&mut self, ui: &mut egui::Ui, de: bool, start_ok: bool) -> Act {
        let mut act = Act::None;
        if ui.button(tr(de, "Schließen", "Close")).clicked() {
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
        if ui.button("↶").on_hover_text(tr(de, "Masken zurücksetzen", "Reset the masks")).clicked() {
            self.rule = Rule::default();
        }
        act
    }

    /// The small windows over the tool: the part chooser, the name list and the name for saved settings.
    fn sub(&mut self, ctx: &egui::Context, app: &mut App) {
        let de = app.de;
        self.part_window(ctx, de);
        self.list_window(ctx, de);
        self.save_window(ctx, app, de);
    }

    /// The name list: one new name per line in the order of the list, loaded from a file or typed.
    fn list_window(&mut self, ctx: &egui::Context, de: bool) {
        let Some((mut text, mut path)) = self.list_win.take() else {
            return;
        };
        let (mut ok, mut quit, mut load, mut unlist) = (false, false, false, false);
        let closed = form::window(ctx, "renamer.list", tr(de, "Namenliste", "Name list"), 440.0, |ui| {
            ui.label(tr(
                de,
                "Ein neuer Name pro Zeile, in der Reihenfolge der Liste. Eine leere Zeile lässt den Namen.",
                "One new name per line, in the order of the list. An empty line keeps the name.",
            ));
            ui.add(egui::TextEdit::multiline(&mut text).desired_rows(12).desired_width(420.0));
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut path)
                        .hint_text(tr(de, "Textdatei mit Namen", "Text file with names"))
                        .desired_width(300.0),
                );
                load = ui.button(tr(de, "Laden", "Load")).clicked();
            });
            ui.horizontal(|ui| {
                ok = ui.button(tr(de, "Übernehmen", "Apply")).clicked();
                unlist = ui.button(tr(de, "Liste lösen", "Drop the list")).clicked();
                quit = ui.button(tr(de, "Abbrechen", "Cancel")).clicked();
            });
        });
        if load {
            match read_names(&path, de) {
                Ok(t) => text = t,
                Err(e) => self.status = Some((e, true)),
            }
        }
        if ok {
            self.manual = Some(text.lines().map(str::to_string).collect());
        } else if unlist {
            self.manual = None;
        } else if !(quit || closed) {
            self.list_win = Some((text, path));
        }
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
            ui.horizontal(|ui| {
                ok = ui.button(tr(de, "Einfügen", "Insert")).clicked();
                quit = ui.button(tr(de, "Abbrechen", "Cancel")).clicked();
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
                ui.horizontal(|ui| {
                    let can = !name.trim().is_empty();
                    ok =
                        ui.add_enabled(can, egui::Button::new(tr(de, "Speichern", "Save"))).clicked() || (enter && can);
                    quit = ui.button(tr(de, "Abbrechen", "Cancel")).clicked();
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
            match self.start(app) {
                Some(m) => {
                    app.error(m);
                    return true;
                }
                None if auto > 1 => return false,
                None => {}
            }
        }
        let f2 = ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::F2));
        let title = tr(de, "Mehrere umbenennen", "Rename several files");
        let mut act = Act::None;
        let closed = form::window(ctx, "renamer", title, 720.0, |ui| act = self.body(ui, app, f2));
        self.sub(ctx, app);
        let msg = match act {
            Act::Start => self.start(app),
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
            _ => None,
        };
        if let Some(m) = msg {
            app.error(m);
            return true;
        }
        !closed && act != Act::Close
    }
}

/// Paints one cell of a list row: column `i` of the row `rect`, `w` wide at most, with the text `t`.
fn cell(p: &egui::Painter, rect: Rect, w: f32, i: usize, t: &str, color: egui::Color32) {
    let x0 = rect.left() + COL[i];
    let x1 = rect.left() + COL.get(i + 1).copied().unwrap_or(w);
    let clip = Rect::from_min_max(pos2(x0, rect.top()), pos2((x1 - 4.0).max(x0), rect.bottom()));
    let (x, align) =
        if RIGHT_COL[i] { (x1 - 8.0, egui::Align2::RIGHT_CENTER) } else { (x0 + 4.0, egui::Align2::LEFT_CENTER) };
    p.with_clip_rect(clip).text(pos2(x, rect.center().y), align, t, egui::FontId::proportional(13.0), color);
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
    let (rect, _) = ui.allocate_exact_size(egui::vec2(w, ROW), egui::Sense::hover());
    let resp = ctl(ui, rect, ("renamer.row", i), egui::Sense::click(), egui::Role::ListBoxOption, &label);
    let p = ui.painter().clone();
    if *sel == Some(i) {
        p.rect_filled(rect, 0.0, ui.visuals().selection.bg_fill);
    }
    if resp.clicked() {
        *sel = Some(i);
    }
    let red = if row.bad.is_some() { RED } else { text_col };
    for (c, t) in list_texts(it, row).iter().enumerate() {
        cell(&p, rect, w, c, t, if c == 2 { red } else { text_col });
    }
}

/// The cells of a list row: old name, new extension, new name, size, date and folder.
fn list_texts(it: &Item, row: &Row) -> [String; 6] {
    let old_ext = split_ext(&it.name).1;
    let new_ext = split_ext(&row.new).1;
    let ext = if old_ext == new_ext { String::new() } else { new_ext.to_string() };
    let size = if it.is_dir { "<DIR>".to_string() } else { it.size.to_string() };
    let date = chrono::Local
        .timestamp_opt(it.mtime, 0)
        .single()
        .map(|d| d.format("%d.%m.%Y %H:%M:%S").to_string())
        .unwrap_or_default();
    [it.name.clone(), ext, row.new.clone(), size, date, it.dir.display().to_string()]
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
    ui.menu_button("[=?] Plugin", |ui| {
        for (i, name) in props::names(de, false) {
            if ui.button(name).clicked() {
                edits.ins.push((0, format!("[={}.{}]", props::SOURCE, props::PROPS[i].en)));
                ui.close();
            }
        }
    });
}

/// A button of a key row of the masks, as wide as the row.
fn key_btn(ui: &mut egui::Ui, label: &str) -> bool {
    ui.add_sized([94.0, 20.0], egui::Button::new(label)).clicked()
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
        "[N] Name, [E] Erweiterung, [A] Name mit Erweiterung\n[N2-5] Zeichen 2 bis 5, [N2,5] 5 Zeichen ab Zeichen 2, [N2-] ab Zeichen 2, [N-5-] die letzten 5\n[C] Zähler, [C10+5:3] Zähler ab 10, Schritt 5, 3 Stellen, [C:a] Buchstaben\n[Y] [M] [D] [h] [m] [s] Jahr, Monat, Tag, Stunde, Minute, Sekunde; [YMD] [hms] Kombinationen\n[d] Datum als Text, [t] Uhrzeit als Text, [T:%Y%m%d] beliebiges Datumsformat\n[P] Ordner, [G] Ordner darüber\n[U] [L] [F] [n] ab hier groß, klein, Wortanfänge groß, wie geschrieben\n[[] und []] eckige Klammern\n[=intern.Größe] Eigenschaft der Datei\n%VAR% Umgebungsvariable\nNeuer Name mit / (oder \\ unter Windows) legt Unterordner an",
        "[N] name, [E] extension, [A] name with extension\n[N2-5] characters 2 to 5, [N2,5] 5 characters from 2, [N2-] from 2 to the end, [N-5-] the last 5\n[C] counter, [C10+5:3] counter from 10, step 5, 3 digits, [C:a] letters\n[Y] [M] [D] [h] [m] [s] year, month, day, hour, minute, second; [YMD] [hms] combinations\n[d] date as text, [t] time as text, [T:%Y%m%d] any date format\n[P] folder, [G] folder above it\n[U] [L] [F] [n] from here upper, lower, word starts upper, as typed\n[[] and []] square brackets\n[=intern.Size] a property of the file\n%VAR% environment variable\nA new name with / (or \\ on Windows) makes subfolders",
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
        new_name(rule, &Src { dir: Path::new(""), name, mtime: stamp(), index })
    }

    fn mask(name: &str, ext: &str) -> Rule {
        Rule { name: name.into(), ext: ext.into(), ..Rule::default() }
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
        assert_eq!(ren(&mask("[E3-9]", "[N]"), "ab.txt"), "t.ab");
        assert_eq!(ren(&mask("[A2-3]", "[E]"), "abcd.txt"), "bc.txt");
    }

    #[test]
    fn unknown_brackets_stay_and_literal_brackets_work() {
        assert_eq!(ren(&mask("[X][N][", "[E]"), "ab.txt"), "[X]ab[.txt");
        assert_eq!(ren(&mask("[[][N][]]", "[E]"), "ab.txt"), "[ab].txt");
        assert_eq!(ren(&mask("[N-5]", "[E]"), "ab.txt"), "[N-5].txt");
        assert_eq!(ren(&Rule::default(), ".gitignore"), ".gitignore");
        assert_eq!(ren(&mask("[N]", "bak"), ".gitignore"), ".gitignore.bak");
    }

    #[test]
    fn date_and_time_fields() {
        assert_eq!(ren(&mask("[Y]-[M]-[D] [h]h[m]m[s]", ""), "x.txt"), "2024-03-05 14h07m09");
        assert_eq!(ren(&mask("[YMD]_[hms]", ""), "x.txt"), "2024-03-05_14-07-09");
        assert_eq!(ren(&mask("[d] [t]", ""), "x.txt"), "05.03.2024 14.07.09");
        let no_date = Src { dir: Path::new(""), name: "x.txt", mtime: i64::MIN, index: 0 };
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
        assert_eq!(count(26, 1, 1, true, 0), "z");
        assert_eq!(count(26, 1, 1, true, 1), "aa");
        assert_eq!(at("q.txt", 0, &mask("[C10:0]", "")), "[C10:0]", "digits 1 to 10 only");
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
        let names: Vec<String> = plan(&list, &numbered, None, true).into_iter().map(|r| r.new).collect();
        assert_eq!(names, ["x.txt", "x-2.txt", "x-3.txt"]);
        // a name a file outside the list already has is skipped
        fs::create_dir_all(&base).unwrap();
        fs::write(base.join("x-2.txt"), "t").unwrap();
        let names: Vec<String> = plan(&list[..2], &numbered, None, true).into_iter().map(|r| r.new).collect();
        assert_eq!(names, ["x.txt", "x-3.txt"]);
        let _ = fs::remove_dir_all(&base);
        // a list gives the names in its order; an empty line keeps the name
        let lines = vec!["one.txt".to_string(), String::new(), " three.txt ".to_string()];
        let rows = plan(&list, &Rule::default(), Some(&lines), true);
        assert_eq!(rows.iter().map(|r| r.new.as_str()).collect::<Vec<_>>(), ["one.txt", "b.txt", "three.txt"]);
    }

    #[test]
    fn undo_file_round_trip_and_changed_check() {
        let d = std::env::temp_dir().join(format!("twin-renamer-undo-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("new.txt"), "abc").unwrap();
        let pairs = vec![(d.join("old.txt"), d.join("new.txt"))];
        let recs = undo_record(&pairs);
        let text = undo_text(&recs).unwrap();
        assert_eq!(undo_parse(&text), Some(recs.clone()));
        keep_run(Some(&d), recs.clone());
        assert_eq!(last_run(Some(&d)), recs);
        assert!(check_undo(&recs, true).is_ok());
        // a file changed after the run is not taken back
        fs::write(d.join("new.txt"), "abcdef").unwrap();
        assert!(check_undo(&recs, true).is_err());
        keep_run(Some(&d), Vec::new());
        assert!(last_run(Some(&d)).is_empty(), "an empty run removes the file");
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
        let p = plan(&swap, &rule("[N]"), None, true);
        assert!(p.iter().all(|r| r.bad.is_none()), "{p:?}");
        // two files, one name
        let p = plan(&list, &rule("z"), None, true);
        assert!(p.iter().all(|r| r.bad == Some("doppelt")), "{p:?}");
        // a name taken by a file outside the list
        let p = plan(&list[..1], &rule("taken"), None, true);
        assert_eq!(p[0].bad, Some("Name schon vergeben"));
        // a case-only change of a file is no clash
        let p = plan(&[it(&b, "taken.txt", 0)], &rule("TAKEN"), None, true);
        assert!(p[0].bad.is_none());
        // the same name in another folder is fine
        let sub = base.join("sub").to_str().unwrap().to_string();
        let other = vec![it(&b, "a.txt", 0), it(&sub, "b.txt", 1)];
        let p = plan(&other, &rule("same"), None, true);
        assert!(p.iter().all(|r| r.bad.is_none()), "{p:?}");
        // invalid names
        let p = plan(&list, &rule("x:y"), None, true);
        assert!(p.iter().all(|r| r.bad == Some("ungültiger Name")));
        // a folder renamed together with a file inside it
        let mut tree = vec![it(&b, "sub", 0), it(&sub, "in.txt", 1)];
        tree[0].is_dir = true;
        let p = plan(&tree, &rule("[N]2"), None, true);
        assert_eq!(p[1].bad, Some("Ordner wird auch umbenannt"));
        // two levels down: the renamed folder is an ancestor of the file's folder
        let deep = base.join("sub").join("deep").to_str().unwrap().to_string();
        let mut tree = vec![it(&b, "sub", 0), it(&deep, "d.txt", 1)];
        tree[0].is_dir = true;
        let p = plan(&tree, &rule("[N]2"), None, true);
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
        move_all(&swap, true).unwrap();
        assert_eq!(
            (fs::read_to_string(d.join("a")).unwrap(), fs::read_to_string(d.join("b")).unwrap()),
            ("B".into(), "A".into())
        );
        // the second target exists outside the run: nothing may stay moved
        fs::write(d.join("taken"), "T").unwrap();
        let bad = vec![(d.join("a"), d.join("c")), (d.join("b"), d.join("taken"))];
        let err = move_all(&bad, true).unwrap_err();
        assert!(err.contains("unverändert"), "{err}");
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
        let src = Src { dir: &inner, name: "five.txt", mtime: stamp(), index: 0 };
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
        assert!(matches!(r.app.dlg, Dlg::Tool(_)), "the window stays open after Start!");
        assert_eq!(r.names(0), ["..", "img1.txt", "img2.txt", "keep.doc"]);
        assert_eq!(r.read("img1.txt"), "1");
        assert!(!r.has("one.txt"));
        // undo puts the names back
        r.click(Role::Button, "Rückgängig", 0);
        assert_eq!(r.names(0), ["..", "keep.doc", "one.txt", "two.txt"]);
        assert_eq!(r.read("two.txt"), "2");
        // the result list shows the last run
        r.click(Role::Button, "Start!", 0);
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
        r.fill(0, "[N]x:");
        assert!(!r.sees(Role::Button, "Start!"), "a name with ':' is refused");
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
}
