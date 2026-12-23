//! The %-marks of a line: what the panels show, put into parameters of buttons, menu entries, keys and commands.
//! P T folders, N M names under the cursor, O E name and ending, S R marked names (source, target), C the pair a
//! comparison takes, B parts of the path, L F D a file that lists the marked ones, |name| the environment.
//! Small letters give the short names of DOS. Behind a mark, `:~start,length` takes a part of its text.
use super::{cmds, extra, mech, sys, tr, App, Path};
use std::{fs, io};

/// How the marks after it are read; `X x Q` change it on the way, the others count wherever they stand.
struct Marks<'a> {
    app: &'a App,
    /// X: left and right in place of source and target
    lr: bool,
    /// names get quotes of their own; Q turns that off
    quote: bool,
    /// Y: nothing marked gives an empty list, not the file under the cursor
    empty: bool,
    /// y: nothing marked leaves the list file out
    skip: bool,
    /// Z: the folder of an archive's list is the archive
    zip: bool,
    /// a: the lists hold the marked files of both sides
    both: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum What {
    Folder,
    Name,
    /// one name or many: text around it inside quotes goes to each
    Names,
    /// stands as it is
    Raw,
    /// changes how later marks are read
    Switch,
}

struct Hit {
    len: usize,
    vals: Vec<String>,
    what: What,
}

