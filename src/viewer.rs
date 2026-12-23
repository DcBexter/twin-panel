//! The built-in viewer: text, bytes, hex, pictures and HTML as text; search, marking, code pages.
use super::{
    conf, egui, fsops, more, sys, tools, tr, vec2, App, Color32, Dlg, FontId, Key, Path, PathBuf, Rect, Sense, Stroke,
    VIEW_MAX,
};
use std::borrow::Cow;
use std::io;
use std::time::{Duration, Instant};

mod find;
mod pic;
mod scan;
mod store;

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc};
use store::Store;

/// The bytes read for one step of a whole-file search.
const SCAN_WINDOW: usize = 1 << 20;

/// What is shown: a file on disk, a file inside a ZIP archive (archive, name inside), or bytes from
/// elsewhere (title, bytes, whether more would have followed).
#[derive(Clone)]
pub enum Src {
    File(PathBuf),
    Zip(PathBuf, String),
    Mem(String, Vec<u8>, bool),
}

/// The viewer's own settings with their values at the start.
pub const KEYS: [(&str, &str); 18] = [
    // 0 text, 1 binary, 2 hex, 3 automatic
    ("view.start", "3"),
    // 0 ANSI, 1 ASCII, 2 variable width, 3 automatic
    ("view.font", "3"),
    ("view.w_text", "81"),
    ("view.w_bin", "75"),
    ("view.top", "3"),
    ("view.wrap", "1"),
    ("view.fit", "0"),
    ("view.fit_big", "1"),
    ("view.center", "1"),
    ("view.caret", "0"),
    ("view.pics", "1"),
    ("view.media", "1"),
    ("view.rtf", "1"),
    ("view.ext_on", "0"),
    ("view.ext", ""),
    ("view.html", "1"),
    ("view.braces", "0"),
    ("view.types", ""),
];

pub fn val(s: &conf::Settings, k: &str) -> String {
    let v = s.free(k);
    let v = if v.is_empty() { KEYS.iter().find(|d| d.0 == k).map_or("", |d| d.1) } else { v };
    v.to_string()
}

/// Files the system's player gets instead, and pictures only another program can show.
pub const MEDIA: [&str; 14] =
    ["avi", "wav", "mp3", "mp4", "mkv", "mov", "wmv", "mpg", "mpeg", "ogg", "flac", "m4a", "mid", "webm"];
pub const OTHER_PICS: [&str; 8] = ["pcx", "psd", "jp2", "heic", "svg", "wmf", "emf", "dds"];

/// The code pages of the menu: number (0 to 2 are the system's Windows, DOS and Mac sets), name.
const PAGES: [(u32, &str, &str); 20] = [
    (0, "ANSI (Windows)", "ANSI (Windows)"),
    (1, "ASCII/DOS", "ASCII/DOS"),
    (1250, "Osteuropa", "Eastern Europe"),
    (1251, "Kyrillisch", "Cyrillic"),
    (1252, "Westlich", "Western"),
    (1253, "Griechisch", "Greek"),
    (1254, "Türkisch", "Turkish"),
    (1255, "Hebräisch", "Hebrew"),
    (1256, "Arabisch", "Arabic"),
    (1257, "Baltisch", "Baltic"),
    (1258, "Vietnamesisch", "Vietnamese"),
    (936, "Chinesisch (vereinfacht)", "Chinese (simplified)"),
    (950, "Chinesisch (traditionell)", "Chinese (traditional)"),
    (932, "Japanisch", "Japanese"),
    (949, "Koreanisch", "Korean"),
    (874, "Thai", "Thai"),
    (437, "DOS-USA", "DOS US"),
    (850, "DOS-LATIN1", "DOS Latin 1"),
    (20866, "KOI8-R", "KOI8-R"),
    (2, "MacOS", "MacOS"),
];
const BY_FONT: u32 = u32::MAX;
const ZOOMS: [u16; 9] = [25, 50, 75, 100, 125, 150, 200, 300, 400];
/// The longest row without line wrap, so that one endless line cannot stall the window.
const ROW_MAX: usize = 4096;
/// Where the text starts in a row of the hex view: offset, colon, 16 bytes, bar.
const HEX_TEXT: usize = 61;
const SCHEMES: [&str; 3] = ["http://", "https://", "ftp://"];

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Act {
    Open,
    Next,
    Prev,
    Reload,
    SaveAs,
    Print,
    Close,
    Copy,
    CopyHex,
    All,
    Find,
    Again,
    Back,
    Url,
    Download,
    Urls,
    Mode(u8),
    Font(u8),
    Wrap,
    Caret,
    Fit,
    FitBig,
    Center,
    TurnR,
    TurnL,
    Mirror,
    PicZoom(i8),
    PicReset,
    Goto,
    Conf,
    SavePos,
    Zoom(u16),
    Cp(u32),
    CpAsk,
    Ok,
    Sep,
}

