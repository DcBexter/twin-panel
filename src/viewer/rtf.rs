//! RTF as text with its simple formatting: bold, italic, underlined, struck out, text colours and highlights.
use super::egui::Color32;
use super::{sys, tools};
use std::collections::HashMap;

/// How a stretch of text looks.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct Look {
    pub bold: bool,
    pub italic: bool,
    pub under: bool,
    pub strike: bool,
    /// none = the colour of the view
    pub ink: Option<Color32>,
    pub back: Option<Color32>,
}

/// What a group in braces restores at its end.
#[derive(Clone, Copy)]
struct Group {
    look: Look,
    /// the group is not part of the document
    skip: bool,
    /// text the document itself hides
    hidden: bool,
    /// letters that stand after `\u` for readers without Unicode
    spare: usize,
}

struct Rtf<'a> {
    b: &'a [u8],
    at: usize,
    /// the code page of the letters written as `\'hh`
    cp: u32,
    now: Group,
    outer: Vec<Group>,
    colors: Vec<Option<Color32>>,
    /// the colour table is being read: the colour so far; none = no part of it came yet
    table: Option<Option<[u8; 3]>>,
    /// letters still to leave out after `\u`
    owed: usize,
    /// the first half of a character that comes as two `\u`
    half: Option<u16>,
    /// letters of the code page looked up already
    known: HashMap<Vec<u8>, String>,
    out: String,
    looks: Vec<(usize, Look)>,
}

/// Groups inside each other beyond this are not told apart, so a broken file cannot fill the memory.
const DEEP: usize = 1000;

/// The text of an RTF file, and from which place in it on which look counts.
pub fn read(b: &[u8]) -> (String, Vec<(usize, Look)>) {
    let mut r = Rtf {
        b,
        at: 0,
        cp: 1252,
        now: Group { look: Look::default(), skip: false, hidden: false, spare: 1 },
        outer: vec![],
        colors: vec![],
        table: None,
        owed: 0,
        half: None,
        known: HashMap::new(),
        out: String::new(),
        looks: vec![],
    };
    while r.at < b.len() {
        r.token();
    }
    (r.out, r.looks)
}