impl Marks<'_> {
    fn new<'a>(app: &'a App, text: &str) -> Marks<'a> {
        let mut m = Marks { app, lr: false, quote: true, empty: false, skip: false, zip: false, both: false };
        let mut rest = text;
        while let Some((_, tail)) = rest.split_once('%') {
            let c = tail.chars().next();
            match c {
                Some('Y') => m.empty = true,
                Some('y') => m.skip = true,
                Some('Z') => m.zip = true,
                Some('a') => m.both = true,
                _ => {}
            }
            rest = &tail[c.filter(|c| *c == '%').map_or(0, char::len_utf8)..];
        }
        m
    }

    /// The panel a mark means: the source or left one, or the `second`.
    fn side(&self, second: bool) -> usize {
        let first = if self.lr { 0 } else { self.app.active };
        if second {
            1 - first
        } else {
            first
        }
    }

    fn marked(&self, i: usize) -> Vec<String> {
        let rows = self.app.panels[i].entries.iter().filter(|e| e.selected && e.name != "..");
        rows.map(|e| e.name.clone()).collect()
    }

    /// The marked names, or the one under the cursor unless the line wants an empty list then.
    fn names(&self, i: usize) -> Vec<String> {
        if self.empty {
            self.marked(i)
        } else {
            self.app.panels[i].targets()
        }
    }

    fn cursor(&self, i: usize) -> String {
        self.app.panels[i].cur().map(|e| e.name.clone()).filter(|n| n != "..").unwrap_or_default()
    }

    fn short(&self, i: usize, n: &str) -> String {
        let p = sys::short_path(&self.app.panels[i].dir.join(n));
        p.file_name().filter(|_| !n.is_empty()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
    }

    fn folder(&self, i: usize, short: bool) -> String {
        let p = &self.app.panels[i];
        match (&p.zip, &p.remote) {
            (Some((z, inner)), _) if self.zip => {
                let inner = inner.trim_end_matches('/').replace('/', std::path::MAIN_SEPARATOR_STR);
                if inner.is_empty() { z.clone() } else { z.join(inner) }.display().to_string()
            }
            (_, Some(_)) if short => p.shown(),
            _ if short => sys::short_path(&p.dir).display().to_string(),
            _ => p.dir.display().to_string(),
        }
    }

    /// What the mark at the start of `t` stands for. None = not a mark.
    fn next(&mut self, t: &str) -> io::Result<Option<Hit>> {
        let Some(c) = t.chars().next() else { return Ok(None) };
        let Some(mut h) = self.mark(c, &t[c.len_utf8()..])? else { return Ok(None) };
        if h.what != What::Switch {
            let tail = &t[h.len..];
            take_part(&mut h, tail);
        }
        Ok(Some(h))
    }

    /// The mark with the letter `c`, `after` it, before a part of it is cut out.
    fn mark(&mut self, c: char, after: &str) -> io::Result<Option<Hit>> {
        let hit = |len, what, vals| Ok(Some(Hit { len, vals, what }));
        let low = c.is_ascii_lowercase();
        let second = "TtMmRr".contains(c);
        let i = self.side(second);
        let name = |n: String| if low { self.short(i, &n) } else { n };
        let h = match c {
            'X' | 'x' => {
                self.lr = c == 'X';
                return hit(1, What::Switch, vec![]);
            }
            'Q' => {
                self.quote = false;
                return hit(1, What::Switch, vec![]);
            }
            'Y' | 'y' | 'Z' | 'a' | 'q' => return hit(1, What::Switch, vec![]),
            'P' | 'T' | 'p' | 't' => Hit { len: 1, what: What::Folder, vals: vec![self.folder(i, low)] },
            'N' | 'M' | 'n' | 'm' | 'v' => Hit {
                len: 1,
                what: What::Name,
                vals: vec![if c == 'v' { self.cursor(i) } else { name(self.cursor(i)) }],
            },
            'V' => {
                let full = self.app.panels[i].dir.join(self.cursor(i));
                Hit { len: 1, what: What::Name, vals: vec![full.display().to_string()] }
            }
            'O' | 'o' => Hit { len: 1, what: What::Name, vals: vec![mech::split_name(&name(self.cursor(i))).0.into()] },
            'E' | 'e' => Hit { len: 1, what: What::Name, vals: vec![mech::split_name(&name(self.cursor(i))).1.into()] },
            'S' | 's' | 'R' | 'r' => {
                let (len, from, to) = range(after, self.names(i).len());
                let vals = self.names(i).drain(from..to).map(name).collect();
                Hit { len: 1 + len, what: What::Names, vals }
            }
            'C' | 'c' => {
                let digit = after.chars().next().and_then(|d| d.to_digit(10)).filter(|d| *d > 0);
                return Ok(digit.map(|n| Hit { len: 2, what: What::Name, vals: vec![self.pair(n as usize, low)] }));
            }
            'B' | 'b' => {
                let (len, part) = self.path_part(after, low);
                Hit { len: 1 + len, what: What::Name, vals: vec![part] }
            }
            '|' => {
                let var = after.split_once('|').map(|v| v.0);
                return Ok(var.map(|var| Hit { len: var.len() + 2, what: What::Raw, vals: vec![env_part(var)] }));
            }
            _ => return self.list_mark(c, after),
        };
        Ok(Some(h))
    }

    /// The marks that stand for a file with a list of names: `%L`, `%F`, `%D`, and with `U` or `W` in front.
    fn list_mark(&mut self, c: char, after: &str) -> io::Result<Option<Hit>> {
        let set = if c == 'U' || c == 'W' { c } else { 'A' };
        let kind = if set == 'A' { Some(c) } else { after.chars().next() };
        let kinds = if set == 'A' { "LlFfDd" } else { "LlFf" };
        let Some(kind) = kind.filter(|k| kinds.contains(*k)) else { return Ok(None) };
        let len = if set == 'A' { 1 } else { 2 };
        if self.skip && !self.empty && self.marked(self.side(false)).is_empty() {
            return Ok(Some(Hit { len, what: What::Switch, vals: vec![] }));
        }
        Ok(Some(Hit { len, what: What::Name, vals: vec![self.name_list(kind, set)?] }))
    }

    /// The files a comparison takes: 1 and 2 the pair, from 3 on the further marked ones.
    fn pair(&self, n: usize, short: bool) -> String {
        let a = self.app.active;
        let marked = self.marked(a);
        let first = || marked.first().cloned().unwrap_or_else(|| self.cursor(a));
        // fewer than two marked and the right side active: the left file comes first
        let n = if a == 1 && marked.len() < 2 && n < 3 { 3 - n } else { n };
        let (i, name) = match n {
            1 => (a, first()),
            2 if marked.len() < 2 => (1 - a, self.marked(1 - a).first().cloned().unwrap_or_else(first)),
            _ => (a, marked.get(n - 1).cloned().unwrap_or_default()),
        };
        if name.is_empty() {
            return name;
        }
        let p = self.app.panels[i].dir.join(name);
        if short { sys::short_path(&p) } else { p }.display().to_string()
    }

    /// The name of one folder of the path, for what follows `%B`: counted from the end, with `+` from the start;
    /// `T` the target's path, `-` without the folders a branch view adds. Also the length of the mark.
    fn path_part(&self, t: &str, short: bool) -> (usize, String) {
        let how = t.chars().next().filter(|c| "T+-".contains(*c));
        let digit = t[usize::from(how.is_some())..].chars().next().and_then(|c| c.to_digit(10));
        let len = usize::from(how.is_some()) + usize::from(digit.is_some());
        let i = self.side(how == Some('T'));
        let mut dir = self.app.panels[i].dir.clone();
        if matches!(how, None | Some('+')) {
            dir = dir.join(self.cursor(i)).parent().map(Path::to_path_buf).unwrap_or(dir);
        }
        if short {
            dir = sys::short_path(&dir);
        }
        let parts: Vec<String> = dir
            .components()
            .filter(|c| *c != std::path::Component::RootDir)
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect();
        let n = digit.unwrap_or(0) as usize;
        let part = match (how, digit) {
            (Some('+'), None) => parts.first().cloned(),
            (Some('+'), Some(0)) => parts.first().map(|p| p.trim_end_matches(':').to_string()),
            (Some('+'), _) => parts.get(n).cloned(),
            _ => parts.iter().rev().nth(n).cloned(),
        };
        (len, part.unwrap_or_default())
    }

    /// Writes the marked names into a file for the program that is started; its path.
    /// `kind`: L with folder, F names, D names in the letters of DOS. `set`: A the system's, U UTF-8, W UTF-16.
    /// ponytail: the files stay in the temp folder, the program reads them after we return
    fn name_list(&self, kind: char, set: char) -> io::Result<String> {
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let mut text = String::new();
        let (a, o) = (self.side(false), self.side(true));
        let sides = if self.both { vec![(a, self.names(a)), (o, self.marked(o))] } else { vec![(a, self.names(a))] };
        for (i, n) in sides.into_iter().flat_map(|(i, v)| v.into_iter().map(move |n| (i, n))) {
            let mut full = self.app.panels[i].dir.join(&n);
            if kind.is_lowercase() {
                full = sys::short_path(&full);
            }
            let file = full.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or(n);
            text += &if kind.eq_ignore_ascii_case(&'L') { full.display().to_string() } else { file };
            text += if cfg!(windows) { "\r\n" } else { "\n" };
        }
        let data = match set {
            'W' => [0xFEFF].into_iter().chain(text.encode_utf16()).flat_map(u16::to_le_bytes).collect(),
            'A' if cfg!(windows) => {
                sys::encode(u32::from(kind.eq_ignore_ascii_case(&'D')), &text).unwrap_or(text.into_bytes())
            }
            _ => text.into_bytes(),
        };
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("twin-panel-{}-{n}.lst", std::process::id()));
        fs::write(&path, data)?;
        Ok(path.display().to_string())
    }
}