/// A menu entry: German, English, key, what it does.
type Item = (&'static str, &'static str, &'static str, Act);
const SEP: Item = ("-", "-", "", Act::Sep);
const FILE: [Item; 8] = [
    ("Öffnen...", "Open...", "", Act::Open),
    ("Nächste Datei", "Next file", "N", Act::Next),
    ("Vorhergehende", "Previous", "P", Act::Prev),
    ("Datei neu laden", "Reload file", "F2", Act::Reload),
    ("Speichern unter...", "Save as...", "", Act::SaveAs),
    ("Drucken...", "Print...", "Strg+P", Act::Print),
    SEP,
    ("Beenden", "Exit", "Esc", Act::Close),
];
const EDIT: [Item; 12] = [
    ("Zu Position springen...", "Go to position...", "Strg+G", Act::Goto),
    SEP,
    ("Als Text kopieren", "Copy as text", "Strg+C", Act::Copy),
    ("Als Hex-Zeichen kopieren", "Copy as hex characters", "Strg+Umschalt+C", Act::CopyHex),
    ("Alles markieren", "Select all", "Strg+A", Act::All),
    SEP,
    ("Suchen...", "Find...", "F7", Act::Find),
    ("Weitersuchen", "Find next", "F3", Act::Again),
    SEP,
    ("URL kopieren", "Copy URL", "", Act::Url),
    ("Ziel herunterladen als...", "Download target as...", "", Act::Download),
    ("Alle URLs kopieren", "Copy all URLs", "", Act::Urls),
];
const OPTS: [Item; 27] = [
    ("1 nur Text", "1 Text only", "1", Act::Mode(1)),
    ("2 Binär", "2 Binary", "2", Act::Mode(2)),
    ("3 Hexadezimal", "3 Hexadecimal", "3", Act::Mode(3)),
    ("4 Bild", "4 Picture", "4", Act::Mode(4)),
    ("5 HTML-Text (entferne Tags)", "5 HTML text (strip tags)", "5", Act::Mode(5)),
    ("6 Unicode", "6 Unicode", "6", Act::Mode(6)),
    ("7 UTF-8", "7 UTF-8", "7", Act::Mode(7)),
    SEP,
    ("ANSI-Zeichensatz", "ANSI character set", "A", Act::Font(0)),
    ("ASCII-Zeichensatz", "ASCII character set", "S", Act::Font(1)),
    ("Variable Buchstabenbreite", "Variable character width", "V", Act::Font(2)),
    SEP,
    ("Zeilenumbruch", "Wrap lines", "W", Act::Wrap),
    ("Zeige Textcursor", "Show text cursor", "", Act::Caret),
    SEP,
    ("Bild der Fenstergröße anpassen", "Fit picture to window", "F", Act::Fit),
    ("Nur größere Bilder anpassen", "Fit larger pictures only", "", Act::FitBig),
    ("Bilder zentrieren", "Center pictures", "", Act::Center),
    SEP,
    ("Nach rechts drehen", "Turn right", "R", Act::TurnR),
    ("Nach links drehen", "Turn left", "Umschalt+R", Act::TurnL),
    ("Spiegeln", "Mirror", "M", Act::Mirror),
    ("Vergrößern", "Zoom in", "+", Act::PicZoom(1)),
    ("Verkleinern", "Zoom out", "-", Act::PicZoom(-1)),
    ("Originalgröße", "Original size", "0", Act::PicReset),
    SEP,
    ("Konfigurieren...", "Configure...", "", Act::Conf),
];

#[derive(Default, Clone)]
pub struct Find {
    pub text: String,
    pub case: bool,
    pub words: bool,
    pub back: bool,
    pub hex: bool,
    /// the text is a regular expression (text views only)
    pub regex: bool,
}

/// What decides how a file opens.
#[derive(Default, Clone)]
struct Conf {
    start: u8,
    font: u8,
    pics: bool,
    rtf: bool,
    html: bool,
    braces: bool,
    types: String,
}

#[derive(Default)]
pub struct Viewer {
    pub title: String,
    list: Vec<Src>,
    at: usize,
    /// the bytes of the file: in memory up to the limit, else read where they are needed
    bytes: Store,
    /// the search of the whole file that runs in the background
    scan: Option<Scan>,
    /// the file is longer than what was read
    cut: bool,
    /// 1 text, 2 binary, 3 hex, 4 picture, 5 HTML as text, 6 UTF-16, 7 UTF-8
    pub mode: u8,
    /// 0 ANSI, 1 ASCII (DOS), 2 variable width
    pub font: u8,
    /// the code page picked in the menu; none = the one of the font
    cp: Option<u32>,
    pub wrap: bool,
    fit: bool,
    fit_big: bool,
    center: bool,
    caret: bool,
    /// per cent
    zoom: u16,
    /// characters per row: text, binary
    width: [usize; 2],
    /// a hit of the search shows this many rows below the top
    top: usize,
    c: Conf,
    /// the decoded text of the text views
    text: String,
    /// one byte's character in the binary and hex views
    chars: Vec<char>,
    /// the rows as byte ranges: of `text` in the text views, of `bytes` in the binary and hex views
    rows: Vec<(usize, usize)>,
    /// the width the rows were made for
    cols: usize,
    /// what is marked: where the marking began and where it ends now, as places in `text` or `bytes`
    pub sel: (usize, usize),
    drag: bool,
    /// the pictures of the file: one, or the frames of an animation
    frames: Vec<pic::Frame>,
    /// the frame on screen and when it came up
    frame: usize,
    shown_since: Option<Instant>,
    /// quarter turns clockwise and mirroring of the picture, as the user set them
    turn: u8,
    flip: bool,
    /// the scale the picture is drawn at when it is not fitted; none = the zoom percent
    pscale: Option<f32>,
    /// the scale drawn last, for zooming from it
    pshown: f32,
    /// how far the picture is dragged from its place
    pan: egui::Vec2,
    /// the texture of the frame, with the frame, quarter turns and mirroring it shows
    tex: Option<egui::TextureHandle>,
    tex_key: (usize, u8, bool),
    links: Vec<String>,
    off: egui::Vec2,
    page: f32,
    row_h: f32,
    goto: Option<f32>,
    /// a place to bring into view
    show: Option<usize>,
    /// a line to type in: 0 open, 1 save as, 2 search, 3 code page, 4 download target; text; just opened
    prompt: Option<(u8, String, bool)>,
    /// the file "save as" asked about before writing over it
    sure: Option<PathBuf>,
    url: String,
    pub find: Find,
    pub note: String,
    pub conf: Option<Draft>,
    fresh: bool,
    fetch: Option<std::process::Child>,
}

/// A search of a whole file, running in a thread: its answer comes over `rx` as the byte range of the hit.
struct Scan {
    rx: mpsc::Receiver<Option<(u64, u64)>>,
    cancel: Arc<AtomicBool>,
    /// the offset the search has read to
    done: Arc<AtomicU64>,
    len: u64,
    texty: bool,
}

impl Drop for Viewer {
    fn drop(&mut self) {
        self.scan_stop();
    }
}

fn file_name(p: &Path) -> String {
    p.file_name().map_or_else(|| p.display().to_string(), |n| n.to_string_lossy().into_owned())
}

fn ext_of(name: &str) -> String {
    Path::new(name).extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default()
}

/// Columns a piece of text takes: tabs go on to the next multiple of 8.
fn cols(s: &str) -> usize {
    s.chars().fold(0, |c, ch| if ch == '\t' { c + 8 - c % 8 } else { c + 1 })
}

/// A row as it is drawn: tabs as blanks, one blank for anything else that cannot be drawn.
fn expand(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    let mut col = 0;
    for ch in s.chars() {
        let n = if ch == '\t' { 8 - col % 8 } else { 1 };
        o.extend(std::iter::repeat_n(if ch.is_control() { ' ' } else { ch }, n));
        col += n;
    }
    o
}

/// Rows of a text as byte ranges. A line ends at its line break; longer than `width` columns it breaks
/// after the last blank, or inside the word when there is none.
fn text_rows(t: &str, width: usize) -> Vec<(usize, usize)> {
    let mut rows = vec![];
    let mut start = 0;
    for line in t.split_inclusive('\n') {
        let end = start + line.trim_end_matches(['\n', '\r']).len();
        let body = &t[start..end];
        if body.len() <= width && !body.contains('\t') {
            rows.push((start, end));
        } else {
            wrap_line(&mut rows, t, start, end, width);
        }
        start += line.len();
    }
    rows
}

/// Breaks the long line `t[start..end]` into rows of at most `width` columns, after its last blank where there is one.
fn wrap_line(rows: &mut Vec<(usize, usize)>, t: &str, start: usize, end: usize, width: usize) {
    let body = &t[start..end];
    let (mut from, mut col, mut blank) = (start, 0, None::<usize>);
    for (i, ch) in body.char_indices() {
        let at = start + i;
        if col + (if ch == '\t' { 8 - col % 8 } else { 1 }) > width && at > from {
            let cut = blank.filter(|b| *b > from).unwrap_or(at);
            rows.push((from, cut));
            (from, col, blank) = (cut, cols(&t[cut..at]), None);
        }
        col += if ch == '\t' { 8 - col % 8 } else { 1 };
        if ch == ' ' || ch == '\t' {
            blank = Some(at + 1);
        }
    }
    rows.push((from, end));
}

/// The character of every byte in the binary and hex views; what cannot be drawn is a dot.
fn table(cp: u32) -> Vec<char> {
    let high: Vec<u8> = (0x80..=0xFFu8).collect();
    let up = sys::decode(cp, &high)
        .map(|s| s.chars().collect::<Vec<char>>())
        .filter(|v| v.len() == 128)
        .unwrap_or_else(|| tools::plain_dec(&high, cp == 1).chars().collect());
    (0..256usize)
        .map(|b| if b < 0x80 { b as u8 as char } else { up[b - 0x80] })
        .map(|c| if c.is_control() || c == '\u{fffd}' { '.' } else { c })
        .collect()
}

/// estimated: text whose letters beyond ASCII sit where DOS has its umlauts and frames is DOS text
fn dosish(b: &[u8]) -> bool {
    let head = &b[..b.len().min(8000)];
    let n = |lo: u8, hi: u8| head.iter().filter(|c| (lo..=hi).contains(*c)).count();
    !utf8_head(head) && n(0x80, 0x9F) + n(0xB0, 0xBF) > n(0xC0, 0xFF)
}

fn utf8_head(b: &[u8]) -> bool {
    match std::str::from_utf8(b) {
        Ok(_) => true,
        // a character cut in two at the very end
        Err(e) => e.error_len().is_none() && b.len() - e.valid_up_to() < 4,
    }
}

fn utf16(b: &[u8]) -> String {
    let (be, b) = match b {
        [0xFE, 0xFF, r @ ..] => (true, r),
        [0xFF, 0xFE, r @ ..] => (false, r),
        _ => (false, b),
    };
    let w: Vec<u16> =
        b.as_chunks::<2>().0.iter().map(|c| if be { u16::from_be_bytes(*c) } else { u16::from_le_bytes(*c) }).collect();
    String::from_utf16_lossy(&w)
}

const ENTITIES: [(&str, &str); 14] = [
    ("amp", "&"),
    ("lt", "<"),
    ("gt", ">"),
    ("quot", "\""),
    ("apos", "'"),
    ("nbsp", " "),
    ("auml", "ä"),
    ("ouml", "ö"),
    ("uuml", "ü"),
    ("Auml", "Ä"),
    ("Ouml", "Ö"),
    ("Uuml", "Ü"),
    ("szlig", "ß"),
    ("euro", "€"),
];

/// Text between tags: runs of blanks and line breaks are one blank, `&name;` is its character.
fn html_piece(out: &mut String, s: &str) {
    let mut rest = s;
    let push = |out: &mut String, t: &str| {
        for ch in t.chars() {
            if !ch.is_whitespace() {
                out.push(ch);
            } else if !out.is_empty() && !out.ends_with([' ', '\n']) {
                out.push(' ');
            }
        }
    };
    while let Some(a) = rest.find('&') {
        push(out, &rest[..a]);
        rest = &rest[a + 1..];
        let name = rest.find(';').filter(|e| *e <= 8).map(|e| &rest[..e]);
        let known = name.and_then(|n| {
            let code = n.strip_prefix('#').and_then(|d| match d.strip_prefix(['x', 'X']) {
                Some(h) => u32::from_str_radix(h, 16).ok(),
                None => d.parse().ok(),
            });
            code.and_then(char::from_u32)
                .map(String::from)
                .or_else(|| ENTITIES.iter().find(|e| e.0 == n).map(|e| e.1.to_string()))
        });
        match (name, known) {
            (Some(n), Some(c)) => {
                out.push_str(&c);
                rest = &rest[n.len() + 1..];
            }
            _ => out.push('&'),
        }
    }
    push(out, rest);
}

/// The value of an attribute inside a tag.
fn attr(tag: &str, name: &str) -> Option<String> {
    let at = tag.to_ascii_lowercase().find(name)?;
    let v = tag[at + name.len()..].trim_start().strip_prefix('=')?.trim_start();
    let v = match v.chars().next()? {
        q @ ('"' | '\'') => v[1..].split(q).next()?,
        _ => v.split_whitespace().next()?,
    };
    Some(v.to_string())
}

/// The text, the links and the state of an HTML file while its tags are read.
#[derive(Default)]
struct Html {
    out: String,
    links: Vec<String>,
    /// the target of the link whose text is being read
    href: Option<String>,
    /// the element whose content is left out (script, style)
    skip: Option<&'static str>,
}

impl Html {
    /// What a tag does to the text: `name` is its lower-case name, `end` marks a closing tag.
    fn tag(&mut self, tag: &str, name: &str, end: bool, braces: bool) {
        match name {
            "script" if !end => self.skip = Some("script"),
            "style" if !end => self.skip = Some("style"),
            "br" => self.out.push('\n'),
            "p" | "div" | "tr" | "li" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "table" | "ul" | "ol" | "title"
            | "hr" | "pre"
                if !self.out.is_empty() && !self.out.ends_with('\n') =>
            {
                self.out.push('\n')
            }
            "a" if !end => {
                self.href = attr(tag, "href");
                self.links.extend(self.href.clone());
            }
            "a" => {
                if let (true, Some(u)) = (braces, self.href.take()) {
                    self.out.push_str(&format!(" {{{u}}}"));
                }
            }
            _ => {}
        }
    }
}

/// HTML as plain text: the tags go, blocks end their line, a link can follow its text in braces.
/// Returns the text and the targets of all links.
fn html_text(h: &str, braces: bool) -> (String, Vec<String>) {
    let (mut s, mut rest) = (Html::default(), h);
    while let Some(lt) = rest.find('<') {
        if s.skip.is_none() {
            html_piece(&mut s.out, &rest[..lt]);
        }
        let close = if rest[lt..].starts_with("<!--") { "-->" } else { ">" };
        let Some(gt) = rest[lt..].find(close) else {
            rest = "";
            break;
        };
        let tag = &rest[lt + 1..lt + gt];
        rest = &rest[lt + gt + close.len()..];
        let low = tag.trim().to_ascii_lowercase();
        let end = low.starts_with('/');
        let name = low.trim_start_matches('/').split(|c: char| !c.is_ascii_alphanumeric()).next().unwrap_or("");
        if let Some(skip) = s.skip {
            if end && name == skip {
                s.skip = None;
            }
            continue;
        }
        s.tag(tag, name, end, braces);
    }
    if s.skip.is_none() {
        html_piece(&mut s.out, rest);
    }
    (s.out, s.links)
}

/// The reading state of an RTF text: the place read to, the group depth and the group whose text is left out.
struct Rtf<'a> {
    r: &'a str,
    b: &'a [u8],
    i: usize,
    depth: usize,
    skip: Option<usize>,
    out: String,
}

/// The text of an RTF file without its formatting.
fn rtf_text(r: &str) -> String {
    let mut st = Rtf { r, b: r.as_bytes(), i: 0, depth: 0, skip: None, out: String::new() };
    while st.i < st.b.len() {
        st.token();
    }
    st.out
}

impl Rtf<'_> {
    fn digit(&self, i: usize) -> bool {
        self.b.get(i).is_some_and(u8::is_ascii_digit)
    }

    /// Reads the next token: a group brace, a backslash sequence, or a character of text.
    fn token(&mut self) {
        if !self.r.is_char_boundary(self.i) {
            self.i += 1;
            return;
        }
        match self.b[self.i] {
            b'{' => {
                self.depth += 1;
                self.i += 1;
            }
            b'}' => {
                if self.skip == Some(self.depth) {
                    self.skip = None;
                }
                self.depth = self.depth.saturating_sub(1);
                self.i += 1;
            }
            b'\r' | b'\n' => self.i += 1,
            b'\\' => self.control(),
            _ => {
                let ch = self.r[self.i..].chars().next().unwrap_or(' ');
                if self.skip.is_none() {
                    self.out.push(ch);
                }
                self.i += ch.len_utf8();
            }
        }
    }

    /// A backslash: an escaped character, a hex byte, a star, or a control word; what it puts is written unless skipped.
    fn control(&mut self) {
        self.i += 1;
        let put = match self.b.get(self.i).copied() {
            Some(c @ (b'\\' | b'{' | b'}')) => {
                self.i += 1;
                Some(c as char)
            }
            Some(b'\'') => {
                let byte = self.r.get(self.i + 1..self.i + 3).and_then(|h| u8::from_str_radix(h, 16).ok());
                self.i += 3;
                byte.and_then(|x| tools::plain_dec(&[x], false).chars().next())
            }
            Some(b'*') => {
                self.skip = self.skip.or(Some(self.depth));
                self.i += 1;
                None
            }
            Some(c) if c.is_ascii_alphabetic() => self.word(),
            Some(_) => {
                self.i += 1;
                None
            }
            None => None,
        };
        if let (Some(c), None) = (put, self.skip) {
            self.out.push(c);
        }
    }

    /// A control word after its backslash, with its number and its blank; returns the character it puts.
    fn word(&mut self) -> Option<char> {
        let r = self.r;
        let s = self.i;
        while self.b.get(self.i).is_some_and(u8::is_ascii_alphabetic) {
            self.i += 1;
        }
        let word = &r[s..self.i];
        let ns = self.i;
        if self.b.get(self.i) == Some(&b'-') || self.digit(self.i) {
            self.i += 1;
            while self.digit(self.i) {
                self.i += 1;
            }
        }
        let num = r[ns..self.i].parse::<i32>().ok();
        if self.b.get(self.i) == Some(&b' ') {
            self.i += 1;
        }
        match word {
            "par" | "line" => Some('\n'),
            "tab" => Some('\t'),
            "u" => {
                self.skip_fallback();
                num.and_then(|n| char::from_u32(n.rem_euclid(65536) as u32))
            }
            "fonttbl" | "colortbl" | "stylesheet" | "info" | "pict" | "header" | "footer" | "object" => {
                self.skip = self.skip.or(Some(self.depth));
                None
            }
            _ => None,
        }
    }

    /// After `\u`: the stand-in for readers without Unicode follows, one character or `\'hh`, and is left out.
    fn skip_fallback(&mut self) {
        let next = self.b.get(self.i).copied().unwrap_or(b'\\');
        if next == b'\\' && self.b.get(self.i + 1) == Some(&b'\'') {
            self.i += 4;
        } else if next.is_ascii() && !matches!(next, b'\\' | b'{' | b'}') {
            self.i += 1;
        }
    }
}