impl Rtf<'_> {
    fn token(&mut self) {
        let c = self.b[self.at];
        self.at += 1;
        match c {
            b'{' if self.outer.len() < DEEP => self.outer.push(self.now),
            b'}' => {
                self.now = self.outer.pop().unwrap_or(self.now);
                (self.table, self.owed) = (None, 0);
            }
            b'{' | b'\r' | b'\n' => {}
            b'\\' => self.control(),
            b';' if self.table.is_some() => self.color_end(),
            // a file that is not pure ASCII is broken, but its letters are clear enough
            _ if c.is_ascii() => self.put(char::from(c).encode_utf8(&mut [0; 4])),
            _ => self.bytes(vec![c]),
        }
    }

    /// Puts text, unless it belongs to a part that does not show or stands in for a letter that was put already.
    fn put(&mut self, t: &str) {
        for c in t.chars() {
            if self.owed > 0 {
                self.owed -= 1;
                continue;
            }
            if self.now.skip || self.now.hidden || self.table.is_some() {
                continue;
            }
            if self.looks.last().map_or(Look::default(), |l| l.1) != self.now.look {
                self.looks.push((self.out.len(), self.now.look));
            }
            self.out.push(c);
        }
    }

    /// Letters in the file's code page.
    fn bytes(&mut self, b: Vec<u8>) {
        let cp = self.cp;
        // the system may start a program to tell the letters: it is asked once for each
        let t = self.known.entry(b).or_insert_with_key(|b| {
            let asked = if [437, 850, 1252].contains(&cp) { None } else { sys::decode(cp, b) };
            asked.unwrap_or_else(|| tools::plain_dec(b, cp == 437 || cp == 850))
        });
        let t = t.clone();
        self.put(&t);
    }

    fn control(&mut self) {
        let Some(c) = self.b.get(self.at).copied() else {
            return;
        };
        if c.is_ascii_alphabetic() {
            return self.word();
        }
        self.at += 1;
        match c {
            b'\'' => {
                // letters of two bytes come as two of these, one right behind the other
                let mut v = vec![];
                loop {
                    v.extend(self.hex());
                    if !self.b[self.at..].starts_with(b"\\'") {
                        break;
                    }
                    self.at += 2;
                }
                self.bytes(v);
            }
            b'*' => self.now.skip = true,
            b'~' => self.put("\u{a0}"),
            b'_' => self.put("-"),
            b'\r' | b'\n' => self.put("\n"),
            b'\\' | b'{' | b'}' => self.put(char::from(c).encode_utf8(&mut [0; 4])),
            _ => {}
        }
    }

    fn hex(&mut self) -> Option<u8> {
        let h = std::str::from_utf8(self.b.get(self.at..self.at + 2)?).ok()?;
        self.at += 2;
        u8::from_str_radix(h, 16).ok()
    }

    /// The control word that starts here and its number; the blank behind it belongs to it.
    fn split(&mut self) -> (String, Option<i32>) {
        let rest = &self.b[self.at..];
        let w = rest.iter().take_while(|c| c.is_ascii_alphabetic()).count();
        let minus = (rest.get(w) == Some(&b'-')) as usize;
        let d = rest[w + minus..].iter().take_while(|c| c.is_ascii_digit()).count();
        let end = if d > 0 { w + minus + d } else { w };
        let text = |r: &[u8]| String::from_utf8_lossy(r).into_owned();
        let (word, num) = (text(&rest[..w]), text(&rest[w..end]).parse().ok());
        self.at += end + (rest.get(end) == Some(&b' ')) as usize;
        (word, num)
    }

    fn word(&mut self) {
        let (word, num) = self.split();
        // `\b` switches on, `\b0` switches off
        let on = num != Some(0);
        let n = num.unwrap_or(0).max(0) as usize;
        let color = |r: &Self| r.colors.get(n).copied().flatten();
        match word.as_str() {
            "par" | "line" | "row" | "sect" | "page" => self.put("\n"),
            "tab" | "cell" => self.put("\t"),
            "bullet" => self.put("•"),
            "endash" => self.put("–"),
            "emdash" => self.put("—"),
            "lquote" => self.put("‘"),
            "rquote" => self.put("’"),
            "ldblquote" => self.put("“"),
            "rdblquote" => self.put("”"),
            "u" => self.unicode(num.unwrap_or(0).rem_euclid(65536) as u16),
            "uc" => self.now.spare = n.min(16),
            "bin" => self.at = self.at.saturating_add(n).min(self.b.len()),
            "ansicpg" => self.cp = n as u32,
            "pc" => self.cp = 437,
            "pca" => self.cp = 850,
            "b" => self.now.look.bold = on,
            "i" => self.now.look.italic = on,
            "ul" | "uld" | "uldb" | "uldash" | "ulw" | "ulwave" => self.now.look.under = on,
            "ulnone" => self.now.look.under = false,
            "strike" | "striked" => self.now.look.strike = on,
            "cf" => self.now.look.ink = color(self),
            "highlight" | "cb" | "chcbpat" => self.now.look.back = color(self),
            "plain" => (self.now.look, self.now.hidden) = (Look::default(), false),
            "v" => self.now.hidden = on,
            "colortbl" => self.table = Some(None),
            "red" | "green" | "blue" => {
                if let Some(c) = &mut self.table {
                    let part = ["red", "green", "blue"].iter().position(|w| *w == word).unwrap_or(0);
                    c.get_or_insert_default()[part] = n.min(255) as u8;
                }
            }
            "fonttbl" | "stylesheet" | "info" | "pict" | "header" | "headerl" | "headerr" | "headerf" | "footer"
            | "footerl" | "footerr" | "footerf" | "object" | "fldinst" | "listtable" | "listoverridetable" => {
                self.now.skip = true
            }
            _ => {}
        }
    }

    /// The colour table goes on to its next colour.
    fn color_end(&mut self) {
        // an entry without numbers means the colour of the view
        let c = self.table.replace(None).flatten();
        self.colors.push(c.map(|[r, g, b]| Color32::from_rgb(r, g, b)));
    }

    /// `\u`: the letter, then the stand-ins that are left out; two halves make one letter.
    fn unicode(&mut self, u: u16) {
        let high = self.half.take();
        self.owed = 0;
        match (high, u) {
            (_, 0xD800..=0xDBFF) => self.half = Some(u),
            (Some(h), _) => self.put(&String::from_utf16_lossy(&[h, u])),
            (None, _) => self.put(&String::from_utf16_lossy(&[u])),
        }
        self.owed = self.now.spare;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_and_looks() {
        let r = b"{\\rtf1\\ansi{\\fonttbl{\\f0 Arial;}}{\\colortbl ;\\red255\\green0\\blue10;}\\f0\\fs20 Gr\\'fc\\u223?e \\{x\\}\\par \\b fett\\b0  {\\i\\cf1 rot} \\ul u\\ulnone {\\*\\gone y}\\v weg\\v0 .}";
        let (t, looks) = read(r);
        assert_eq!(t, "Gr\u{fc}\u{df}e {x}\nfett rot u.");
        let at = |s: &str| looks.iter().rev().find(|l| l.0 <= t.find(s).unwrap()).map_or(Look::default(), |l| l.1);
        assert_eq!(at("Gr"), Look::default());
        assert_eq!(at("fett"), Look { bold: true, ..Default::default() });
        assert_eq!(at("rot"), Look { italic: true, ink: Some(Color32::from_rgb(255, 0, 10)), ..Default::default() });
        assert_eq!(at("u."), Look { under: true, ..Default::default() });
        assert_eq!(at("."), Look::default());
        // two halves are one letter, and as many stand-ins go as were announced
        assert_eq!(read(b"{\\uc2\\u-10187 ab\\u-9138 \\'41\\'42c}").0, "\u{1D44E}c");
        assert_eq!(read(b"{\\bin3 }}}ok\\bin99999999 x").0, "ok");
        // broken input ends, whatever it is
        for bad in ["a\\'z\u{e9}\\u12", "\\'", "\\", "}}}\\b-", "{\\colortbl;;", "\\'4", "\\'4\\'4", "\\bin-5 a"] {
            read(bad.as_bytes());
        }
    }
}