/// A whole number at the start of `t`, and its length; 0 = there is none.
fn number(t: &str) -> (usize, usize) {
    let len = t.bytes().take_while(u8::is_ascii_digit).count();
    (t[..len].parse().unwrap_or(0), len)
}

/// Which of `n` names the text behind `%S` asks for: `3` the first three, `+3` the third, `+3-5`, `+3-` to the end,
/// `-3`, `-5-3` and `-5-` the same counted from the end. The length of that text, and the names from and up to.
fn range(t: &str, n: usize) -> (usize, usize, usize) {
    let (first, len) = number(t);
    if len > 0 {
        return (len, 0, first.min(n));
    }
    let back = t.starts_with('-');
    let (a, alen) = number(t.get(1..).filter(|_| t.starts_with(['+', '-'])).unwrap_or(""));
    if alen == 0 || a == 0 {
        return (0, 0, n);
    }
    let mut len = 1 + alen;
    // place `k`, counted from 1 or from the end
    let at = |k: usize| if back { n.checked_sub(k) } else { Some(k - 1) };
    let to = if t[len..].starts_with('-') {
        let (b, blen) = number(&t[len + 1..]);
        len += 1 + blen;
        if b == 0 {
            n
        } else {
            at(b).map_or(0, |p| p + 1)
        }
    } else {
        at(a).map_or(0, |p| p + 1)
    };
    let to = to.min(n);
    (len, at(a).unwrap_or(0).min(to), to)
}

/// `:~start,length` at the start of `t`: how long that is, the start as written, and the length.
fn part_of(t: &str) -> Option<(usize, &str, Option<i64>)> {
    let int = |s: &str| {
        let sign = usize::from(s.starts_with('-'));
        let len = number(&s[sign..]).1;
        if len > 0 {
            sign + len
        } else {
            0
        }
    };
    let s = t.strip_prefix(":~")?;
    let a = int(s);
    let start = s.get(..a).filter(|_| a > 0)?;
    let mut len = 2 + a;
    let mut count = None;
    if let Some(l) = s[a..].strip_prefix(',') {
        let b = int(l);
        count = l[..b].parse().ok();
        len += 1 + b;
        // a "~" keeps a digit that follows apart
        len += usize::from(b > 0 && l[b..].starts_with('~'));
    }
    Some((len, start, count))
}