/// The addresses in a text.
fn urls(t: &str) -> Vec<String> {
    let mut v = vec![];
    let mut rest = t;
    while let Some(at) = SCHEMES.iter().filter_map(|s| rest.find(s)).min() {
        let end = rest[at..].find(|c: char| c.is_whitespace() || "\"'<>)}]".contains(c)).map_or(rest.len(), |e| at + e);
        v.push(rest[at..end].to_string());
        rest = &rest[end..];
    }
    v
}

/// The lines of some bytes as the viewer would show them at first; for the quick view.
pub fn plain_lines(s: &conf::Settings, name: &str, b: Vec<u8>, cut: bool) -> Vec<String> {
    let mut v = Viewer::default();
    v.adopt(s);
    v.c.pics = false;
    v.list = vec![Src::Mem(name.into(), b, cut)];
    if v.load().is_err() {
        return vec![];
    }
    v.lines()
}

impl Viewer {
    pub fn open(s: &conf::Settings, list: Vec<Src>, at: usize) -> io::Result<Viewer> {
        let mut v = Viewer::default();
        (v.list, v.at, v.zoom, v.fresh) = (list, at, 100, true);
        v.adopt(s);
        v.load()?;
        Ok(v)
    }

    /// Takes over the settings.
    fn adopt(&mut self, s: &conf::Settings) {
        let on = |k: &str| val(s, k) == "1";
        let num = |k: &str, lo: usize, hi: usize| val(s, k).trim().parse::<usize>().unwrap_or(lo).clamp(lo, hi);
        self.c = Conf {
            start: num("view.start", 0, 3) as u8,
            font: num("view.font", 0, 3) as u8,
            pics: on("view.pics"),
            rtf: on("view.rtf"),
            html: on("view.html"),
            braces: on("view.braces"),
            types: val(s, "view.types"),
        };
        self.width = [num("view.w_text", 10, ROW_MAX), num("view.w_bin", 10, 1000)];
        self.top = num("view.top", 0, 100);
        (self.wrap, self.fit, self.fit_big, self.center, self.caret) =
            (on("view.wrap"), on("view.fit"), on("view.fit_big"), on("view.center"), on("view.caret"));
        self.zoom = self.zoom.max(25);
        self.cols = 0;
    }

    fn load(&mut self) -> io::Result<()> {
        let Some(src) = self.list.get(self.at) else {
            return Err(io::Error::other("nothing to show"));
        };
        // a file on disk is read where it is needed; an archive entry or the caller's bytes are held
        let (title, store, cut) = match src {
            Src::File(p) => (file_name(p), Store::disk(p)?, false),
            Src::Zip(z, n) => {
                let mut b = fsops::read_head(z, Some(n.as_str()), VIEW_MAX + 1)?;
                let cut = b.len() as u64 > VIEW_MAX;
                b.truncate(VIEW_MAX as usize);
                (n.rsplit('/').next().unwrap_or(n).to_string(), Store::Mem(b), cut)
            }
            Src::Mem(t, b, cut) => {
                let mut b = b.clone();
                let c = *cut || b.len() as u64 > VIEW_MAX;
                b.truncate(VIEW_MAX as usize);
                (t.clone(), Store::Mem(b), c)
            }
        };
        self.scan_stop();
        self.cut = cut || store.len() > VIEW_MAX;
        self.bytes = store;
        self.font = match self.c.font {
            3 => dosish(&self.bytes.get(0, 8000)) as u8,
            f => f,
        };
        self.title = title;
        self.cp = None;
        (self.turn, self.flip) = (0, false);
        let m = self.auto(self.c.pics);
        if !self.set_mode(m) {
            let m = self.auto(false);
            self.set_mode(m);
        }
        Ok(())
    }

    /// The view a file opens in.
    fn auto(&self, pics: bool) -> u8 {
        let head = self.bytes.get(0, 8000);
        let b = head.as_slice();
        let ext = ext_of(&self.title);
        let by_type = self
            .c
            .types
            .split_whitespace()
            .filter_map(|t| t.split_once([':', '=']))
            .find(|t| t.0.trim_start_matches(['*', '.']).eq_ignore_ascii_case(&ext));
        if let Some(m) =
            by_type.and_then(|t| t.1.parse::<u8>().ok()).filter(|m| (1..=7).contains(m) && (*m != 4 || pics))
        {
            return m;
        }
        if pics && image::guess_format(b).is_ok() {
            return 4;
        }
        match self.c.start {
            0 => return 1,
            1 => return 2,
            2 => return 3,
            _ => {}
        }
        let head = &b[..b.len().min(8000)];
        match b {
            _ if self.c.html && matches!(ext.as_str(), "htm" | "html") => 5,
            [0xFF, 0xFE, ..] | [0xFE, 0xFF, ..] => 6,
            [0xEF, 0xBB, 0xBF, ..] => 7,
            _ if head.contains(&0) => 2,
            _ if !head.is_ascii() && utf8_head(head) => 7,
            _ => 1,
        }
    }

    fn page_now(&self) -> u32 {
        self.cp.unwrap_or((self.font == 1) as u32)
    }

    fn plain(&self, b: &[u8]) -> String {
        if b.is_ascii() {
            return String::from_utf8_lossy(b).into_owned();
        }
        let cp = self.page_now();
        sys::decode(cp, b).unwrap_or_else(|| tools::plain_dec(b, cp == 1))
    }

    /// Shows the bytes in view `m`. False = they cannot be shown that way.
    pub fn set_mode(&mut self, m: u8) -> bool {
        // the text and the pictures need the bytes in memory; the binary and hex views read what they show
        let raw = if matches!(m, 2 | 3) { vec![] } else { self.bytes.get(0, VIEW_MAX as usize) };
        let b = raw.as_slice();
        let (mut text, mut links) = (String::new(), vec![]);
        match m {
            1 => {
                text = self.plain(b);
                if self.c.rtf && ext_of(&self.title) == "rtf" && b.starts_with(b"{\\rtf") {
                    text = rtf_text(&text);
                }
            }
            2 | 3 => {}
            4 => match pic::decode(b) {
                Some(f) => self.frames = f,
                None => return false,
            },
            5 => {
                let raw = if utf8_head(b) { String::from_utf8_lossy(b).into_owned() } else { self.plain(b) };
                (text, links) = html_text(&raw, self.c.braces);
            }
            6 => text = utf16(b),
            7 => text = String::from_utf8_lossy(b.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(b)).into_owned(),
            _ => return false,
        }
        (self.mode, self.text, self.links, self.sel) = (m, text, links, (0, 0));
        // a picture starts at its first frame, fitted, unmoved and as it is in the file
        (self.frame, self.shown_since, self.pscale, self.pan, self.tex) = (0, None, None, egui::Vec2::ZERO, None);
        self.chars = table(self.page_now());
        self.goto = Some(0.0);
        self.build(self.want(usize::MAX));
        true
    }

    /// Draws the picture at scale `s` from now on, instead of fitting it to the window.
    fn zoom_to(&mut self, s: f32) {
        let s = s.clamp(0.05, 16.0);
        // the drag keeps its place relative to the picture
        self.pan *= s / self.pshown.max(f32::MIN_POSITIVE);
        (self.pscale, self.fit, self.pshown) = (Some(s), false, s);
    }

    pub fn texty(&self) -> bool {
        matches!(self.mode, 1 | 5 | 6 | 7)
    }

    /// The row width to build for when `avail` characters fit the window.
    fn want(&self, avail: usize) -> usize {
        match (self.texty(), self.wrap) {
            (false, _) => 1,
            (true, true) => self.width[0].min(avail).max(10),
            (true, false) => ROW_MAX,
        }
    }

    fn build(&mut self, cols: usize) {
        self.rows = match self.mode {
            // the binary and hex rows are counted from the width, not listed: a big file has millions
            2..=4 => vec![],
            _ => text_rows(&self.text, cols),
        };
        self.cols = cols;
    }

    /// The width of a row of the binary and hex views.
    fn chunk(&self) -> Option<usize> {
        match self.mode {
            2 => Some(self.width[1]),
            3 => Some(16),
            _ => None,
        }
    }

    /// The number of rows shown.
    fn nrows(&self) -> usize {
        match self.chunk() {
            Some(w) => self.len().div_ceil(w),
            None => self.rows.len(),
        }
    }

    /// The bytes or text range of row `i`.
    fn span(&self, i: usize) -> (usize, usize) {
        match self.chunk() {
            Some(w) => {
                let len = self.len();
                ((i * w).min(len), ((i + 1) * w).min(len))
            }
            None => self.rows[i],
        }
    }

    /// The "[...]" row shows where the text ends with the limit, not for a file read in blocks.
    fn shows_cut(&self) -> bool {
        self.cut && (self.texty() || !self.bytes.is_disk())
    }

    fn len(&self) -> usize {
        if self.texty() {
            self.text.len()
        } else {
            self.bytes.len() as usize
        }
    }

    pub fn row_text(&self, i: usize) -> String {
        let (s, e) = self.span(i);
        match self.mode {
            2 => self.bytes.get(s as u64, e - s).iter().map(|b| self.chars[*b as usize]).collect(),
            3 => {
                let b = self.bytes.get(s as u64, e - s);
                let b = b.as_slice();
                let hex: String =
                    b.iter().enumerate().map(|(n, x)| format!("{x:02X}{}", if n == 7 { '|' } else { ' ' })).collect();
                let text: String = b.iter().map(|b| self.chars[*b as usize]).collect();
                format!("{s:08X}: {hex:<48} | {text}")
            }
            _ => expand(&self.text[s..e]),
        }
    }

    /// All rows as text; a last "[...]" says that the file goes on.
    pub fn lines(&self) -> Vec<String> {
        (0..self.nrows()).map(|i| self.row_text(i)).chain(self.shows_cut().then(|| "[...]".to_string())).collect()
    }

    #[cfg(test)]
    pub fn pic_size(&self) -> Option<[usize; 2]> {
        self.frames.first().filter(|_| self.mode == 4).map(|p| p.img.size)
    }

    fn row_at(&self, off: usize) -> usize {
        match self.chunk() {
            Some(w) => (off / w).min(self.nrows().saturating_sub(1)),
            None => self.rows.partition_point(|r| r.0 <= off).saturating_sub(1),
        }
    }

    /// The column of row `row` where the place `off` is drawn (in the hex view: in its text).
    fn col_of(&self, row: usize, off: usize) -> usize {
        let (s, e) = self.span(row);
        let off = off.clamp(s, e);
        match self.mode {
            2 => off - s,
            3 => HEX_TEXT + off - s,
            _ => cols(&self.text[s..off]),
        }
    }

    /// The place drawn at column `col` of row `row`.
    fn off_of(&self, row: usize, col: usize) -> usize {
        let (s, e) = self.span(row);
        match self.mode {
            2 => (s + col).min(e),
            3 => (s + if col >= HEX_TEXT { col - HEX_TEXT } else { col.saturating_sub(10) / 3 }).min(e),
            _ => {
                let mut c = 0;
                for (i, ch) in self.text[s..e].char_indices() {
                    c += if ch == '\t' { 8 - c % 8 } else { 1 };
                    if c > col {
                        return s + i;
                    }
                }
                e
            }
        }
    }

    /// The marked columns of a row.
    fn marks(&self, row: usize) -> Vec<(usize, usize)> {
        let (a, b) = (self.sel.0.min(self.sel.1), self.sel.0.max(self.sel.1));
        let (s, e) = self.span(row);
        let (x, y) = (a.max(s), b.min(e));
        if x >= y {
            return vec![];
        }
        let text = (self.col_of(row, x), self.col_of(row, y));
        if self.mode == 3 {
            vec![(10 + 3 * (x - s), 9 + 3 * (y - s)), text]
        } else {
            vec![text]
        }
    }

    /// What is marked, as text or as the hex digits of its bytes.
    pub fn selected(&self, hex: bool) -> String {
        let (a, b) = (self.sel.0.min(self.sel.1), self.sel.0.max(self.sel.1).min(self.len()));
        if a >= b {
            return String::new();
        }
        // ponytail: in the text views the hex digits are those of the text as UTF-8; the hex view gives the file's own bytes
        // ponytail: a copy of a whole big file is cut at the limit
        let b = b.min(a + VIEW_MAX as usize);
        let owned = if self.texty() { vec![] } else { self.bytes.get(a as u64, b - a) };
        let bytes: &[u8] = if self.texty() { &self.text.as_bytes()[a..b] } else { &owned };
        match (hex, self.texty()) {
            (true, _) => bytes.iter().map(|x| format!("{x:02X}")).collect::<Vec<_>>().join(" "),
            (false, true) => self.text[a..b].to_string(),
            (false, false) => bytes.iter().map(|x| self.chars[*x as usize]).collect(),
        }
    }

    /// The first address in what is marked, in the row of the marking's end, or behind a link.
    fn url_here(&self) -> Option<String> {
        if !self.texty() || self.nrows() == 0 {
            return None;
        }
        let (s, e) = self.span(self.row_at(self.sel.1));
        let link = || self.links.iter().find(|u| SCHEMES.iter().any(|s| u.starts_with(s))).cloned();
        urls(&self.selected(false))
            .into_iter()
            .next()
            .or_else(|| urls(&self.text[s..e]).into_iter().next())
            .or_else(link)
    }

    fn all_urls(&self) -> Vec<String> {
        let mut v = self.links.clone();
        if self.texty() {
            v.extend(urls(&self.text));
        }
        v.dedup();
        v
    }

    /// Looks for the text of the search, from the marked hit on; `back` = towards the start.
    pub fn search(&mut self, back: bool, de: bool) {
        let f = self.find.clone();
        let texty = self.texty();
        if self.bytes.is_disk() && self.bytes.len() > VIEW_MAX {
            return self.scan_start(&f, back, de);
        }
        if f.regex && texty && !f.hex {
            return self.search_re(&f, back, de);
        }
        let raw = f.hex && !texty;
        let Some(needle) = self.needle(&f, raw, texty, de) else {
            return;
        };
        let n = needle.len();
        if n == 0 {
            return;
        }
        match self.find_at(&f, &needle, back, texty, raw) {
            Some(p) => {
                (self.sel, self.show) = ((p, p + n), Some(p));
                self.note.clear();
            }
            None => self.note = format!("{} {}", tr(de, "Nicht gefunden:", "Not found:"), f.text),
        }
    }