/// A part of `s` in letters: negative numbers count from the end. From "-0" the name without its ending is
/// taken, with a negative length the ending.
fn cut(s: &str, start: &str, count: Option<i64>) -> String {
    if start == "-0" {
        let (stem, ext) = mech::split_name(s);
        let n = count.unwrap_or(i64::MAX);
        return if n < 0 { ext } else { stem }.chars().take(n.unsigned_abs() as usize).collect();
    }
    let len = s.chars().count() as i64;
    let at = |v: i64| if v < 0 { len + v } else { v }.clamp(0, len);
    let from = at(start.parse().unwrap_or(0));
    let to = match count {
        None => len,
        Some(c) if c < 0 => at(c),
        Some(c) => from.saturating_add(c).min(len),
    };
    s.chars().skip(from as usize).take((to - from).max(0) as usize).collect()
}

/// A variable of the environment, or a part of it: `name:~2,3`.
fn env_part(var: &str) -> String {
    let (name, part) = var.split_once(":~").map_or((var, ""), |(n, _)| (n, &var[n.len()..]));
    let v = std::env::var(name).unwrap_or_default();
    part_of(part).map_or(v.clone(), |(_, start, count)| cut(&v, start, count))
}

/// Text behind a mark: one that goes on right behind a folder belongs to its path.
fn join(out: &mut String, text: &str, open: bool) {
    if open && !text.is_empty() && !text.starts_with([' ', '"', '/', '\\', '\t', ',', ';']) {
        // the quote moves behind the folder's separator
        let quote = out.ends_with('"');
        if quote {
            out.pop();
        }
        // a backslash before the quote would keep it from closing
        out.push(if quote && cfg!(windows) { '/' } else { std::path::MAIN_SEPARATOR });
        if quote {
            out.push('"');
        }
    }
    out.push_str(text);
}

/// `folder` and `name` as one path; the folder alone when there is no name.
fn under(folder: &str, name: &str) -> String {
    let sep = if name.is_empty() || folder.ends_with(['/', '\\']) { "" } else { std::path::MAIN_SEPARATOR_STR };
    format!("{folder}{sep}{name}")
}

/// Cuts out the part of the values that `tail`, the text behind a mark, asks for.
fn take_part(h: &mut Hit, tail: &str) {
    let Some((len, start, count)) = part_of(tail) else { return };
    for v in &mut h.vals {
        if h.what == What::Folder && !v.ends_with(['/', '\\']) {
            v.push(std::path::MAIN_SEPARATOR); // the parts count the separator at the end
        }
        *v = cut(v, start, count);
    }
    h.len += len;
    h.what = if h.what == What::Folder { What::Name } else { h.what };
}

/// The variable a `%name%` at the start of `tail` (behind the first `%`) means, and the text behind it.
fn known_var(tail: &str) -> Option<(&str, &str)> {
    tail.split_once('%').filter(|(v, _)| {
        let name = v.split_once(":~").map_or(*v, |(n, _)| n);
        !name.is_empty() && std::env::var_os(name).is_some()
    })
}

/// A line of an alias or of a command of one's own with the typed words `args` in place of its `%A` marks: all of
/// them, `%A2` the second, and ranges as `range` reads them. None = it has no such mark.
pub fn with_args(line: &str, args: &str) -> Option<String> {
    let words = cmds::split_args(args);
    let (mut out, mut rest, mut hit, mut bare) = (String::new(), line, false, false);
    while let Some((head, tail)) = rest.split_once('%') {
        out += head;
        rest = tail;
        if let Some((var, after)) = known_var(tail) {
            out += &format!("%{var}%");
            rest = after;
        } else if let Some(after) = tail.strip_prefix('q') {
            bare = !bare;
            rest = after;
        } else if let Some(after) = tail.strip_prefix('A') {
            hit = true;
            rest = put_args(&mut out, after, &words, bare);
        } else {
            out.push('%');
            if let Some(after) = tail.strip_prefix('%') {
                out.push('%');
                rest = after;
            }
        }
    }
    hit.then(|| out + rest)
}