    /// Starts the search of the whole file in a thread; `scan_poll` shows the hit when it is found.
    // ponytail: in the text view of a big file the marked places are taken as offsets in the file
    fn scan_start(&mut self, f: &Find, back: bool, de: bool) {
        self.scan_stop();
        let texty = self.texty();
        let raw = f.hex && !texty;
        let m = if f.regex && texty {
            let pat = if f.words { format!(r"\b(?:{})\b", f.text) } else { f.text.clone() };
            match regex::bytes::RegexBuilder::new(&pat).case_insensitive(!f.case).build() {
                Ok(re) => scan::Matcher::Re(re),
                Err(e) => {
                    self.note = format!("{} {e}", tr(de, "Ungültiger Ausdruck:", "Invalid expression:"));
                    return;
                }
            }
        } else {
            let needle =
                if texty { f.text.as_bytes().to_vec() } else { self.needle(f, raw, texty, de).unwrap_or_default() };
            if needle.is_empty() {
                return;
            }
            scan::Matcher::Bytes { needle, words: f.words, fold: !f.case && !raw }
        };
        let (a, b) = (self.sel.0.min(self.sel.1), self.sel.0.max(self.sel.1));
        let len = self.bytes.len();
        let at = match (back, a == b) {
            (false, false) => b as u64,
            (false, true) => a as u64,
            (true, _) if a == b && a == 0 => len,
            (true, _) => a as u64,
        };
        let Some(path) = self.bytes.path().map(Path::to_path_buf) else {
            return;
        };
        let (tx, rx) = mpsc::channel();
        let (cancel, done) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicU64::new(at)));
        let (c, d) = (cancel.clone(), done.clone());
        std::thread::spawn(move || {
            let hit = scan::find(&path, &m, back, at, SCAN_WINDOW, &c, &d).ok().flatten();
            // a search that was stopped sends nothing that is shown
            let _ = tx.send(hit);
        });
        self.scan = Some(Scan { rx, cancel, done, len, texty });
        self.note = tr(de, "Suche läuft ... Esc bricht ab.", "Searching ... Esc stops.").into();
    }

    /// Shows the answer of the search of the whole file once it is in, or how far it has got.
    fn scan_poll(&mut self, de: bool) {
        let Some(s) = &self.scan else {
            return;
        };
        let (got, texty) = (s.rx.try_recv(), s.texty);
        let (done, len) = (s.done.load(Ordering::Relaxed), s.len.max(1));
        match got {
            Ok(hit) => {
                self.scan = None;
                match hit {
                    Some((p, e)) => {
                        // a hit in a text view is shown in the hex view, which reads the file where it is
                        if texty {
                            self.set_mode(3);
                        }
                        (self.sel, self.show) = ((p as usize, e as usize), Some(p as usize));
                        self.note.clear();
                    }
                    None => self.note = format!("{} {}", tr(de, "Nicht gefunden:", "Not found:"), self.find.text),
                }
            }
            Err(mpsc::TryRecvError::Empty) => {
                self.note = format!("{} {} %", tr(de, "Suche:", "Search:"), done * 100 / len);
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                self.scan = None;
                self.note = tr(de, "Die Suche ist abgebrochen.", "The search stopped.").into();
            }
        }
    }

    /// Stops the search of the whole file that runs, if one does.
    fn scan_stop(&mut self) {
        if let Some(s) = self.scan.take() {
            s.cancel.store(true, Ordering::Relaxed);
        }
    }

    /// Looks for a regular expression in the text, from the marked hit on; `back` = towards the start.
    fn search_re(&mut self, f: &Find, back: bool, de: bool) {
        let re = match find::compile(&f.text, f.case, f.words) {
            Ok(re) => re,
            Err(e) => {
                self.note = format!("{} {e}", tr(de, "Ungültiger Ausdruck:", "Invalid expression:"));
                return;
            }
        };
        let (a, b) = (self.sel.0.min(self.sel.1), self.sel.0.max(self.sel.1));
        let hit = if back {
            let end = if a == b && a == 0 { self.text.len() } else { a };
            find::prev(&re, &self.text, end)
        } else {
            // the next hit comes after the marked one, not inside it
            find::next(&re, &self.text, b)
        };
        match hit {
            Some((p, e)) => {
                (self.sel, self.show) = ((p, e), Some(p));
                self.note.clear();
            }
            None => self.note = format!("{} {}", tr(de, "Nicht gefunden:", "Not found:"), f.text),
        }
    }

    /// Puts the place at `pct` per cent of the file in view, at the top of the screen.
    pub fn jump(&mut self, pct: f64) {
        let mut at = (self.len() as f64 * pct / 100.0) as usize;
        if self.texty() {
            while at < self.text.len() && !self.text.is_char_boundary(at) {
                at += 1;
            }
        }
        (self.sel, self.show) = ((at, at), Some(at.min(self.len())));
    }

    /// Turns the picture by `q` quarters clockwise.
    fn turn_by(&mut self, q: u8) {
        self.turn = (self.turn + q) % 4;
    }

    /// The bytes the search looks for: hex pairs, or the text in the form the view holds it.
    /// None when the hex digits are wrong; the note says so then.
    fn needle(&mut self, f: &Find, raw: bool, texty: bool, de: bool) -> Option<Vec<u8>> {
        if raw {
            let digits: String = f.text.split_whitespace().collect();
            let pairs: Option<Vec<u8>> = (0..digits.len() / 2)
                .map(|i| digits.get(2 * i..2 * i + 2).and_then(|h| u8::from_str_radix(h, 16).ok()))
                .collect();
            let found = pairs.filter(|_| digits.len().is_multiple_of(2));
            if found.is_none() {
                self.note =
                    tr(de, "Hex-Zeichen sind Paare aus 0-9 und A-F.", "Hex characters are pairs of 0-9 and A-F.")
                        .into();
            }
            return found;
        }
        if texty {
            return Some((if f.case { f.text.clone() } else { f.text.to_lowercase() }).into_bytes());
        }
        let enc = |c: char| (32..256).find(|b| self.chars[*b] == c).unwrap_or(b'?' as usize) as u8;
        let n: Vec<u8> = f.text.chars().map(enc).collect();
        Some(if f.case { n } else { n.to_ascii_lowercase() })
    }

    /// The bytes searched: the text or the file's bytes, folded to lower case unless the case counts.
    fn haystack(&self, case: bool, texty: bool) -> Cow<'_, [u8]> {
        // ponytail: without "case" the letters of the text are folded as a whole; where that changes the length of any, only A to Z are
        match (texty, case) {
            (true, true) => Cow::Borrowed(self.text.as_bytes()),
            (true, false) => {
                let same = |c: char| c.to_lowercase().map(char::len_utf8).sum::<usize>() == c.len_utf8();
                let all = self.text.chars().all(same);
                Cow::Owned(if all { self.text.to_lowercase() } else { self.text.to_ascii_lowercase() }.into_bytes())
            }
            (false, true) => Cow::Owned(self.bytes.get(0, usize::MAX)),
            (false, false) => Cow::Owned(self.bytes.get(0, usize::MAX).to_ascii_lowercase()),
        }
    }

    /// The first hit of `needle` after the marked place (before it when `back`), or None.
    fn find_at(&self, f: &Find, needle: &[u8], back: bool, texty: bool, raw: bool) -> Option<usize> {
        let n = needle.len();
        let hay = self.haystack(f.case || raw, texty);
        let edge =
            |i: Option<usize>| i.and_then(|i| hay.get(i)).is_none_or(|c| c.is_ascii() && !c.is_ascii_alphanumeric());
        let fits = |p: &usize| {
            let p = *p;
            hay[p] == needle[0]
                && hay[p..p + n] == needle[..]
                && (!texty || (self.text.is_char_boundary(p) && self.text.is_char_boundary(p + n)))
                && (!f.words || (edge(p.checked_sub(1)) && edge(Some(p + n))))
        };
        let (a, b) = (self.sel.0.min(self.sel.1), self.sel.0.max(self.sel.1));
        let last = (hay.len() + 1).saturating_sub(n);
        if back {
            let end = if a == b && a == 0 { last } else { a.min(last) };
            (0..end).rev().find(fits)
        } else {
            ((a + (a != b) as usize).min(last)..last).find(fits)
        }
    }

    fn step(&mut self, next: bool) {
        let n = self.list.len();
        if n > 1 {
            let old = self.at;
            self.at = (self.at + if next { 1 } else { n - 1 }) % n;
            if let Err(e) = self.load() {
                self.at = old;
                self.note = e.to_string();
            }
        }
    }

    fn save(&self, to: &Path) -> io::Result<()> {
        match &self.list[self.at] {
            // a file written onto itself would be emptied first
            Src::File(p) if std::fs::canonicalize(to).is_ok_and(|t| std::fs::canonicalize(p).is_ok_and(|p| p == t)) => {
                Ok(())
            }
            Src::File(p) => std::fs::copy(p, to).map(|_| ()),
            Src::Zip(z, n) => std::fs::write(to, fsops::read_head(z, Some(n.as_str()), u64::MAX)?),
            Src::Mem(_, b, _) => std::fs::write(to, b),
        }
    }

    /// A file on disk with what is shown, for the programs that need one.
    fn on_disk(&self) -> io::Result<PathBuf> {
        match &self.list[self.at] {
            Src::File(p) => Ok(p.clone()),
            _ => {
                let p = std::env::temp_dir().join(format!("twin-panel-view-{}", file_name(Path::new(&self.title))));
                self.save(&p).map(|_| p)
            }
        }
    }

    fn ask(&mut self, kind: u8, text: String) {
        (self.prompt, self.sure) = (Some((kind, text, true)), None);
        self.note.clear();
    }

    fn font_id(&self) -> FontId {
        let f = more::view_font(self.font as usize);
        FontId::new((f.size * self.zoom.max(25) as f32 / 100.0).clamp(4.0, 96.0), f.family)
    }

    fn ticked(&self, a: Act) -> bool {
        match a {
            Act::Mode(m) => self.mode == m,
            Act::Font(f) => self.font == f,
            Act::Wrap => self.wrap,
            Act::Caret => self.caret,
            Act::Fit => self.fit,
            Act::FitBig => self.fit_big,
            Act::Center => self.center,
            Act::Zoom(z) => self.zoom == z,
            Act::Cp(BY_FONT) => self.cp.is_none(),
            Act::Cp(c) => self.cp == Some(c),
            _ => false,
        }
    }

    fn can(&self, a: Act) -> bool {
        match a {
            Act::Next | Act::Prev => self.list.len() > 1,
            Act::Reload => !matches!(self.list.get(self.at), Some(Src::Mem(..))),
            Act::Copy | Act::CopyHex => self.sel.0 != self.sel.1,
            Act::TurnR | Act::TurnL | Act::Mirror | Act::PicZoom(_) | Act::PicReset => self.mode == 4,
            Act::Url | Act::Download => self.url_here().is_some(),
            _ => true,
        }
    }

    fn keys(&mut self, ctx: &egui::Context, acts: &mut Vec<Act>) {
        if std::mem::take(&mut self.fresh) || ctx.egui_wants_keyboard_input() {
            return;
        }
        let (events, shift) = ctx.input(|i| (i.events.clone(), i.modifiers.shift));
        for e in events {
            let (key, m) = match e {
                egui::Event::Copy => {
                    acts.push(if shift { Act::CopyHex } else { Act::Copy });
                    continue;
                }
                egui::Event::Key { key, pressed: true, modifiers, .. } => (key, modifiers),
                _ => continue,
            };
            let ctrl = m.ctrl || m.command;
            let digit = [Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5, Key::Num6, Key::Num7]
                .iter()
                .position(|k| *k == key);
            let a = match (key, ctrl, m.shift) {
                _ if m.alt => continue,
                (Key::A, true, _) => Act::All,
                (Key::P, true, _) => Act::Print,
                (Key::F, true, _) | (Key::F7, ..) => Act::Find,
                (Key::G, true, _) => Act::Goto,
                (_, true, _) if !matches!(key, Key::Home | Key::End) => continue,
                (Key::F3, _, true) => Act::Back,
                (Key::F3, ..) => Act::Again,
                (Key::F2, ..) => Act::Reload,
                (Key::A, ..) => Act::Font(0),
                (Key::S, ..) => Act::Font(1),
                (Key::V, ..) => Act::Font(2),
                (Key::W, ..) => Act::Wrap,
                (Key::F, ..) => Act::Fit,
                (Key::N, ..) => Act::Next,
                (Key::P, ..) => Act::Prev,
                (Key::Q, ..) => Act::Close,
                (Key::R, _, true) => Act::TurnL,
                (Key::R, ..) => Act::TurnR,
                (Key::M, ..) => Act::Mirror,
                (Key::Plus | Key::Equals, ..) => Act::PicZoom(1),
                (Key::Minus, ..) => Act::PicZoom(-1),
                (Key::Num0, ..) => Act::PicReset,
                _ if digit.is_some() => Act::Mode(digit.unwrap_or(0) as u8 + 1),
                _ => {
                    self.move_key(key, m.shift);
                    continue;
                }
            };
            acts.push(a);
        }
    }

    /// The keys that move: the text cursor when it shows, else the view.
    fn move_key(&mut self, key: Key, shift: bool) {
        let (h, page) = (self.row_h.max(1.0), self.page);
        if self.caret
            && self.nrows() > 0
            && matches!(key, Key::ArrowLeft | Key::ArrowRight | Key::ArrowUp | Key::ArrowDown | Key::Home | Key::End)
        {
            self.move_caret(key, shift, h, page);
            return;
        }
        let y = self.off.y;
        let to = match key {
            Key::ArrowUp => y - h,
            Key::ArrowDown => y + h,
            Key::PageUp => y - page + h,
            Key::PageDown | Key::Space => y + page - h,
            Key::Home => 0.0,
            Key::End => self.nrows() as f32 * h,
            _ => return,
        };
        self.goto = Some(to.max(0.0));
    }

    /// The text cursor moves by `key` (the selection's end follows unless shift holds it); its row stays in view.
    fn move_caret(&mut self, key: Key, shift: bool, h: f32, page: f32) {
        let head = self.sel.1.min(self.len());
        let row = self.row_at(head);
        let col = self.col_of(row, head);
        let step = |fwd: bool| {
            if !self.texty() {
                return if fwd { (head + 1).min(self.len()) } else { head.saturating_sub(1) };
            }
            let t = &self.text;
            if fwd {
                t[head..].chars().next().map_or(head, |c| head + c.len_utf8())
            } else {
                t[..head].chars().next_back().map_or(0, |c| head - c.len_utf8())
            }
        };
        let new = match key {
            Key::ArrowLeft => step(false),
            Key::ArrowRight => step(true),
            Key::ArrowUp => self.off_of(row.saturating_sub(1), col),
            Key::ArrowDown => self.off_of((row + 1).min(self.nrows().saturating_sub(1)), col),
            Key::Home => self.span(row).0,
            _ => self.span(row).1,
        };
        self.sel = (if shift { self.sel.0 } else { new }, new);
        let y = self.row_at(new) as f32 * h;
        if y < self.off.y {
            self.goto = Some(y);
        } else if y + h > self.off.y + page {
            self.goto = Some(y + h - page);
        }
    }

    fn menu(&self, ui: &mut egui::Ui, de: bool, acts: &mut Vec<Act>) {
        egui::MenuBar::new().ui(ui, |ui| {
            let r = ui.menu_button(tr(de, "Datei", "File"), |ui| self.menu_list(ui, de, acts, &FILE)).response;
            Self::menu_item(ui, r);
            let r = ui.menu_button(tr(de, "Bearbeiten", "Edit"), |ui| self.menu_list(ui, de, acts, &EDIT)).response;
            Self::menu_item(ui, r);
            let r = ui
                .menu_button(tr(de, "Optionen", "Options"), |ui| {
                    self.menu_list(ui, de, acts, &OPTS);
                    self.menu_entry(ui, de, acts, tr(de, "Position speichern", "Save position"), "", Act::SavePos);
                })
                .response;
            Self::menu_item(ui, r);
            let r = ui.menu_button(tr(de, "Codierung", "Encoding"), |ui| self.menu_codes(ui, de, acts)).response;
            Self::menu_item(ui, r);
            let r = ui.menu_button(tr(de, "Hilfe", "Help"), |ui| Self::menu_help(ui, de)).response;
            Self::menu_item(ui, r);
            let r = ui
                .menu_button(format!("{} %", self.zoom), |ui| {
                    for z in ZOOMS {
                        self.menu_entry(ui, de, acts, &format!("{z} %"), "", Act::Zoom(z));
                    }
                })
                .response;
            Self::menu_item(ui, r);
            ui.add(egui::Label::new(egui::RichText::new(self.title.as_str()).strong()).truncate());
        });
    }

    /// Marks a menu button as a menu item for screen readers.
    fn menu_item(ui: &egui::Ui, r: egui::Response) {
        ui.ctx().accesskit_node_builder(r.id, |n| n.set_role(egui::Role::MenuItem));
    }

    /// One menu entry: a tick when it is on, greyed out when it cannot be used now; a click puts its action in `acts`.
    fn menu_entry(&self, ui: &mut egui::Ui, de: bool, acts: &mut Vec<Act>, label: &str, key: &str, a: Act) {
        let key = if de { key.to_string() } else { key.replace("Strg", "Ctrl").replace("Umschalt", "Shift") };
        let b = egui::Button::new(format!("{}{label}", if self.ticked(a) { "✔ " } else { "" })).shortcut_text(key);
        if ui.add_enabled(self.can(a), b).clicked() {
            acts.push(a);
            ui.close();
        }
    }

    /// The entries of a menu table, with its separators.
    fn menu_list(&self, ui: &mut egui::Ui, de: bool, acts: &mut Vec<Act>, items: &[Item]) {
        for (d, e, key, a) in items {
            match a {
                Act::Sep => drop(ui.separator()),
                a => self.menu_entry(ui, de, acts, tr(de, d, e), key, *a),
            }
        }
    }

    /// The code pages: the font's own, then the numbered ones, then the question for another.
    fn menu_codes(&self, ui: &mut egui::Ui, de: bool, acts: &mut Vec<Act>) {
        self.menu_entry(
            ui,
            de,
            acts,
            tr(de, "Festgelegt durch aktuelle Schrift", "Set by the current font"),
            "",
            Act::Cp(BY_FONT),
        );
        ui.separator();
        for (cp, d, e) in PAGES {
            let label = if cp > 2 { format!("{} ({cp})", tr(de, d, e)) } else { tr(de, d, e).to_string() };
            self.menu_entry(ui, de, acts, &label, "", Act::Cp(cp));
        }
        ui.separator();
        self.menu_entry(ui, de, acts, tr(de, "Nummer eingeben …", "Type a number …"), "", Act::CpAsk);
    }

    /// The short help of the keys.
    fn menu_help(ui: &mut egui::Ui, de: bool) {
        ui.label(tr(
            de,
            "1 bis 7: Ansicht\nA, S, V: Schrift\nW: Zeilenumbruch\nF: Bild einpassen\nN, P: nächste, vorige Datei\nF7: Suchen, F3: weiter, Umschalt+F3: zurück\nStrg+A: alles markieren\nStrg+C: kopieren\nEsc oder Q: schließen",
            "1 to 7: view\nA, S, V: font\nW: wrap lines\nF: fit picture\nN, P: next, previous file\nF7: find, F3: next, Shift+F3: back\nCtrl+A: select all\nCtrl+C: copy\nEsc or Q: close",
        ));
    }

    fn prompt_ui(&mut self, ui: &mut egui::Ui, de: bool, acts: &mut Vec<Act>) {
        let Some((kind, text, fresh)) = &mut self.prompt else {
            return;
        };
        let find = &mut self.find;
        let mut cancel = false;
        ui.horizontal(|ui| {
            let l = ui.label(match *kind {
                0 => tr(de, "Datei öffnen:", "Open file:"),
                1 => tr(de, "Speichern unter:", "Save as:"),
                2 => tr(de, "Suchen nach:", "Find:"),
                3 => tr(de, "Codeseite (Zahl):", "Code page (number):"),
                5 => tr(de, "Position in Prozent:", "Position in percent:"),
                _ => tr(de, "Herunterladen nach:", "Download to:"),
            });
            let te = ui
                .add(egui::TextEdit::singleline(text).desired_width(if *kind == 2 { 200.0 } else { 420.0 }))
                .labelled_by(l.id);
            if std::mem::take(fresh) {
                te.request_focus();
            }
            if *kind == 2 {
                ui.checkbox(&mut find.case, tr(de, "Groß-/Kleinschreibung", "Case sensitive"));
                ui.checkbox(&mut find.words, tr(de, "Als ganzes Wort", "As a whole word"));
                ui.checkbox(&mut find.back, tr(de, "Rückwärts", "Backwards"));
                ui.checkbox(&mut find.hex, "Hex");
                ui.checkbox(&mut find.regex, tr(de, "Regulärer Ausdruck", "Regular expression"));
            }
            if (te.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))) || ui.button("OK").clicked() {
                acts.push(Act::Ok);
            }
            cancel = ui.button(tr(de, "Abbrechen", "Cancel")).clicked();
        });
        if cancel {
            self.prompt = None;
        }
    }

    fn body(&mut self, ui: &mut egui::Ui, max_h: f32) {
        if self.mode == 4 {
            return self.picture_ui(ui, max_h);
        }
        let font = self.font_id();
        let ch = ui.painter().layout_no_wrap("0".into(), font.clone(), Color32::WHITE).size();
        let want = self.want(((ui.available_width() - 24.0) / ch.x).floor().max(10.0) as usize);
        if want != self.cols {
            // the row at the top stays the row at the top
            let row = (self.off.y / ch.y) as usize;
            let first = (row < self.nrows()).then(|| self.span(row).0);
            self.build(want);
            self.goto = self.goto.or(first.map(|o| self.row_at(o) as f32 * ch.y));
        }
        let vis = ui.visuals();
        let ink = vis.override_text_color.unwrap_or(vis.text_color());
        let hot = (vis.selection.stroke.color, vis.selection.bg_fill);
        ui.spacing_mut().item_spacing.y = 0.0;
        let source = egui::scroll_area::ScrollSource {
            drag: egui::scroll_area::DragScroll::Never,
            ..egui::scroll_area::ScrollSource::ALL
        };
        let area = egui::ScrollArea::both().max_height(max_h).auto_shrink(false).scroll_source(source);
        let area = self.scroll_to(ui, ch, area);
        let n = self.nrows();
        let caret = (self.caret && n > 0).then(|| self.row_at(self.sel.1));
        let out = area.show_rows(ui, ch.y, n + self.shows_cut() as usize, |ui, range| {
            self.draw_rows(ui, range, &font, ink, hot, caret)
        });
        let (first_pos, rect) = (out.inner, out.inner_rect);
        (self.off, self.page, self.row_h) = (out.state.clamped_offset(), rect.height(), ch.y);
        self.drag_select(ui, rect, first_pos, ch.y, &font, ink);
    }

    /// The scroll position the view takes: the place of a search hit or the one asked for, else the one it has.
    fn scroll_to(&mut self, ui: &egui::Ui, ch: egui::Vec2, mut area: egui::ScrollArea) -> egui::ScrollArea {
        if let Some(p) = self.show.take().filter(|_| self.nrows() > 0) {
            let row = self.row_at(p);
            self.goto = Some(row.saturating_sub(self.top) as f32 * ch.y);
            let x = self.col_of(row, p) as f32 * ch.x;
            if x < self.off.x || x > self.off.x + ui.available_width() - 60.0 {
                area = area.horizontal_scroll_offset((x - 60.0).max(0.0));
            }
        }
        if let Some(y) = self.goto.take() {
            area = area.vertical_scroll_offset(y);
        }
        area
    }

    /// The rows in view, drawn in the scroll area: each with its marks, and the text cursor on its row.
    /// Returns where the first row starts and the number of the first row.
    fn draw_rows(
        &self,
        ui: &mut egui::Ui,
        range: std::ops::Range<usize>,
        font: &FontId,
        ink: Color32,
        hot: (Color32, Color32),
        caret: Option<usize>,
    ) -> (egui::Pos2, usize) {
        let n = self.nrows();
        let top = ui.cursor().min;
        for i in range.clone() {
            let (text, marks) = if i < n { (self.row_text(i), self.marks(i)) } else { ("[...]".to_string(), vec![]) };
            let shown = if text.is_empty() { " " } else { text.as_str() };
            let r = ui.add(
                egui::Label::new(job(shown, &marks, font, ink, hot))
                    .selectable(false)
                    .wrap_mode(egui::TextWrapMode::Extend),
            );
            if caret == Some(i) {
                let before: String = text.chars().take(self.col_of(i, self.sel.1)).collect();
                let x = r.rect.left() + ui.painter().layout_no_wrap(before, font.clone(), ink).size().x;
                ui.painter().vline(x, r.rect.y_range(), Stroke::new(1.0, ink));
            }
        }
        (top, range.start)
    }

    /// A press or a drag over the text marks from the row under the pointer; Shift and a click keep the old start.
    fn drag_select(
        &mut self,
        ui: &egui::Ui,
        rect: Rect,
        (top, first): (egui::Pos2, usize),
        row_h: f32,
        font: &FontId,
        ink: Color32,
    ) {
        let n = self.nrows();
        let (pos, pressed, down, shift) = ui.input(|i| {
            (i.pointer.interact_pos(), i.pointer.primary_pressed(), i.pointer.primary_down(), i.modifiers.shift)
        });
        self.drag &= down;
        // the scroll bars lie over the right and lower edge
        let text_rect = Rect::from_min_max(rect.min, rect.max - vec2(12.0, 12.0));
        if let Some(p) = pos
            .filter(|p| n > 0 && ((pressed && text_rect.contains(*p) && ui.rect_contains_pointer(rect)) || self.drag))
        {
            let row = (first + ((p.y - top.y) / row_h).max(0.0) as usize).min(n - 1);
            let g = ui.painter().layout_no_wrap(self.row_text(row), font.clone(), ink);
            let off = self.off_of(row, g.cursor_from_pos(vec2(p.x - top.x, 0.0)).index.into());
            self.sel = (if pressed && !shift { off } else { self.sel.0 }, off);
            self.drag = true;
        }
    }

    /// Draws the picture: fitted or at its scale, turned and mirrored as set, dragged by the mouse, animated.
    fn picture_ui(&mut self, ui: &mut egui::Ui, max_h: f32) {
        if self.frames.is_empty() {
            return;
        }
        self.animate(ui.ctx());
        let key = (self.frame, self.turn, self.flip);
        if self.tex.is_none() || self.tex_key != key {
            let img = pic::turn(&self.frames[self.frame].img, self.turn, self.flip);
            self.tex = Some(ui.ctx().load_texture("view", img, egui::TextureOptions::LINEAR));
            self.tex_key = key;
        }
        let Some(tex) = self.tex.as_ref() else {
            return;
        };
        let (id, orig) = (tex.id(), tex.size_vec2());
        let room = vec2(ui.available_width(), max_h);
        let fit = self.fit && (!self.fit_big || orig.x > room.x || orig.y > room.y);
        let scale = if fit {
            (room.x / orig.x.max(1.0)).min(room.y / orig.y.max(1.0))
        } else {
            self.pscale.unwrap_or(self.zoom.max(25) as f32 / 100.0)
        };
        self.pshown = scale;
        let (rect, resp) = ui.allocate_exact_size(room, Sense::click_and_drag());
        if resp.dragged() {
            self.pan += resp.drag_delta();
        }
        let wheel = if resp.hovered() { ui.input(|i| i.smooth_scroll_delta.y) } else { 0.0 };
        if wheel != 0.0 {
            self.zoom_to(if wheel > 0.0 { scale * 1.1 } else { scale / 1.1 });
        }
        let size = orig * scale;
        let base = if self.center { rect.center() } else { rect.min + size / 2.0 };
        let place = Rect::from_center_size(base + self.pan, size);
        ui.painter().with_clip_rect(rect).image(
            id,
            place,
            Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
            Color32::WHITE,
        );
    }

    /// Moves an animation on to the frame due now, and asks for the next repaint when it is due.
    fn animate(&mut self, ctx: &egui::Context) {
        if self.frames.len() < 2 {
            return;
        }
        let now = Instant::now();
        let since = *self.shown_since.get_or_insert(now);
        let elapsed = now.saturating_duration_since(since).as_millis() as u64;
        let (f, into) = pic::step(&self.frames, self.frame, elapsed);
        self.frame = f;
        self.shown_since = now.checked_sub(Duration::from_millis(into)).or(Some(now));
        let left = self.frames[f].delay_ms.saturating_sub(into).max(1);
        ctx.request_repaint_after(Duration::from_millis(left));
    }
}

/// A row with its marked columns in the colours of the marking.
fn job(
    text: &str,
    marks: &[(usize, usize)],
    font: &FontId,
    ink: Color32,
    hot: (Color32, Color32),
) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    let plain = egui::TextFormat { font_id: font.clone(), color: ink, ..Default::default() };
    let marked = egui::TextFormat { font_id: font.clone(), color: hot.0, background: hot.1, ..Default::default() };
    let at = |c: usize| text.char_indices().nth(c).map_or(text.len(), |x| x.0);
    let mut from = 0;
    for (a, b) in marks {
        let (a, b) = (at(*a).max(from), at(*b).max(from));
        job.append(&text[from..a], 0.0, plain.clone());
        job.append(&text[a..b], 0.0, marked.clone());
        from = b;
    }
    job.append(&text[from..], 0.0, plain);
    job
}

// ---- the viewer's settings ----

/// The viewer's settings while they are edited.
pub struct Draft {
    tab: u8,
    vals: Vec<(&'static str, String)>,
    /// the own fonts of the ANSI, ASCII and variable-width views, as the font chooser stores them
    fonts: [String; 3],
    /// the font chooser when it is open: which font, the system's fonts, the picked one, the size
    font: Option<FontPick>,
    note: String,
}

/// The font chooser's state: the font slot, the system's fonts (name, file), the picked one and the size text.
type FontPick = (usize, Vec<(String, String)>, Option<usize>, String);

impl Draft {
    pub fn of(s: &conf::Settings) -> Draft {
        Draft {
            tab: 0,
            vals: KEYS.iter().map(|k| (k.0, val(s, k.0))).collect(),
            fonts: std::array::from_fn(|n| s.free(more::VIEW_FONTS[n]).to_string()),
            font: None,
            note: String::new(),
        }
    }

    pub fn store(&self, s: &mut conf::Settings) {
        for (k, v) in &self.vals {
            s.set_free(k, v.trim());
        }
        for (n, f) in self.fonts.iter().enumerate() {
            s.set_free(more::VIEW_FONTS[n], f);
        }
    }

    pub fn v(&mut self, k: &str) -> &mut String {
        let at = self.vals.iter().position(|x| x.0 == k).unwrap_or(0);
        &mut self.vals[at].1
    }

    fn tick(&mut self, ui: &mut egui::Ui, k: &str, label: &str) {
        let v = self.v(k);
        let mut on = *v == "1";
        if ui.checkbox(&mut on, label).changed() {
            *v = (on as u8).to_string();
        }
    }