/// Writes the words the `%A` mark before `after` asks for, quoted where they need it; returns the text behind it.
fn put_args<'a>(out: &mut String, after: &'a str, words: &[String], bare: bool) -> &'a str {
    let (len, vals) = arg_words(after, words);
    let inside = bare || out.matches('"').count() % 2 == 1;
    let shown = |v: &String| {
        let v = v.replace('%', "%%");
        if v.contains(' ') && !inside {
            format!("\"{v}\"")
        } else {
            v
        }
    };
    *out += &vals.iter().map(shown).collect::<Vec<_>>().join(" ");
    &after[len..]
}

/// The words what follows `%A` asks for, and its length: `3` the third, `3+` or `3-` from there on, else as `range`.
fn arg_words(t: &str, words: &[String]) -> (usize, Vec<String>) {
    let (_, len) = number(t);
    // a plain number is one word here, not the first so many
    let (used, from, to) = if len > 0 {
        let open = t[len..].starts_with('+');
        let s = format!("+{}{}", &t[..len], if open { "-" } else { &t[len..] });
        let (l, from, to) = range(&s, words.len());
        (l - 1, from, to)
    } else if t.starts_with('-') {
        range(t, words.len())
    } else {
        (0, 0, words.len())
    };
    let mut vals = words[from..to].to_vec();
    let part = part_of(&t[used..]);
    if let Some((_, start, count)) = part {
        vals.iter_mut().for_each(|v| *v = cut(v, start, count));
    }
    (used + part.map_or(0, |p| p.0), vals)
}

impl App {
    /// A line with the panels' names in place of its marks; names of the environment stay.
    /// Err: a name that a command line would take apart.
    pub fn fill(&self, text: &str) -> Result<String, String> {
        let mut m = Marks::new(self, text);
        let (mut out, mut rest) = (String::new(), text);
        // the folder the text ends with while nothing followed it yet, and where it begins
        let mut dir: Option<(usize, String)> = None;
        while let Some((head, tail)) = rest.split_once('%') {
            join(&mut out, head, dir.is_some());
            dir = dir.filter(|_| head.is_empty());
            if let Some((var, after)) = known_var(tail) {
                out += &format!("%{var}%");
                (rest, dir) = (after, None);
                continue;
            }
            let Some(hit) = m.next(tail).map_err(|e| e.to_string())? else {
                out.push('%');
                (rest, dir) = (tail.strip_prefix('%').unwrap_or(tail), None);
                continue;
            };
            rest = &tail[hit.len..];
            // between quotes the line has already, the name stands as it is
            let inside = out.matches('"').count() % 2 == 1;
            match hit.what {
                What::Switch => {}
                What::Raw => out += &hit.vals.concat(),
                What::Names if inside => {
                    rest = self.each(&mut out, &hit.vals, rest, dir.is_some())?;
                    dir = None;
                }
                _ => self.put_names(&mut out, &hit, inside, m.quote, &mut dir)?,
            }
        }
        join(&mut out, rest, dir.is_some());
        Ok(out)
    }

    /// Writes the names of `hit` into the line, each behind the folder `dir` the line ends with.
    fn put_names(
        &self,
        out: &mut String,
        hit: &Hit,
        inside: bool,
        quote: bool,
        dir: &mut Option<(usize, String)>,
    ) -> Result<(), String> {
        let q = if inside || !quote { "" } else { "\"" };
        let safe = |v: &str| if inside || quote { self.shell_text(v) } else { self.bare_text(v) };
        let vals = hit.vals.iter().map(|v| safe(v)).collect::<Result<Vec<_>, _>>()?;
        let folder = dir.take();
        let start = folder.as_ref().map_or(out.len(), |f| f.0);
        // the folder stands before each name
        let path = |v: &String| folder.as_ref().map_or(v.clone(), |f| under(&f.1, v));
        let line = vals.iter().map(|v| format!("{q}{}{q}", path(v))).collect::<Vec<_>>().join(" ");
        if !vals.is_empty() {
            out.truncate(start);
            *out += &line;
        }
        if hit.what == What::Folder {
            *dir = vals.first().map(|v| (start, v.clone()));
        }
        Ok(())
    }