    fn radios(&mut self, ui: &mut egui::Ui, k: &str, title: &str, items: [&str; 4]) {
        ui.group(|ui| {
            ui.label(title);
            ui.horizontal(|ui| {
                for (n, it) in items.iter().enumerate() {
                    ui.radio_value(self.v(k), n.to_string(), *it);
                }
            });
        });
    }
}

/// The font chooser that stands in for the page while it is open; the picked font and size go to the draft.
fn font_chooser(ui: &mut egui::Ui, de: bool, d: &mut Draft) {
    let Some((n, files, pick, pt)) = &mut d.font else {
        return;
    };
    if !d.note.is_empty() {
        ui.label(d.note.as_str());
    }
    let (ok, reset, cancel) = more::font_ui(ui, de, files, pick, pt);
    let size = pt.trim().replace(',', ".").parse::<f32>().ok().filter(|s| (4.0..=72.0).contains(s));
    if reset {
        d.fonts[*n].clear();
    } else if ok {
        match ((*pick).and_then(|p| files.get(p)), size) {
            (Some(f), Some(size)) => d.fonts[*n] = format!("{}\t{}\t{size}", f.1, f.0),
            _ => {
                d.note =
                    tr(de, "Eine Schrift wählen, Größe 4 bis 72 Punkt.", "Pick a font, size 4 to 72 points.").into();
                return;
            }
        }
    }
    if ok || reset || cancel {
        d.font = None;
        d.note.clear();
    }
}

/// The page "Allgemeines": the views at start, the fonts, the widths and the line of a search hit.
fn general_page(ui: &mut egui::Ui, de: bool, d: &mut Draft, not_here: &str) {
    let auto = tr(de, "Automatisch", "Automatic");
    d.radios(
        ui,
        "view.start",
        tr(de, "Ansicht zu Beginn", "View to begin with"),
        ["Text", tr(de, "Binär", "Binary"), "Hex", auto],
    );
    d.radios(
        ui,
        "view.font",
        tr(de, "Schrift zu Beginn", "Font to begin with"),
        ["ANSI", "ASCII", tr(de, "Variabel", "Variable"), auto],
    );
    ui.group(|ui| {
        ui.label(tr(de, "Schriftart", "Font"));
        font_rows(ui, de, d);
        let old = tr(de, "Bitmap-Schriften von Windows", "Bitmap fonts of Windows");
        ui.add_enabled(false, egui::Checkbox::new(&mut false, old)).on_disabled_hover_text(not_here);
    });
    ui.group(|ui| {
        ui.label(tr(de, "Zeichen in einer Zeile", "Characters in a line"));
        ui.horizontal(|ui| {
            let l = ui.label("Text:");
            ui.add(egui::TextEdit::singleline(d.v("view.w_text")).desired_width(50.0)).labelled_by(l.id);
            let l = ui.label(tr(de, "Binär:", "Binary:"));
            ui.add(egui::TextEdit::singleline(d.v("view.w_bin")).desired_width(50.0)).labelled_by(l.id);
        });
    });
    ui.horizontal(|ui| {
        let l = ui.label(tr(de, "Suchergebnis: Zeilenabstand vom oberen Rand:", "Search result: lines from the top:"));
        ui.add(egui::TextEdit::singleline(d.v("view.top")).desired_width(50.0)).labelled_by(l.id);
    });
}

/// The three font rows of the page: the font of each view, and the chooser that opens for it.
fn font_rows(ui: &mut egui::Ui, de: bool, d: &mut Draft) {
    egui::Grid::new("viewfonts").show(ui, |ui| {
        for (n, name) in ["ANSI", "ASCII", tr(de, "variabel", "variable")].iter().enumerate() {
            ui.label(*name);
            let mut plain = d.fonts[n].is_empty();
            if ui.checkbox(&mut plain, "Standard").changed() && plain {
                d.fonts[n].clear();
            }
            let mut f = d.fonts[n].split('\t');
            let shown = match (f.next(), f.next(), f.next()) {
                (Some(_), Some(name), Some(pt)) => format!("{name}, {pt}"),
                _ => String::new(),
            };
            ui.label(shown);
            if ui.button("...").on_hover_text(tr(de, "Schrift wählen", "Pick a font")).clicked() {
                let files = more::font_files();
                let now = d.fonts[n].split('\t').next().unwrap_or("").to_string();
                let pick = files.iter().position(|x| x.1 == now);
                let pt = d.fonts[n].split('\t').nth(2).unwrap_or("9").to_string();
                d.font = Some((n, files, pick, pt));
            }
            ui.end_row();
        }
    });
}

/// The page "Multimedia": pictures, media and RTF, the viewers by file type and the links of HTML.
fn media_page(ui: &mut egui::Ui, de: bool, d: &mut Draft, not_here: &str) {
    d.tick(ui, "view.pics", tr(de, "Bilder beim Aufstarten als Grafik laden", "Load pictures as graphics at start"));
    d.tick(
        ui,
        "view.media",
        tr(
            de,
            "Multimedia (AVI,WAV,...) dem Programm des Systems geben",
            "Multimedia (AVI,WAV,...) goes to the system's program",
        ),
    );
    d.tick(ui, "view.rtf", tr(de, "RTF als Text ohne Steuerzeichen", "RTF as text without control words"));
    d.tick(
        ui,
        "view.ext_on",
        tr(de, "Benutze Irfanview/Xnview für andere Grafiken:", "Use Irfanview/Xnview for other graphics:"),
    );
    ui.add(egui::TextEdit::singleline(d.v("view.ext")).desired_width(f32::INFINITY).hint_text("i_view32.exe"));
    d.tick(ui, "view.html", tr(de, "HTML als lesbaren Text zeigen", "Show HTML as readable text"));
    d.tick(
        ui,
        "view.braces",
        tr(de, "Adressen von Links in { } dahinter setzen", "Put the addresses of links behind them in { }"),
    );
    let l = ui.label(tr(
        de,
        "Ansichtsmethode nach Dateityp (Endung:Nummer der Ansicht, z.B. log:1 dat:3):",
        "View by file type (ending:number of the view, e.g. log:1 dat:3):",
    ));
    ui.add(egui::TextEdit::singleline(d.v("view.types")).desired_width(f32::INFINITY)).labelled_by(l.id);
    ui.separator();
    for (a, b) in [
        ("LS-Plugins", "LS plugins"),
        ("Vorschau des Explorers", "Preview of the Explorer"),
        ("Vorschaubilder anderer Programme", "Previews by other programs"),
    ] {
        ui.add_enabled(false, egui::Checkbox::new(&mut false, tr(de, a, b))).on_disabled_hover_text(not_here);
    }
    ui.weak(not_here);
}

/// The page "Wiedergabe": the media playback is left to the system.
fn playback_page(ui: &mut egui::Ui, de: bool) {
    ui.label(tr(de, "Ton und Video im Betrachter", "Sound and video in the viewer"));
    for (a, b) in [
        ("Mit den Filtern des Systems", "With the filters of the system"),
        ("Mit LAV oder ffdshow", "With LAV or ffdshow"),
        ("Benutzerdefiniert", "User-defined"),
        ("Mit Video für Windows", "With Video for Windows"),
    ] {
        ui.add_enabled(false, egui::RadioButton::new(false, tr(de, a, b)));
    }
    ui.weak(tr(
        de,
        "Twin Panel spielt Filme und Klänge nicht selbst ab: das Programm des Systems übernimmt sie (Seite Multimedia).",
        "Twin Panel does not play films and sounds itself: the system's program takes them (page Multimedia).",
    ));
}

/// The OK and Cancel buttons: Some(true) for OK, Some(false) for Cancel, None while neither is pressed.
fn ok_cancel(ui: &mut egui::Ui, de: bool) -> Option<bool> {
    let mut done = None;
    ui.horizontal(|ui| {
        if ui.button("OK").clicked() {
            done = Some(true);
        }
        if ui.button(tr(de, "Abbrechen", "Cancel")).clicked() {
            done = Some(false);
        }
    });
    done
}

/// The viewer's settings: three pages. Some(true) = OK, Some(false) = cancel.
pub fn conf_ui(ui: &mut egui::Ui, de: bool, d: &mut Draft) -> Option<bool> {
    if d.font.is_some() {
        font_chooser(ui, de, d);
        return None;
    }
    let not_here = tr(de, "Gibt es in Twin Panel nicht.", "Does not exist in Twin Panel.");
    ui.strong(tr(de, "Betrachter konfigurieren", "Configure viewer"));
    ui.horizontal(|ui| {
        for (n, (a, b)) in
            [("Allgemeines", "General"), ("Multimedia", "Multimedia"), ("Wiedergabe", "Playback")].iter().enumerate()
        {
            ui.selectable_value(&mut d.tab, n as u8, tr(de, a, b));
        }
    });
    ui.separator();
    match d.tab {
        0 => general_page(ui, de, d, not_here),
        1 => media_page(ui, de, d, not_here),
        _ => playback_page(ui, de),
    }
    ui.separator();
    ok_cancel(ui, de)
}

impl App {
    /// Shows bytes that are in no file.
    pub fn view_mem(&mut self, title: String, b: Vec<u8>, cut: bool) {
        match Viewer::open(&self.set, vec![Src::Mem(title, b, cut)], 0) {
            Ok(v) => self.dlg = Dlg::View(Box::new(v)),
            Err(e) => self.error(e),
        }
    }

    /// The viewer's window. False = it closes.
    pub fn viewer_ui(&mut self, ctx: &egui::Context, v: &mut Viewer) -> bool {
        let de = self.de;
        let size = ctx.content_rect().size();
        if v.conf.is_some() {
            self.settings_modal(ctx, v);
            return true;
        }
        fetch_done(v, de);
        // the file may have grown or shrunk since it was read; a search of it runs on
        v.bytes.refresh();
        v.scan_poll(de);
        if v.scan.is_some() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        let mut acts = vec![];
        v.keys(ctx, &mut acts);
        let r = egui::Modal::new(egui::Id::unique("view")).show(ctx, |ui| {
            ui.set_width(size.x * 0.85);
            v.menu(ui, de, &mut acts);
            v.prompt_ui(ui, de, &mut acts);
            // the viewer's colours of the settings: text, background, marked text and its background
            more::tinted(ui, [1, 2, 3, 4].map(more::other), |ui| v.body(ui, size.y * 0.75));
            ui.horizontal(|ui| {
                let rows = v.nrows().max(1) as f32;
                let pct = if v.mode == 4 {
                    100.0
                } else {
                    ((v.off.y + v.page) / (rows * v.row_h.max(1.0)) * 100.0).min(100.0)
                };
                ui.label(format!("{pct:.0} %"));
                ui.label(v.note.as_str());
            });
        });
        let mut keep = true;
        if r.should_close() {
            // Esc first stops a search of the whole file, then closes the line that is typed into
            if v.scan.is_some() {
                v.scan_stop();
                v.note = tr(de, "Suche abgebrochen.", "Search stopped.").into();
            } else {
                keep = v.prompt.take().is_some();
            }
        }
        for a in acts {
            keep &= self.viewer_act(ctx, v, a);
        }
        keep
    }

    /// The settings take the viewer's place while they are open; OK stores them, Cancel and Esc close them.
    fn settings_modal(&mut self, ctx: &egui::Context, v: &mut Viewer) {
        let de = self.de;
        let Some(d) = &mut v.conf else {
            return;
        };
        let mut done = None;
        let r = egui::Modal::new(egui::Id::unique("viewconf")).show(ctx, |ui| {
            ui.set_width(560.0);
            done = conf_ui(ui, de, d);
        });
        if done == Some(true) {
            d.store(&mut self.set);
            self.opts_changed();
            self.save_conf();
            v.adopt(&self.set);
        }
        if done.is_some() || r.should_close() {
            v.conf = None;
        }
    }

    pub fn viewer_act(&mut self, ctx: &egui::Context, v: &mut Viewer, a: Act) -> bool {
        let de = self.de;
        let base = self.panels[self.active].dir.clone();
        let here = |v: &Viewer| match v.list.get(v.at) {
            Some(Src::File(p)) => p.display().to_string(),
            _ => base.join(&v.title).display().to_string(),
        };
        match a {
            Act::Close => return false,
            Act::Open => v.ask(0, here(v)),
            Act::SaveAs => v.ask(1, here(v)),
            Act::Find => v.ask(2, v.find.text.clone()),
            Act::CpAsk => v.ask(3, String::new()),
            Act::Download => ask_download(v, &base),
            Act::Next | Act::Prev => v.step(a == Act::Next),
            Act::Reload => v.note = told(v.load(), ""),
            Act::Print => {
                v.note = told(
                    v.on_disk().and_then(|p| fsops::print(&p)),
                    tr(de, "An den Drucker gegeben.", "Sent to the printer."),
                )
            }
            Act::Copy | Act::CopyHex => ctx.copy_text(v.selected(a == Act::CopyHex)),
            Act::All => v.sel = (0, v.len()),
            Act::Again | Act::Back if v.find.text.is_empty() => v.ask(2, String::new()),
            Act::Again | Act::Back => v.search((a == Act::Back) != v.find.back, de),
            Act::Url => ctx.copy_text(v.url_here().unwrap_or_default()),
            Act::Urls => ctx.copy_text(v.all_urls().join("\n")),
            Act::Mode(m) => {
                if !v.set_mode(m) {
                    v.note = tr(
                        de,
                        "Diese Datei ist kein Bild, das Twin Panel zeigen kann.",
                        "This file is not a picture Twin Panel can show.",
                    )
                    .into();
                }
            }
            Act::Font(f) => {
                (v.font, v.cp) = (f, None);
                v.set_mode(v.mode);
            }
            Act::Cp(c) => {
                v.cp = (c != BY_FONT).then_some(c);
                v.set_mode(if v.mode == 4 { 1 } else { v.mode });
            }
            Act::Wrap => (v.wrap, v.cols) = (!v.wrap, 0),
            Act::Goto => v.ask(5, String::new()),
            Act::TurnR | Act::TurnL if v.mode == 4 => v.turn_by(if a == Act::TurnR { 1 } else { 3 }),
            Act::Mirror if v.mode == 4 => v.flip = !v.flip,
            Act::PicZoom(d) if v.mode == 4 => {
                let base = if v.fit { v.pshown } else { v.pscale.unwrap_or(v.zoom as f32 / 100.0) };
                v.zoom_to(if d > 0 { base * 1.25 } else { base / 1.25 });
            }
            Act::PicReset if v.mode == 4 => v.zoom_to(1.0),
            Act::TurnR | Act::TurnL | Act::Mirror | Act::PicZoom(_) | Act::PicReset => {}
            Act::Caret => v.caret = !v.caret,
            Act::Fit => v.fit = !v.fit,
            Act::FitBig => v.fit_big = !v.fit_big,
            Act::Center => v.center = !v.center,
            Act::Zoom(z) => v.zoom = z,
            Act::Conf => v.conf = Some(Draft::of(&self.set)),
            Act::SavePos => {
                // the viewer has no window of its own to place: what is kept is how it shows things
                for (k, on) in [
                    ("view.wrap", v.wrap),
                    ("view.fit", v.fit),
                    ("view.fit_big", v.fit_big),
                    ("view.center", v.center),
                    ("view.caret", v.caret),
                ] {
                    self.set.set_free(k, if on { "1" } else { "0" });
                }
                self.save_conf();
                v.note = tr(de, "Gespeichert.", "Saved.").into();
            }
            Act::Ok => prompt_ok(v, &base, de),
            Act::Sep => {}
        }
        true
    }
}

/// Reports a download that has ended, if one is running.
fn fetch_done(v: &mut Viewer, de: bool) {
    // ponytail: a download still running when the viewer closes runs on by itself and is not reported
    if let Some(Ok(Some(st))) = v.fetch.as_mut().map(|c| c.try_wait()) {
        v.fetch = None;
        v.note = if st.success() {
            tr(de, "Heruntergeladen.", "Downloaded.")
        } else {
            tr(de, "Das Herunterladen ist gescheitert.", "The download failed.")
        }
        .into();
    }
}

/// The result of a finished operation as the note shows it: the error, or the text for success.
fn told(r: io::Result<()>, ok: &str) -> String {
    r.map_or_else(|e| e.to_string(), |_| ok.to_string())
}

/// The address under the marking is offered as a download, named after its last part, in the base folder.
fn ask_download(v: &mut Viewer, base: &Path) {
    if let Some(u) = v.url_here() {
        let last = u.rsplit('/').find(|s| !s.is_empty()).unwrap_or("").split(['?', '#']).next().unwrap_or("");
        // the address names the file; nothing of it may lead out of the folder
        let name: String =
            last.chars().map(|c| if c.is_alphanumeric() || "._-".contains(c) { c } else { '_' }).collect();
        let name = name.trim_start_matches('.');
        v.url = u;
        v.ask(4, base.join(if name.is_empty() { "download" } else { name }).display().to_string());
    }
}

/// The line that was typed in is used: a file to open or save, a search, a code page, or a download.
fn prompt_ok(v: &mut Viewer, base: &Path, de: bool) {
    let Some((kind, text, _)) = v.prompt.take() else {
        return;
    };
    let text = text.trim().to_string();
    let path = base.join(&text);
    let exists = tr(
        de,
        "Die Datei gibt es schon. Noch einmal OK überschreibt sie.",
        "The file exists. OK once more overwrites it.",
    );
    v.note = match kind {
        _ if text.is_empty() => String::new(),
        0 => {
            let old = (std::mem::replace(&mut v.list, vec![Src::File(path)]), std::mem::take(&mut v.at));
            match v.load() {
                Ok(()) => String::new(),
                Err(e) => {
                    (v.list, v.at) = old;
                    e.to_string()
                }
            }
        }
        1 | 4 if path.exists() && v.sure.as_ref() != Some(&path) => {
            (v.sure, v.prompt) = (Some(path), Some((kind, text, false)));
            exists.into()
        }
        1 => told(v.save(&path), tr(de, "Gespeichert.", "Saved.")),
        2 => {
            v.find.text = text;
            if v.find.hex && v.texty() {
                v.set_mode(3);
            }
            v.search(v.find.back, de);
            return;
        }
        5 => match text.trim().trim_end_matches('%').trim().replace(',', ".").parse::<f64>() {
            Ok(p) if (0.0..=100.0).contains(&p) => {
                v.jump(p);
                String::new()
            }
            _ => tr(de, "Eine Zahl von 0 bis 100 eingeben.", "Type a number from 0 to 100.").into(),
        },
        3 => match text.parse::<u32>().ok().filter(|n| sys::decode(*n, b"a").is_some()) {
            Some(n) => {
                v.cp = Some(n);
                v.set_mode(1);
                String::new()
            }
            None => {
                tr(de, "Diese Codeseite kennt das System nicht.", "The system does not know this code page.").into()
            }
        },
        // only addresses that begin with http://, https:// or ftp:// get here, so none can pass for an option
        _ => match sys::quiet(std::process::Command::new("curl").args(["-L", "-s", "-f", "-o"]).arg(&path).arg(&v.url))
            .spawn()
        {
            Ok(child) => {
                v.fetch = Some(child);
                tr(de, "Lädt herunter...", "Downloading...").into()
            }
            Err(_) => {
                tr(de, "Zum Herunterladen fehlt das Programm curl.", "Downloading needs the program curl.").into()
            }
        },
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_wrap_at_words_and_tabs() {
        let t = "ab cd ef\nlongwordhere z";
        let rows: Vec<&str> = text_rows(t, 6).iter().map(|r| &t[r.0..r.1]).collect();
        assert_eq!(rows, ["ab cd ", "ef", "longwo", "rdhere", " z"]);
        assert_eq!(text_rows("\tx\r\n", 80), [(0, 2)]);
        assert_eq!(expand("a\tb\0"), "a       b ");
        assert_eq!(text_rows("x\n\ny", 80), [(0, 1), (2, 2), (3, 4)]);
        // a line without an end ends up in rows, not in one
        assert_eq!(text_rows(&"x".repeat(10_000), ROW_MAX).len(), 3);
    }

    #[test]
    fn html_and_rtf_become_text() {
        let h = "<html><head><title>T</title><style>p{}</style></head><body><!-- no --><p>Gr&uuml;&#223;e &amp;\n  <a href=\"http://x.test/a\">hier</a></p><script>var a='<b>';</script>Ende<br>neu</body>";
        assert_eq!(
            html_text(h, true),
            ("T\nGrüße & hier {http://x.test/a}\nEnde\nneu".to_string(), vec!["http://x.test/a".to_string()])
        );
        assert_eq!(html_text(h, false).0, "T\nGrüße & hier\nEnde\nneu");
        let r = "{\\rtf1\\ansi{\\fonttbl{\\f0 Arial;}}\\f0\\fs20 Gr\\'fc\\u223?e \\{x\\}\\par zwei{\\*\\gone y}}";
        assert_eq!(rtf_text(r), "Grüße {x}\nzwei");
        // broken input ends, whatever it is
        rtf_text("a\\'zé\\u12");
        assert_eq!(
            urls("see https://a.test/x) and ftp://b.test or http://c"),
            ["https://a.test/x", "ftp://b.test", "http://c"]
        );
    }

    #[test]
    fn big_file_pages_and_searches_in_background() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("big.bin");
        let n = VIEW_MAX as usize + 40;
        let mut data = vec![b'.'; n];
        data[VIEW_MAX as usize + 20..VIEW_MAX as usize + 26].copy_from_slice(b"NEEDLE");
        std::fs::write(&p, &data).unwrap();
        let s = conf::Settings::default();
        let mut v = Viewer::open(&s, vec![Src::File(p)], 0).unwrap();
        // the text holds the first part only; the hex view reads the rest where it is shown
        assert!(v.cut);
        v.set_mode(3);
        assert_eq!(v.nrows(), n.div_ceil(16));
        assert!(v.row_text(v.nrows() - 1).starts_with(&format!("{:08X}:", n / 16 * 16)));
        // the search runs in a thread; the hit comes in the hex view, marked
        v.find = Find { text: "NEEDLE".into(), ..Default::default() };
        v.search(false, true);
        for _ in 0..1000 {
            v.scan_poll(true);
            if v.scan.is_none() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(v.scan.is_none());
        assert_eq!((v.mode, v.sel), (3, (VIEW_MAX as usize + 20, VIEW_MAX as usize + 26)));
    }

    #[test]
    fn regex_search_and_jump() {
        let s = conf::Settings::default();
        let mut v = Viewer::open(&s, vec![Src::Mem("r.txt".into(), b"ab 12 cd 345\nx 9".to_vec(), false)], 0).unwrap();
        v.find = Find { text: r"\d+".into(), regex: true, ..Default::default() };
        let mut hits = vec![];
        for _ in 0..3 {
            v.search(false, true);
            hits.push(v.selected(false));
        }
        assert_eq!(hits, ["12", "345", "9"]);
        v.search(true, true);
        assert_eq!(v.selected(false), "345");
        v.find.text = "(".into();
        v.search(false, true);
        assert!(v.note.starts_with("Ungültiger Ausdruck:"), "{}", v.note);
        v.jump(50.0);
        assert_eq!(v.sel, (8, 8));
    }

    #[test]
    fn views_search_and_marking() {
        let s = conf::Settings::default();
        let mem = |name: &str, b: &[u8]| Viewer::open(&s, vec![Src::Mem(name.into(), b.to_vec(), false)], 0).unwrap();
        // bytes with a zero open as binary; the hex view has a row of its own
        let mut v = mem("b.dat", b"kurz\r\nLang wort0\0");
        assert_eq!((v.mode, v.lines()), (2, vec!["kurz..Lang wort0.".to_string()]));
        v.set_mode(3);
        let last = format!("00000010: {:<48} | .", "00 ");
        assert_eq!(
            v.lines(),
            ["00000000: 6B 75 72 7A 0D 0A 4C 61|6E 67 20 77 6F 72 74 30  | kurz..Lang wort0", last.as_str()]
        );
        v.find = Find { text: "4C 61".into(), hex: true, ..Default::default() };
        v.search(false, true);
        assert_eq!((v.sel, v.selected(true), v.selected(false)), ((6, 8), "4C 61".to_string(), "La".to_string()));
        assert_eq!(v.marks(0), [(28, 33), (HEX_TEXT + 6, HEX_TEXT + 8)]);
        assert_eq!((v.off_of(0, 29), v.off_of(0, HEX_TEXT + 7)), (6, 7));

        // text: found again and again, backwards, whole words, case
        let mut v = mem("t.txt", "Ein Wort, ein wort; Worte\n\tzwei Wort".as_bytes());
        assert_eq!(
            (v.mode, v.lines()),
            (1, vec!["Ein Wort, ein wort; Worte".to_string(), "        zwei Wort".to_string()])
        );
        v.find.text = "wort".into();
        let mut hits = vec![];
        for _ in 0..5 {
            v.search(false, true);
            hits.push(v.sel.0);
        }
        assert_eq!((hits, v.note.as_str()), (vec![4, 14, 20, 32, 32], "Nicht gefunden: wort"));
        v.search(true, true);
        assert_eq!(v.sel, (20, 24));
        v.find.words = true;
        v.search(true, true);
        assert_eq!(v.sel, (14, 18));
        (v.find.case, v.sel) = (true, (0, 0));
        v.find.text = "Wort".into();
        v.search(false, true);
        v.search(false, true);
        assert_eq!((v.sel, v.selected(false)), ((32, 36), "Wort".to_string()));
        // the tab is eight columns wide, and a column inside it is the tab
        assert_eq!((v.col_of(1, 27), v.off_of(1, 3), v.off_of(1, 8), v.marks(1)), (8, 26, 27, vec![(13, 17)]));

        // letters that grow and shrink in lower case and even out in total: the hit stays on the word
        let mut odd = mem("o.txt", "\u{130}\u{130}\u{212A} \u{e4}wort".as_bytes());
        odd.find.text = "WORT".into();
        odd.search(false, true);
        assert_eq!(odd.selected(false), "wort");

        // text that reads as UTF-8 is UTF-8; DOS text gets the DOS letters
        let utf = mem("u.txt", "Grüße".as_bytes());
        assert_eq!((utf.mode, utf.lines()), (7, vec!["Grüße".to_string()]));
        let dos = mem("d.txt", b"gr\x81n \x84 \xB3");
        assert_eq!((dos.font, dos.mode), (1, 1));
        assert!(dos.lines()[0].starts_with("grün ä"), "{:?}", dos.lines());
        let mut win = mem("w.txt", b"gr\xFCn");
        assert_eq!((win.font, win.lines()), (0, vec!["grün".to_string()]));
        win.cp = Some(1251);
        win.set_mode(1);
        assert_eq!(win.lines(), ["grьn"]);
        assert_eq!(mem("x.txt", b"\xFF\xFEa\0b\0").lines(), ["ab"]);
        assert_eq!(mem("p.htm", b"<p>a<b>b</b></p>").lines(), ["ab"]);
        assert!(!mem("n.txt", b"abc").set_mode(4));
        // a picture opens as a picture and still has its bytes for the hex view
        let mut png = std::io::Cursor::new(vec![]);
        image::RgbaImage::new(2, 1).write_to(&mut png, image::ImageFormat::Png).unwrap();
        let mut pic = mem("p.png", png.get_ref());
        assert_eq!((pic.mode, pic.pic_size()), (4, Some([2, 1])));
        assert!(pic.set_mode(3) && pic.lines()[0].starts_with("00000000: 89 50 4E 47"));
    }
}