    /// `"before%Smiddle%Eafter"`: each name between quotes of its own, with the text around it: before the name,
    /// before its ending and after it. `out` ends inside the quotes; returns the text from the closing quote on.
    fn each<'t>(&self, out: &mut String, vals: &[String], rest: &'t str, dir: bool) -> Result<&'t str, String> {
        let end = rest.find('"').unwrap_or(rest.len());
        let (mid, post) = rest[..end].split_once("%E").unwrap_or((&rest[..end], ""));
        let before = out.split_off(out.rfind('"').map_or(0, |i| i + 1));
        let mut all = Vec::new();
        for v in vals {
            let v = self.shell_text(v)?;
            let (stem, ext) = mech::split_name(&v);
            let dot = if ext.is_empty() { "" } else { "." };
            let name = format!("{stem}{mid}{dot}{ext}{post}");
            all.push(if dir { under(&before, &name) } else { format!("{before}{name}") });
        }
        *out += &all.join("\" \"");
        Ok(&rest[end..])
    }

    /// A name as it may stand between double quotes on a command line.
    pub fn shell_text(&self, v: &str) -> Result<String, String> {
        if cfg!(windows) && !extra::shell_safe(v) {
            return Err(self.not_started(v));
        }
        if cfg!(windows) {
            // a quote right after a backslash would not close
            return Ok(if v.ends_with('\\') { format!("{v}.") } else { v.to_string() });
        }
        Ok(v.chars().flat_map(|c| "\"$`\\".contains(c).then_some('\\').into_iter().chain([c])).collect())
    }

    /// A name without quotes: nothing in it may end the command or start another one.
    fn bare_text(&self, v: &str) -> Result<String, String> {
        if cfg!(windows) {
            let safe = extra::shell_safe(v) && !v.contains(['&', '|', '<', '>', '(', ')', ',']);
            return if safe { Ok(v.to_string()) } else { Err(self.not_started(v)) };
        }
        if v.contains(',') {
            return Err(self.not_started(v)); // a comma would part two commands of the program
        }
        let plain = |c: char| c.is_alphanumeric() || "/._-+:@=".contains(c);
        Ok(v.chars().flat_map(|c| (!plain(c)).then_some('\\').into_iter().chain([c])).collect())
    }

    fn not_started(&self, v: &str) -> String {
        let why = tr(
            self.de,
            "Der Name enthält Zeichen, die in einer Befehlszeile etwas anderes bedeuten. Der Befehl wurde nicht gestartet.",
            "The name contains characters that mean something else on a command line. The command was not started.",
        );
        format!("{v}\n{why}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges_and_parts() {
        let pick = |t: &str| {
            let (len, a, b) = range(t, 9);
            (len, (a + 1..=b).collect::<Vec<_>>())
        };
        assert_eq!(pick("3 x"), (1, vec![1, 2, 3]));
        assert_eq!(pick("+3"), (2, vec![3]));
        assert_eq!(pick("+7-"), (3, vec![7, 8, 9]));
        assert_eq!(pick("+3-5"), (4, vec![3, 4, 5]));
        assert_eq!(pick("-2"), (2, vec![8]));
        assert_eq!(pick("-3-2 "), (4, vec![7, 8]));
        assert_eq!(pick("-2-"), (3, vec![8, 9]));
        assert_eq!((pick("+20").1, pick("-x").0), (vec![], 0));
        let part = |s: &str, t: &str| part_of(t).map(|(len, a, b)| (len, cut(s, a, b)));
        assert_eq!(part("abcdef.txt", ":~2,3x"), Some((5, "cde".into())));
        assert_eq!(part("abcdef.txt", ":~-3"), Some((4, "txt".into())));
        assert_eq!(part("abcdef.txt", ":~0,-4"), Some((6, "abcdef".into())));
        assert_eq!(part("abcdef.txt", ":~-0,2~9"), Some((7, "ab".into())));
        assert_eq!(part("abcdef.txt", ":~-0,-2"), Some((7, "tx".into())));
        assert_eq!(part("abc", ":x"), None);
    }

    #[test]
    fn words_of_an_alias() {
        let f = |l: &str| with_args(l, "one \"two three\" 4%").unwrap();
        assert_eq!(f("p /L=%A1 %A2"), "p /L=one \"two three\"");
        assert_eq!(f("p %A"), "p one \"two three\" 4%%");
        assert_eq!(f("p %A2+ \"%A2\""), "p \"two three\" 4%% \"two three\"");
        assert_eq!(f("p %A-3-2 %A1:~0,2 %A9"), "p one \"two three\" on ");
        assert_eq!(with_args("p %%A %N", "x"), None);
    }
}
