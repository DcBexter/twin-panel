//! The built-in viewer: text, bytes, hex, pictures and HTML as text; search, marking, code pages.
use super::{
    conf, egui, fsops, more, sys, tools, tr, vec2, views, App, Color32, Dlg, FontId, Key, Path, PathBuf, Rect, Sense,
    Stroke, VIEW_MAX,
};
use page::Enc;
use std::borrow::Cow;
use std::cell::Cell;
use std::io;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};
use store::Store;

mod body;
mod find;
mod page;
mod pic;
mod quick;
mod rtf;
mod scan;
mod store;
mod win;

pub use quick::Quick;
pub use win::Wins;

/// What is shown: a file on disk, a file inside a ZIP archive (archive, name inside), or bytes from
/// elsewhere (title, bytes, whether more would have followed).
#[derive(Clone)]
pub enum Src {
    File(PathBuf),
    Zip(PathBuf, String),
    Mem(String, Vec<u8>, bool),
}

/// The viewer's own settings with their values at the start.
pub const KEYS: [(&str, &str); 19] = [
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
    // a window of its own for every file
    ("view.window", "1"),
];

pub fn val(s: &conf::Settings, k: &str) -> String {
    let v = s.free(k);
    let v = if v.is_empty() { KEYS.iter().find(|d| d.0 == k).map_or("", |d| d.1) } else { v };
    v.to_string()
}

/// A and S the letters of Windows or DOS, V their own widths, T1 to T7 the view, C1251 a code page, N no pictures.
/// ponytail: F (the whole screen) and P (a plugin) are read and do nothing; the window opens as it was left
pub const PRESET: &str = "ASVFTCNP";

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
/// The quick view takes this much of a file in an archive or on a server.
const QUICK_MAX: u64 = 1 << 20;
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
    /// bigger or smaller: the picture, or the letters
    Bigger(i8),
    Original,
    /// the next picture of the list, or the one before
    Pic(bool),
    PrintSel,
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
const FILE: [Item; 11] = [
    ("Öffnen...", "Open...", "", Act::Open),
    ("Nächste Datei", "Next file", "N", Act::Next),
    ("Vorhergehende", "Previous", "P", Act::Prev),
    ("Nächstes Bild", "Next picture", "Bild ab", Act::Pic(true)),
    ("Voriges Bild", "Previous picture", "Bild auf", Act::Pic(false)),
    ("Datei neu laden", "Reload file", "F2", Act::Reload),
    ("Speichern unter...", "Save as...", "", Act::SaveAs),
    ("Drucken...", "Print...", "Strg+P", Act::Print),
    ("Markierten Text drucken...", "Print marked text...", "", Act::PrintSel),
    SEP,
    ("Beenden", "Exit", "Esc", Act::Close),
];
const EDIT: [Item; 13] = [
    ("Zu Position springen...", "Go to position...", "Strg+G", Act::Goto),
    SEP,
    ("Als Text kopieren", "Copy as text", "Strg+C", Act::Copy),
    ("Als Hex-Zeichen kopieren", "Copy as hex characters", "Strg+Umschalt+C", Act::CopyHex),
    ("Alles markieren", "Select all", "Strg+A", Act::All),
    SEP,
    ("Suchen...", "Find...", "F7", Act::Find),
    ("Weitersuchen", "Find next", "F3", Act::Again),
    ("Rückwärts weitersuchen", "Find previous", "Umschalt+F3", Act::Back),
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
    ("Vergrößern", "Zoom in", "+", Act::Bigger(1)),
    ("Verkleinern", "Zoom out", "-", Act::Bigger(-1)),
    ("Originalgröße", "Original size", "0", Act::Original),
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
    /// the text is a regular expression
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
    bytes: Store,
    /// when the file was last looked at for changes
    looked: Option<Instant>,
    /// what was read ends before the file does (archive entries, bytes of the caller)
    cut: bool,
    /// inside a panel
    quick: bool,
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
    above: usize,
    c: Conf,
    /// the decoded text of the text views, unless it is read in parts
    text: String,
    /// the looks of an RTF text, each from its place on
    looks: Vec<(usize, rtf::Look)>,
    /// a long text is read in parts: its rows are made for the part around the view only
    paged: bool,
    /// how much of a text is read that is not read in parts
    whole: u64,
    enc: Enc,
    /// nothing comes before the rows made, nothing behind them
    ends_at: (bool, bool),
    /// the line ends of a text read in parts, counted in the background; those of one in memory
    lines: Option<page::Lines>,
    ends: u64,
    /// the line number worked out last, with its place
    line_kept: Cell<Option<(usize, Option<u64>)>>,
    /// one byte's character in the binary and hex views
    chars: Vec<char>,
    /// the rows of the text views: places in `text`, or in the file for a text read in parts
    rows: Vec<(usize, usize)>,
    /// the width the rows were made for
    cols: usize,
    /// what is marked: where the marking began and where it ends now, as places in `text` or in the file
    pub sel: (usize, usize),
    drag: bool,
    /// the picture, or the thread that decodes it
    pics: pic::Pics,
    loading: Option<pic::Loading>,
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
    /// the row at the top, and how many fit
    first: usize,
    page: usize,
    /// how far the view is moved to the right, and the widest row drawn so far
    xoff: f32,
    widest: f32,
    /// what the wheel turned and no row used yet
    scroll: f32,
    /// a place to bring into view
    show: Option<usize>,
    /// a line to type in: 0 open, 1 save as, 2 search, 3 code page, 4 download target; text; just opened
    prompt: Option<(u8, String, bool)>,
    /// the file "save as" asked about before writing over it
    sure: Option<PathBuf>,
    url: String,
    pub find: Find,
    /// what the last search looked for: its other hits are lit too
    pat: Option<find::Pat>,
    scan: Option<Scanning>,
    pub note: String,
    pub conf: Option<Draft>,
    fresh: bool,
    fetch: Option<std::process::Child>,
    /// a long file is being saved: how it went comes over this
    saving: Option<mpsc::Receiver<io::Result<()>>>,
}

/// A search of a long file, running in a thread: its answer comes over `rx`.
struct Scanning {
    rx: mpsc::Receiver<io::Result<Option<(u64, u64)>>>,
    stop: Arc<AtomicBool>,
    /// the bytes looked at so far, and how many there are to look at
    done: Arc<AtomicU64>,
    all: u64,
}

impl Drop for Scanning {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn file_name(p: &Path) -> String {
    p.file_name().map_or_else(|| p.display().to_string(), |n| n.to_string_lossy().into_owned())
}

fn ext_of(name: &str) -> String {
    Path::new(name).extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default()
}

/// A row as it is drawn: tabs as blanks, one blank for anything else that cannot be drawn.
fn expand(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    let mut col = 0;
    for ch in s.chars() {
        let n = page::width_at(ch, col);
        o.extend(std::iter::repeat_n(if ch.is_control() { ' ' } else { ch }, n));
        col += n;
    }
    o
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
        // no name is longer: a file full of & without one must not be read to its end for each
        let name = rest.bytes().take(9).position(|b| b == b';').map(|e| &rest[..e]);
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

/// A text in a file longer than this is not held in memory: its rows are made where they are shown.
const TEXT_MAX: u64 = 4 << 20;
/// HTML and RTF on a disk are read whole up to here: half a second for the window, twice that is a second to wait.
const MARKUP_MAX: u64 = 32 << 20;
/// The bytes before and after a place that rows are made for at a time.
const BACK: usize = 256 << 10;
const AHEAD: usize = 1 << 20;
/// How often an open file is looked at for changes.
const LOOK: Duration = Duration::from_secs(1);

/// The letters of a code page with one byte a letter; None for one with longer letters.
fn letters(cp: u32) -> Option<Vec<char>> {
    if matches!(cp, 932 | 936 | 949 | 950 | 1361 | 54936 | 65000..) {
        return None;
    }
    let high: Vec<u8> = (0x80..=0xFFu8).collect();
    let up: Vec<char> = match sys::decode(cp, &high) {
        Some(t) => t.chars().collect(),
        None if cp < 3 => tools::plain_dec(&high, cp == 1).chars().collect(),
        // the system refuses the whole set for one byte without a letter: each is asked for alone
        None => {
            high.iter().map(|b| sys::decode(cp, &[*b]).and_then(|t| t.chars().next()).unwrap_or('\u{fffd}')).collect()
        }
    };
    let known = up.iter().any(|c| *c != '\u{fffd}');
    (up.len() == 128 && known).then(|| (0..0x80u8).map(char::from).chain(up).collect())
}

impl Viewer {
    pub fn open(s: &conf::Settings, list: Vec<Src>, at: usize) -> io::Result<Viewer> {
        let mut v = Viewer { list, at, zoom: 100, fresh: true, ..Default::default() };
        v.adopt(s);
        v.load()?;
        Ok(v)
    }

    /// The viewer inside a panel: it takes less of an archive, and pictures always fit.
    pub fn quick(s: &conf::Settings, src: Src) -> Viewer {
        let mut v = Viewer { list: vec![src], zoom: 100, quick: true, ..Default::default() };
        v.adopt(s);
        v.note = told(v.load(), "");
        v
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
        self.above = num("view.top", 0, 100);
        (self.wrap, self.fit, self.fit_big, self.center, self.caret) =
            (on("view.wrap"), on("view.fit"), on("view.fit_big"), on("view.center"), on("view.caret"));
        if self.quick {
            (self.wrap, self.fit, self.fit_big) = (true, true, true);
        }
        self.zoom = self.zoom.max(25);
        self.cols = 0;
    }

    fn load(&mut self) -> io::Result<()> {
        let Some(src) = self.list.get(self.at) else {
            return Err(io::Error::other("nothing to show"));
        };
        let max = if self.quick { QUICK_MAX } else { VIEW_MAX };
        // a file on disk is read where it is needed; an archive entry or the caller's bytes are held
        let (title, store, cut) = match src {
            Src::File(p) => (file_name(p), Store::disk(p, max)?, false),
            Src::Zip(z, n) => {
                let mut b = fsops::read_head(z, Some(n.as_str()), max + 1)?;
                let cut = b.len() as u64 > max;
                b.truncate(max as usize);
                (n.rsplit('/').next().unwrap_or(n).to_string(), Store::Mem(b), cut)
            }
            Src::Mem(t, b, cut) => {
                let head = &b[..b.len().min(VIEW_MAX as usize)];
                (t.clone(), Store::Mem(head.to_vec()), *cut || head.len() < b.len())
            }
        };
        self.scan_stop();
        (self.bytes, self.title, self.cut, self.cp) = (store, title, cut, None);
        self.looked = Some(Instant::now());
        self.font = match self.c.font {
            3 => dosish(&self.bytes.get(0, 8000)) as u8,
            f => f,
        };
        (self.turn, self.flip) = (0, false);
        // the place in the old file means nothing in this one
        (self.sel, self.first, self.xoff, self.rows) = ((0, 0), 0, 0.0, vec![]);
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
        if pics && pic::format(b, &ext).is_some() {
            return 4;
        }
        match self.c.start {
            0 => return 1,
            1 => return 2,
            2 => return 3,
            _ => {}
        }
        match b {
            _ if self.c.html && matches!(ext.as_str(), "htm" | "html") => 5,
            [0xFF, 0xFE, ..] | [0xFE, 0xFF, ..] => 6,
            [0xEF, 0xBB, 0xBF, ..] => 7,
            _ if b.contains(&0) => 2,
            _ if !b.is_ascii() && utf8_head(b) => 7,
            _ => 1,
        }
    }

    /// The letters a command or the start line may put behind a file's viewer; see `PRESET`.
    pub fn preset(&mut self, how: &[(char, String)]) {
        for (k, v) in how {
            match k {
                'A' => (self.font, self.cp) = (0, None),
                'S' => (self.font, self.cp) = (1, None),
                'V' => self.font = 2,
                'C' => self.cp = v.parse().ok(),
                _ => {}
            }
        }
        let last = |k| how.iter().rev().find(|h| h.0 == k);
        let m = match last('N') {
            Some(_) => self.auto(false),
            None => self.mode,
        };
        let asked = last('T').and_then(|t| t.1.parse().ok());
        if !asked.is_some_and(|m| self.set_mode(m)) {
            self.set_mode(m);
        }
    }

    fn page_now(&self) -> u32 {
        self.cp.unwrap_or((self.font == 1) as u32)
    }

    fn plain(&self, b: &[u8]) -> String {
        if b.is_ascii() {
            return String::from_utf8_lossy(b).into_owned();
        }
        if matches!(self.enc, Enc::Multi(_)) {
            return self.enc.text(b).into_owned();
        }
        let cp = self.page_now();
        sys::decode(cp, b).unwrap_or_else(|| tools::plain_dec(b, cp == 1))
    }

    /// Shows the file in view `m`. False = it cannot be shown that way.
    pub fn set_mode(&mut self, m: u8) -> bool {
        // a place in the file stays the same place in every view that counts in the file's bytes
        let old = self.raw().then(|| self.span(self.first).0);
        match m {
            4 if !self.load_pic() => return false,
            1..=7 => self.mode = m,
            _ => return false,
        }
        if m != 4 {
            (self.pics, self.loading) = (pic::Pics::default(), None);
        }
        // a picture starts at its first frame, fitted, unmoved and as it is in the file
        (self.frame, self.shown_since, self.pscale, self.pan, self.tex) = (0, None, None, egui::Vec2::ZERO, None);
        self.fill();
        let place = old.filter(|_| self.raw());
        if place.is_none() {
            self.sel = (0, 0);
        }
        (self.first, self.xoff) = (0, 0.0);
        self.build(self.want(usize::MAX), place.unwrap_or(0));
        true
    }

    /// Starts to decode the file as a picture. False = it is none, or it is too big.
    fn load_pic(&mut self) -> bool {
        let head = self.bytes.get(0, 8000);
        let from = match self.bytes.path() {
            Some(p) => pic::Origin::Path(p.to_path_buf()),
            None => pic::Origin::Bytes(self.bytes.get(0, usize::MAX)),
        };
        match pic::format(&head, &ext_of(&self.title)).and_then(|f| pic::load(from, f)) {
            Some(Ok(p)) => (self.pics, self.loading) = (p, None),
            Some(Err(l)) => (self.pics, self.loading) = (pic::Pics::default(), Some(l)),
            None => return false,
        }
        true
    }

    /// Takes in the picture once its thread is done with it; one that is broken after all shows as bytes.
    fn pic_poll(&mut self, de: bool) {
        let Some(l) = &self.loading else {
            return;
        };
        match l.rx.try_recv() {
            Err(mpsc::TryRecvError::Empty) => {}
            Ok(Some(p)) => (self.pics, self.loading) = (p, None),
            _ => {
                self.set_mode(self.auto(false));
                self.note =
                    tr(de, "Das Bild ist beschädigt oder zu groß.", "The picture is damaged or too big.").into();
            }
        }
    }

    /// The letter each byte is shown as, and the encoding the text is read with.
    fn set_letters(&mut self) {
        let single = letters(self.page_now());
        self.chars = match &single {
            Some(t) => t.iter().map(|c| if c.is_control() || *c == '\u{fffd}' { '.' } else { *c }).collect(),
            None => (0..=255u8).map(|b| if (32..127).contains(&b) { b as char } else { '.' }).collect(),
        };
        self.enc = match (self.mode, single) {
            (6, _) => Enc::Utf16(self.bytes.get(0, 2) == [0xFE, 0xFF]),
            (1, Some(t)) => Enc::One(Arc::new(t)),
            (1, None) => {
                let cp = sys::page(self.page_now());
                page::Pairs::new(cp, |b| sys::decode_loose(cp, b)).map_or(Enc::Utf8, |p| Enc::Multi(Arc::new(p)))
            }
            _ => Enc::Utf8,
        };
    }

    /// Reads what the view needs: the whole text of a short file, or how a long one is to be read.
    fn fill(&mut self) {
        self.set_letters();
        let rtf = self.mode == 1
            && self.c.rtf
            && ext_of(&self.title) == "rtf"
            && self.bytes.get(0, 5).eq_ignore_ascii_case(b"{\\rtf");
        self.paged = self.read_in_parts(rtf);
        self.whole = if (rtf || self.mode == 5) && !self.quick { MARKUP_MAX } else { VIEW_MAX };
        let raw = if self.texty() && !self.paged { self.bytes.get(0, self.whole as usize) } else { vec![] };
        let b = &raw[self.enc.mark(&raw)..];
        (self.links, self.looks) = (vec![], vec![]);
        self.text = self.decode(b, rtf);
        self.ends = self.text.bytes().filter(|b| *b == b'\n').count() as u64;
        self.line_kept.take();
        self.lines = None;
        if let Some(p) = self.bytes.path().filter(|_| self.paged) {
            self.lines = Some(page::Lines::count(p, &self.enc, None));
        }
        // the hits stay lit in the new view
        self.pat = self.pat.take().and_then(|_| self.pattern(false).ok());
    }

    /// A long file is read in parts, not whole.
    fn read_in_parts(&self, rtf: bool) -> bool {
        // ponytail: RTF and HTML are read up to the limit, not in parts; so are GB18030 and UTF-7 with their longer letters
        let known = matches!(self.enc, Enc::One(_) | Enc::Multi(_)) || self.cp == Some(65001);
        let parts = self.mode >= 6 || (self.mode == 1 && !rtf && known);
        parts && self.bytes.path().is_some() && self.bytes.len() > TEXT_MAX
    }

    /// The text of `b` as the mode shows it, with the looks of RTF and the links of HTML.
    fn decode(&mut self, b: &[u8], rtf: bool) -> String {
        match self.mode {
            1 if rtf => {
                let (text, looks) = rtf::read(b);
                self.looks = looks;
                text
            }
            1 => self.plain(b),
            5 => {
                let text = if utf8_head(b) { String::from_utf8_lossy(b).into_owned() } else { self.plain(b) };
                let (text, links) = html_text(&text, self.c.braces);
                self.links = links;
                text
            }
            6 | 7 => self.enc.text(b).into_owned(),
            _ => String::new(),
        }
    }

    /// Looks at the file again now and then: it can grow, shrink or change while it is shown.
    fn follow(&mut self) {
        if self.looked.is_none_or(|t| t.elapsed() < LOOK) {
            return;
        }
        self.looked = Some(Instant::now());
        let old = self.bytes.len();
        if !self.bytes.refresh() {
            return;
        }
        let place = self.span(self.first).0;
        if self.paged {
            // ponytail: a file that got longer is taken for one that was added to; F2 counts its lines anew
            let grown = self.lines.take().filter(|_| self.bytes.len() > old);
            self.lines = self.bytes.path().map(|p| page::Lines::count(p, &self.enc, grown.as_ref()));
            self.line_kept.take();
        } else if self.texty() {
            self.fill();
        } else {
            return;
        }
        // the letters may stand elsewhere now, but the marking must not end inside of one
        let fit = |p: usize| if self.paged { p } else { self.text.floor_char_boundary(p) };
        self.sel = (fit(self.sel.0), fit(self.sel.1));
        self.build(self.cols, place);
    }

    /// Draws the picture at scale `s` from now on, instead of fitting it to the window.
    fn zoom_to(&mut self, s: f32) {
        let s = s.clamp(0.02, 32.0);
        // the drag keeps its place relative to the picture
        self.pan *= s / self.pshown.max(f32::MIN_POSITIVE);
        (self.pscale, self.fit, self.pshown) = (Some(s), false, s);
    }

    /// A line to type in is open.
    pub fn typing(&self) -> bool {
        self.prompt.is_some()
    }

    pub fn texty(&self) -> bool {
        matches!(self.mode, 1 | 5 | 6 | 7)
    }

    /// Places count in the bytes of the file, not in the text held in memory.
    fn raw(&self) -> bool {
        self.paged || matches!(self.mode, 2 | 3)
    }

    /// The row width to build for when `avail` characters fit the window.
    fn want(&self, avail: usize) -> usize {
        match (self.texty(), self.wrap) {
            (false, _) => 1,
            (true, true) => self.width[0].min(avail).max(10),
            (true, false) => ROW_MAX,
        }
    }

    /// Makes the rows for `cols` columns; the row at `place` comes to the top.
    fn build(&mut self, cols: usize, place: usize) {
        (self.cols, self.widest) = (cols, 0.0);
        // the binary and hex rows are counted from the width, not listed: a big file has millions
        self.rows = if self.texty() && !self.paged { Enc::Utf8.rows(self.text.as_bytes(), 0, cols) } else { vec![] };
        self.go(place, 0);
    }

    /// Makes the rows around `place` of a text that is read in parts. The row at the top stays there if it can.
    fn window(&mut self, place: usize) {
        let len = self.len();
        let place = place.min(len);
        let top = self.rows.get(self.first).map(|r| r.0);
        let begin = self.enc.mark(&self.bytes.get(0, 3)).min(len);
        let from = place.saturating_sub(BACK).max(begin);
        let from =
            if from > begin { self.enc.sync(from, &self.bytes.get(from as u64, self.enc.reach())) } else { from };
        let b = self.bytes.get(from as u64, place.saturating_sub(from) + AHEAD);
        let here = place.saturating_sub(from).min(b.len());
        let start = if from == begin { 0 } else { self.enc.next_line(&b[..here]) };
        self.rows = if start < here || from == begin {
            self.enc.rows(&b[start..], from + start, self.cols)
        } else {
            // ponytail: a line longer than the part before `place` breaks at `place`, not where it would from its start
            let mid = self.enc.walk(&b, here);
            let mut rows = self.enc.rows(&b[..mid], from, self.cols);
            rows.extend(self.enc.rows(&b[mid..], from + mid, self.cols));
            rows
        };
        self.ends_at = (from == begin, from + b.len() >= len);
        // the last row goes on behind what was read
        if !self.ends_at.1 && self.rows.len() > 1 {
            self.rows.pop();
        }
        self.first = self.row_at(top.unwrap_or(place));
    }

    /// Puts the row of `place` so many rows below the top.
    fn go(&mut self, place: usize, above: usize) {
        if self.paged {
            let r = self.row_at(place);
            let inside =
                self.rows.first().is_some_and(|f| f.0 <= place) && self.rows.last().is_some_and(|l| place < l.1);
            let room = (r >= above || self.ends_at.0) && (r + self.page < self.rows.len() || self.ends_at.1);
            if !inside || !room {
                self.window(place);
            }
        }
        self.first = self.row_at(place).saturating_sub(above);
        self.clamp();
    }

    /// Moves the view by `n` rows.
    fn scroll_by(&mut self, n: isize) {
        let to = |v: &Self| v.first.saturating_add_signed(n);
        if self.paged {
            let low = self.first as isize + n < 0 && !self.ends_at.0;
            let high = to(self) + self.page > self.rows.len() && !self.ends_at.1;
            if low || high {
                self.window(self.span(self.first).0);
            }
        }
        self.first = to(self);
        self.clamp();
    }

    /// The last page is full: the view does not go beyond the end.
    fn clamp(&mut self) {
        let rows = self.nrows() + self.shows_cut() as usize;
        self.first = self.first.min(rows.saturating_sub(self.page.max(1)));
    }

    /// The width of a row of the binary and hex views.
    fn chunk(&self) -> Option<usize> {
        match self.mode {
            2 => Some(self.width[1]),
            3 => Some(16),
            _ => None,
        }
    }

    /// The number of rows: all of them, or those made for this part of a long text.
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
            None => self.rows.get(i).copied().unwrap_or_default(),
        }
    }

    /// A last row "[...]" says that the file goes on behind what was read.
    fn shows_cut(&self) -> bool {
        self.cut || (self.texty() && !self.paged && self.bytes.len() > self.whole)
    }

    /// How much of a file that is not shown whole there is to see.
    fn cut_text(&self, de: bool) -> String {
        let read = self.bytes.len().min(if self.texty() && !self.paged { self.whole } else { u64::MAX });
        let size = if read >= 1 << 20 { format!("{} MB", read >> 20) } else { format!("{} KB", read >> 10) };
        format!("{} {size}", tr(de, "gekürzt, gelesen sind nur die ersten", "cut, only the beginning is read:"))
    }

    fn len(&self) -> usize {
        if self.raw() {
            self.bytes.len() as usize
        } else {
            self.text.len()
        }
    }

    /// The text between two places of a text view.
    fn piece(&self, s: usize, e: usize) -> Cow<'_, str> {
        if self.paged {
            self.enc.text(&self.bytes.get(s as u64, e.saturating_sub(s))).into_owned().into()
        } else {
            self.text[s..e].into()
        }
    }

    pub fn row_text(&self, i: usize) -> String {
        let (s, e) = self.span(i);
        if self.texty() {
            return expand(&self.piece(s, e));
        }
        let b = self.bytes.get(s as u64, e - s);
        let text: String = b.iter().map(|b| self.chars[*b as usize]).collect();
        if self.mode == 2 {
            return text;
        }
        let hex: String =
            b.iter().enumerate().map(|(n, x)| format!("{x:02X}{}", if n == 7 { '|' } else { ' ' })).collect();
        // beyond 4 GiB the offset is longer than eight digits: the row keeps its columns, the first ones are left out
        format!("{:08X}: {hex:<48} | {text}", s & 0xFFFF_FFFF)
    }

    /// The rows as text; a last "[...]" says that the file goes on.
    #[cfg(test)]
    pub fn lines(&self) -> Vec<String> {
        (0..self.nrows()).map(|i| self.row_text(i)).chain(self.shows_cut().then(|| "[...]".to_string())).collect()
    }

    #[cfg(test)]
    pub fn pic_size(&self) -> Option<[usize; 2]> {
        self.pics.frames.first().filter(|_| self.mode == 4).map(|p| p.img.size)
    }

    fn row_at(&self, place: usize) -> usize {
        match self.chunk() {
            Some(w) => (place / w).min(self.nrows().saturating_sub(1)),
            None => self.rows.partition_point(|r| r.0 <= place).saturating_sub(1),
        }
    }

    /// The letters of a row of a text view, each with its place.
    fn units(&self, row: usize) -> Vec<(usize, char)> {
        let (s, e) = self.span(row);
        if !self.paged {
            return self.text[s..e].char_indices().map(|(i, c)| (s + i, c)).collect();
        }
        let b = self.bytes.get(s as u64, e - s);
        let mut at = 0;
        let one = |c| {
            let place = s + at;
            at += self.enc.len(b.get(at..).unwrap_or_default());
            (place, c)
        };
        self.enc.text(&b).chars().map(one).collect()
    }

    /// The column of row `row` where `place` is drawn (in the hex view: in its text).
    fn col_of(&self, row: usize, place: usize) -> usize {
        let (s, e) = self.span(row);
        let place = place.clamp(s, e);
        match self.mode {
            2 => place - s,
            3 => HEX_TEXT + place - s,
            _ => {
                let before = self.units(row).into_iter().take_while(|u| u.0 < place);
                before.fold(0, |col, u| col + page::width_at(u.1, col))
            }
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
                let at = self.units(row).into_iter().find(|u| {
                    c += page::width_at(u.1, c);
                    c > col
                });
                at.map_or(e, |u| u.0)
            }
        }
    }

    /// The columns of a row that the places from `a` to `b` are drawn in; in the hex view both for digits and text.
    fn marks(&self, row: usize, (a, b): (usize, usize)) -> Vec<(usize, usize)> {
        let (s, e) = self.span(row);
        let (x, y) = (a.min(b).max(s), a.max(b).min(e));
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

    /// Where the hits of the last search are in the rows from `from` to `to`, some rows around them included.
    fn hits(&self, from: usize, to: usize) -> Vec<(usize, usize)> {
        let (from, to) = (from.saturating_sub(4), (to + 4).min(self.nrows()));
        let (Some(pat), true) = (&self.pat, to > from) else {
            return vec![];
        };
        let (s, e) = (self.span(from).0, self.span(to - 1).1);
        // more than this cannot be told apart on one screen anyway
        let max = 5000;
        match pat {
            find::Pat::Text(re) if !self.paged => {
                re.find_iter(&self.text[s..e]).take(max).map(|m| (s + m.start(), s + m.end())).collect()
            }
            find::Pat::Text(re) => {
                let b = self.bytes.get(s as u64, e - s);
                let text = self.enc.text(&b);
                let mut walk = page::Walk::new(&self.enc, &b, &text);
                re.find_iter(&text).take(max).map(|m| (s + walk.to(m.start()), s + walk.to(m.end()))).collect()
            }
            find::Pat::Bytes(re) => {
                let b = self.bytes.get(s as u64, e - s);
                re.find_iter(&b).take(max).map(|m| (s + m.start(), s + m.end())).collect()
            }
        }
    }

    /// What is marked, as text or as the hex digits of its bytes.
    // ponytail: at most as much as the limit; more has no place on the clipboard
    pub fn selected(&self, hex: bool) -> String {
        let (a, b) = (self.sel.0.min(self.sel.1), self.sel.0.max(self.sel.1).min(self.len()));
        let b = b.min(a.saturating_add(VIEW_MAX as usize));
        if a >= b {
            return String::new();
        }
        if self.texty() && !hex {
            let b = if self.paged { b } else { self.text.floor_char_boundary(b) };
            return self.piece(a, b).into_owned();
        }
        // ponytail: for a text held in memory the hex digits are those of its letters as UTF-8; the hex view gives the file's own
        let bytes = if self.raw() { self.bytes.get(a as u64, b - a) } else { self.text.as_bytes()[a..b].to_vec() };
        if hex {
            bytes.iter().map(|x| format!("{x:02X}")).collect::<Vec<_>>().join(" ")
        } else {
            bytes.iter().map(|x| self.chars[*x as usize]).collect()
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
            .or_else(|| urls(&self.piece(s, e)).into_iter().next())
            .or_else(link)
    }

    // ponytail: of a long text the addresses in its first part, up to the limit
    fn all_urls(&self) -> Vec<String> {
        let mut v = self.links.clone();
        if self.texty() {
            v.extend(urls(&self.piece(0, if self.paged { VIEW_MAX as usize } else { self.text.len() })));
        }
        v.dedup();
        v
    }

    /// The number of the line at `place` and of all lines; None while they are not counted that far.
    fn line_at(&self, place: usize) -> (Option<u64>, Option<u64>) {
        let (kept, line) = self.line_kept.get().unwrap_or_default();
        let line = if kept == place && line.is_some() {
            line
        } else if let Some(l) = &self.lines {
            l.line_of(place as u64)
        } else {
            Some(self.text.as_bytes()[..place.min(self.text.len())].iter().filter(|b| **b == b'\n').count() as u64 + 1)
        };
        self.line_kept.set(Some((place, line)));
        let all = match &self.lines {
            Some(l) => l.done().then(|| l.ends()),
            None => Some(self.ends),
        };
        // a line end at the very end of the file begins no line
        let open = |n: u64| n + !self.piece(self.len().saturating_sub(2), self.len()).ends_with('\n') as u64;
        (line, all.map(|n| open(n).max(1)))
    }

    /// The bytes or letters the search is for in this view. The error is the note that says what is wrong.
    fn pattern(&self, de: bool) -> Result<find::Pat, String> {
        let f = &self.find;
        if f.hex && !self.texty() {
            let text = tr(de, "Hex-Zeichen sind Paare aus 0-9 und A-F.", "Hex characters are pairs of 0-9 and A-F.");
            return find::pairs(&f.text).ok_or_else(|| text.into());
        }
        let pat = if self.texty() { find::text(f) } else { find::bytes(f, &self.chars) };
        pat.map_err(|e| {
            let why = e.lines().last().unwrap_or("").trim_start_matches("error: ");
            format!("{} {why}", tr(de, "Ungültiger Ausdruck:", "Invalid expression:"))
        })
    }

    /// Looks for the text of the search, from the marked hit on; `back` = towards the start.
    pub fn search(&mut self, back: bool, de: bool) {
        self.scan_stop();
        if self.find.text.is_empty() || self.mode == 4 {
            return;
        }
        let pat = match self.pattern(de) {
            Ok(p) => p,
            Err(e) => {
                self.note = e;
                return;
            }
        };
        self.pat = Some(pat.clone());
        let (a, b) = (self.sel.0.min(self.sel.1), self.sel.0.max(self.sel.1));
        let at = match back {
            true if b == 0 => self.len(),
            true => a,
            false => b,
        };
        match (&pat, self.bytes.path()) {
            (find::Pat::Text(re), _) if !self.paged => {
                let hit = if back { find::prev(re, &self.text, at) } else { find::next(re, &self.text, at) };
                self.found(hit, de);
            }
            (_, Some(p)) if self.bytes.len() > TEXT_MAX => {
                self.scan = Some(self.scan_start(p.to_path_buf(), pat, at as u64, back));
                self.note = tr(de, "Suche läuft, Esc bricht ab.", "Searching, Esc stops.").into();
            }
            _ => {
                let (stop, done) = (AtomicBool::new(false), AtomicU64::new(0));
                let len = self.bytes.len();
                let s = scan::Scan { pat: &pat, enc: &self.enc, len, part: scan::PART, stop: &stop, done: &done };
                let hit = s.find(&mut |at, n| Ok(self.bytes.get(at, n as usize)), at as u64, back).ok().flatten();
                self.found(hit.map(|(s, e)| (s as usize, e as usize)), de);
            }
        }
    }

    /// Marks the hit and brings it into view, or says that there is none.
    fn found(&mut self, hit: Option<(usize, usize)>, de: bool) {
        match hit {
            Some((s, e)) => {
                (self.sel, self.show) = ((s, e), Some(s));
                self.note.clear();
            }
            None => self.note = format!("{} {}", tr(de, "Nicht gefunden:", "Not found:"), self.find.text),
        }
    }

    /// Starts the search of a long file in a thread; `scan_poll` shows the hit when it is found.
    fn scan_start(&self, path: PathBuf, pat: find::Pat, at: u64, back: bool) -> Scanning {
        let (tx, rx) = mpsc::channel();
        let (stop, done) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicU64::new(0)));
        let (enc, len, stop2, done2) = (self.enc.clone(), self.bytes.len(), stop.clone(), done.clone());
        std::thread::spawn(move || {
            let s = scan::Scan { pat: &pat, enc: &enc, len, part: scan::PART, stop: &stop2, done: &done2 };
            let _ = tx.send(s.find(&mut |at, n| store::read_at(&path, at, n), at, back));
        });
        Scanning { rx, stop, done, all: if back { at } else { len - at.min(len) } }
    }

    /// Shows the answer of the search in a long file once it is in, or how far it has got.
    fn scan_poll(&mut self, de: bool) {
        let Some(s) = &self.scan else {
            return;
        };
        match s.rx.try_recv() {
            Err(mpsc::TryRecvError::Empty) => {
                let pct = s.done.load(Ordering::Relaxed) * 100 / s.all.max(1);
                self.note =
                    format!("{} {pct} %, {}", tr(de, "Suche:", "Search:"), tr(de, "Esc bricht ab.", "Esc stops."));
            }
            Ok(Ok(hit)) => {
                self.scan = None;
                self.found(hit.map(|(s, e)| (s as usize, e as usize)), de);
            }
            Ok(Err(e)) => (self.scan, self.note) = (None, e.to_string()),
            Err(mpsc::TryRecvError::Disconnected) => self.scan = None,
        }
    }

    /// Stops the search of a long file, if one runs. True = one did.
    fn scan_stop(&mut self) -> bool {
        self.scan.take().is_some()
    }

    /// Goes to the place typed in: per cent, ":" and a line, or "0x" and a byte. The error says what is wrong.
    fn go_typed(&mut self, text: &str, de: bool) -> Result<(), String> {
        let bad = || {
            tr(
                de,
                "Prozent (50), Zeile (:1200) oder Byte (0x1F00) eingeben.",
                "Type per cent (50), a line (:1200) or a byte (0x1F00).",
            )
            .to_string()
        };
        let at = if let Some(n) = text.strip_prefix(':') {
            let n: u64 = n.trim().parse().map_err(|_| bad())?;
            if !self.texty() || n == 0 {
                return Err(bad());
            }
            self.line_start(n).ok_or_else(|| match &self.lines {
                Some(l) if !l.done() => {
                    tr(de, "Die Zeilen werden noch gezählt.", "The lines are still being counted.").to_string()
                }
                _ => tr(de, "So viele Zeilen hat die Datei nicht.", "The file does not have so many lines.").into(),
            })?
        } else if let Some(h) = text.strip_prefix("0x").or(text.strip_prefix("0X")) {
            usize::from_str_radix(h, 16).map_err(|_| bad())?.min(self.len())
        } else {
            let pct = text.trim_end_matches('%').trim().replace(',', ".").parse::<f64>().ok();
            let pct = pct.filter(|p| (0.0..=100.0).contains(p)).ok_or_else(bad)?;
            (self.len() as f64 * pct / 100.0) as usize
        };
        let at = if self.paged {
            self.enc.sync(at, &self.bytes.get(at as u64, self.enc.reach()))
        } else if self.texty() {
            self.text.ceil_char_boundary(at)
        } else {
            at
        };
        (self.sel, self.show) = ((at, at), Some(at));
        Ok(())
    }

    /// Where line `n` begins, from 1 on. A line end at the very end of the file begins no line.
    fn line_start(&self, n: u64) -> Option<usize> {
        let at = match &self.lines {
            _ if n == 1 => return Some(0),
            Some(l) => l.start_of(n).map(|p| p as usize),
            None => self.text.match_indices('\n').nth(n as usize - 2).map(|m| m.0 + 1),
        };
        at.filter(|p| *p < self.len())
    }

    /// Turns the picture by `q` quarters clockwise.
    fn turn_by(&mut self, q: u8) {
        self.turn = (self.turn + q) % 4;
    }

    /// The next file of the list or the one before; files that cannot be read are passed over.
    /// `pics` = only pictures count.
    fn step(&mut self, next: bool, pics: bool) {
        let (n, old) = (self.list.len(), self.at);
        for k in 1..n {
            self.at = (old + if next { k } else { n - k }) % n;
            if pics && !self.list[self.at].is_pic() {
                continue;
            }
            match self.load() {
                Ok(()) => return self.note.clear(),
                Err(e) => self.note = format!("{}: {e}", self.list[self.at].name()),
            }
        }
        self.at = old;
    }

    /// Writes the whole file to `to`. A long one is written in a thread; `poll_work` tells how it went.
    fn save(&mut self, to: PathBuf, de: bool) {
        let src = self.list[self.at].clone();
        // a file written onto itself stays as it is
        let same = |p: &Path| std::fs::canonicalize(&to).is_ok_and(|t| std::fs::canonicalize(p).is_ok_and(|p| p == t));
        if matches!(&src, Src::File(p) if same(p)) {
            self.note = tr(de, "Gespeichert.", "Saved.").into();
        } else if self.bytes.len() <= TEXT_MAX && !self.cut {
            self.note = told(src.write_to(&to), tr(de, "Gespeichert.", "Saved."));
        } else {
            let (tx, rx) = mpsc::channel();
            std::thread::spawn(move || tx.send(src.write_to(&to)));
            self.saving = Some(rx);
            self.note = tr(de, "Wird gespeichert …", "Saving …").into();
        }
    }

    /// A file on disk with what is shown, for the programs that need one.
    fn on_disk(&self) -> io::Result<PathBuf> {
        match &self.list[self.at] {
            Src::File(p) => Ok(p.clone()),
            src => {
                let p = temp_file(&self.title, b"")?;
                src.write_to(&p).map(|_| p)
            }
        }
    }

    /// Takes in what works beside the window: a download, a long file being saved.
    fn poll_work(&mut self, de: bool) {
        // ponytail: work still running when the viewer closes goes on by itself and is not reported
        if let Some(Ok(Some(st))) = self.fetch.as_mut().map(|c| c.try_wait()) {
            self.fetch = None;
            self.note = match st.success() {
                true => tr(de, "Heruntergeladen.", "Downloaded.").into(),
                false => tr(de, "Das Herunterladen ist gescheitert.", "The download failed.").into(),
            };
        }
        if let Some(Ok(done)) = self.saving.as_ref().map(|rx| rx.try_recv()) {
            self.saving = None;
            self.note = told(done, tr(de, "Gespeichert.", "Saved."));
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
            // of some files only the beginning is here: written out it would pass for the whole
            Act::SaveAs | Act::Print => !matches!(self.list.get(self.at), Some(Src::Mem(_, _, true))),
            Act::Copy | Act::CopyHex | Act::PrintSel => self.sel.0 != self.sel.1,
            Act::TurnR | Act::TurnL | Act::Mirror | Act::Fit | Act::FitBig | Act::Center => self.mode == 4,
            Act::Pic(_) => self.mode == 4 && self.list.len() > 1,
            Act::Find | Act::Again | Act::Back | Act::Goto | Act::All => self.mode != 4,
            Act::Wrap => self.texty(),
            Act::Url | Act::Download => self.url_here().is_some(),
            _ => true,
        }
    }

    /// The keys of the viewer among `events`; what they ask for goes into `acts`.
    fn keys(&mut self, ctx: &egui::Context, events: &[egui::Event], acts: &mut Vec<Act>) {
        if std::mem::take(&mut self.fresh) || ctx.egui_wants_keyboard_input() {
            return;
        }
        let shift = ctx.input(|i| i.modifiers.shift);
        for e in events {
            let (key, m) = match e {
                egui::Event::Copy => {
                    acts.push(if shift { Act::CopyHex } else { Act::Copy });
                    continue;
                }
                egui::Event::Key { key, pressed: true, modifiers, .. } => (*key, *modifiers),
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
                (Key::Plus | Key::Equals, ..) => Act::Bigger(1),
                (Key::Minus, ..) => Act::Bigger(-1),
                (Key::Num0, ..) => Act::Original,
                _ if digit.is_some() => Act::Mode(digit.unwrap_or(0) as u8 + 1),
                _ => {
                    self.move_key(key, m.shift, acts);
                    continue;
                }
            };
            if self.can(a) {
                acts.push(a);
            }
        }
    }

    /// The menus: side by side when `ui` is a menu bar, one below the other in a popup.
    fn menus(&self, ui: &mut egui::Ui, de: bool, acts: &mut Vec<Act>) {
        let r = ui.menu_button(tr(de, "Datei", "File"), |ui| self.menu_list(ui, de, acts, &FILE)).response;
        Self::menu_item(ui, r);
        let r = ui.menu_button(tr(de, "Bearbeiten", "Edit"), |ui| self.menu_list(ui, de, acts, &EDIT)).response;
        Self::menu_item(ui, r);
        let r = ui
            .menu_button(tr(de, "Optionen", "Options"), |ui| {
                self.menu_list(ui, de, acts, &OPTS);
                self.menu_entry(ui, de, acts, tr(de, "Einstellungen merken", "Keep these settings"), "", Act::SavePos);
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
    }

    /// Marks a menu button as a menu item for screen readers.
    fn menu_item(ui: &egui::Ui, r: egui::Response) {
        ui.ctx().accesskit_node_builder(r.id, |n| n.set_role(egui::Role::MenuItem));
    }

    /// One menu entry: a tick when it is on, greyed out when it cannot be used now; a click puts its action in `acts`.
    fn menu_entry(&self, ui: &mut egui::Ui, de: bool, acts: &mut Vec<Act>, label: &str, key: &str, a: Act) {
        let key = if de {
            key.to_string()
        } else {
            key.replace("Strg", "Ctrl")
                .replace("Umschalt", "Shift")
                .replace("Bild auf", "Page up")
                .replace("Bild ab", "Page down")
        };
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
            "1 bis 7: Ansicht\nA, S, V: Schrift\nW: Zeilenumbruch\n+, -, 0: größer, kleiner, Originalgröße\nN, P: nächste, vorige Datei\nF7: Suchen, F3: weiter, Umschalt+F3: zurück\nStrg+G: zu Position, Zeile oder Byte springen\nStrg+A: alles markieren\nStrg+C: kopieren\nEsc oder Q: schließen\n\nBilder\nF: einpassen, R: drehen, M: spiegeln\nBild auf, Bild ab: voriges, nächstes Bild\nMausrad: Größe, Ziehen: verschieben",
            "1 to 7: view\nA, S, V: font\nW: wrap lines\n+, -, 0: bigger, smaller, original size\nN, P: next, previous file\nF7: find, F3: next, Shift+F3: back\nCtrl+G: go to a position, line or byte\nCtrl+A: select all\nCtrl+C: copy\nEsc or Q: close\n\nPictures\nF: fit, R: turn, M: mirror\nPage up, Page down: previous, next picture\nWheel: size, drag: move",
        ));
    }

    fn prompt_ui(&mut self, ui: &mut egui::Ui, de: bool, acts: &mut Vec<Act>) {
        let Some((kind, text, fresh)) = &mut self.prompt else {
            return;
        };
        let find = &mut self.find;
        let mut cancel = false;
        ui.horizontal_wrapped(|ui| {
            let l = ui.label(match *kind {
                0 => tr(de, "Datei öffnen:", "Open file:"),
                1 => tr(de, "Speichern unter:", "Save as:"),
                2 => tr(de, "Suchen nach:", "Find:"),
                3 => tr(de, "Codeseite (Zahl):", "Code page (number):"),
                5 => tr(
                    de,
                    "Prozent (50), Zeile (:1200) oder Byte (0x1F00):",
                    "Per cent (50), line (:1200) or byte (0x1F00):",
                ),
                _ => tr(de, "Herunterladen nach:", "Download to:"),
            });
            let te = ui
                .add(egui::TextEdit::singleline(text).desired_width(if matches!(*kind, 0 | 1 | 4) {
                    420.0
                } else {
                    160.0
                }))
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
            if (te.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))) || more::push(ui, "OK") {
                acts.push(Act::Ok);
            }
            cancel = more::push(ui, tr(de, "Abbrechen", "Cancel"));
        });
        if cancel {
            self.prompt = None;
        }
    }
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
    let own = tr(de, "Jede Datei in einem eigenen Fenster öffnen", "Open every file in a window of its own");
    d.tick(ui, "view.window", own);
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
    d.tick(ui, "view.rtf", tr(de, "RTF als Text mit einfacher Formatierung", "RTF as text with simple formatting"));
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
    more::buttons(ui, |ui| {
        if more::push(ui, "OK") {
            done = Some(true);
        }
        if more::push(ui, tr(de, "Abbrechen", "Cancel")) {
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
    more::title(ui, tr(de, "Betrachter konfigurieren", "Configure viewer"));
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
            Ok(v) => self.view_show(v),
            Err(e) => self.error(e),
        }
    }

    /// The settings take the viewer's place while they are open; OK stores them, Cancel and Esc close them.
    fn settings_modal(&mut self, ctx: &egui::Context, v: &mut Viewer) {
        let de = self.de;
        let Some(d) = &mut v.conf else {
            return;
        };
        let mut done = None;
        let r = more::modal(ctx, "viewconf").show(ctx, |ui| {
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
            Act::Next | Act::Prev => v.step(a == Act::Next, false),
            Act::Pic(next) => v.step(next, true),
            Act::Reload => v.note = told(v.load(), ""),
            Act::Print => {
                v.note = told(
                    v.on_disk().and_then(|p| fsops::print(&p)),
                    tr(de, "An den Drucker gegeben.", "Sent to the printer."),
                )
            }
            Act::PrintSel => {
                // the mark in front tells every program that the letters are UTF-8
                let text = format!("\u{feff}{}", v.selected(false));
                v.note = told(
                    temp_file("text.txt", text.as_bytes()).and_then(|p| fsops::print(&p)),
                    tr(de, "An den Drucker gegeben.", "Sent to the printer."),
                )
            }
            Act::Copy | Act::CopyHex => ctx.copy_text(v.selected(a == Act::CopyHex)),
            Act::All => v.sel = (0, v.len()),
            Act::Again | Act::Back if v.find.text.is_empty() => v.ask(2, String::new()),
            Act::Again | Act::Back => v.search((a == Act::Back) != v.find.back, de),
            Act::Url => ctx.copy_text(v.url_here().unwrap_or_default()),
            Act::Urls => ctx.copy_text(v.all_urls().join("\n")),
            Act::Mode(m) => mode_asked(v, m, de),
            Act::Font(f) => {
                (v.font, v.cp) = (f, None);
                v.set_mode(v.mode);
            }
            Act::Cp(c) => {
                v.cp = (c != BY_FONT).then_some(c);
                v.set_mode(if v.mode == 4 { 1 } else { v.mode });
            }
            Act::Wrap => v.wrap = !v.wrap,
            Act::Goto => v.ask(5, String::new()),
            Act::TurnR | Act::TurnL if v.mode == 4 => v.turn_by(if a == Act::TurnR { 1 } else { 3 }),
            Act::Mirror if v.mode == 4 => v.flip = !v.flip,
            Act::Bigger(d) if v.mode == 4 => v.zoom_to(v.pshown * if d > 0 { 1.25 } else { 0.8 }),
            Act::Bigger(d) => v.letters_by(d),
            Act::Original if v.mode == 4 => {
                v.zoom_to(1.0);
                v.pan = egui::Vec2::ZERO;
            }
            Act::Original => v.zoom = 100,
            Act::TurnR | Act::TurnL | Act::Mirror => {}
            Act::Caret => v.caret = !v.caret,
            Act::Fit => (v.fit, v.pscale, v.pan) = (!v.fit, None, egui::Vec2::ZERO),
            Act::FitBig => v.fit_big = !v.fit_big,
            Act::Center => v.center = !v.center,
            Act::Zoom(z) => (v.zoom, v.pscale) = (z, None),
            Act::Conf => v.conf = Some(Draft::of(&self.set)),
            Act::SavePos => self.save_view(v, de),
            Act::Ok => prompt_ok(v, &base, de),
            Act::Sep => {}
        }
        true
    }

    /// Keeps the switches of the view for the next start.
    fn save_view(&mut self, v: &mut Viewer, de: bool) {
        // the place of the window is kept when it closes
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
}

/// Switches to mode `m`; a file that cannot be shown that way is said in the note.
fn mode_asked(v: &mut Viewer, m: u8, de: bool) {
    if !v.set_mode(m) {
        v.note = tr(
            de,
            "Diese Datei ist kein Bild, das Twin Panel zeigen kann.",
            "This file is not a picture Twin Panel can show.",
        )
        .into();
    }
}

/// A new file in the temp folder that ends in `name`, with `content`. It stays there: a printer reads it later.
fn temp_file(name: &str, content: &[u8]) -> io::Result<PathBuf> {
    let end = format!("-{}", file_name(Path::new(name)));
    let mut f = tempfile::Builder::new().prefix("twin-panel-").suffix(&end).tempfile()?;
    io::Write::write_all(&mut f, content)?;
    f.keep().map(|k| k.1).map_err(|e| e.error)
}

impl Src {
    fn name(&self) -> String {
        match self {
            Src::File(p) => file_name(p),
            Src::Zip(_, n) => file_name(Path::new(n)),
            Src::Mem(t, ..) => t.clone(),
        }
    }

    /// The name is one of a picture.
    fn is_pic(&self) -> bool {
        views::PIC_EXT.contains(&ext_of(&self.name()).as_str())
    }

    /// Writes the whole content to `to`: into a new file beside it, which takes the name once it is complete.
    fn write_to(&self, to: &Path) -> io::Result<()> {
        let dir = to.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
        let mut b = tempfile::Builder::new();
        #[cfg(unix)]
        let b = b.permissions(std::os::unix::fs::PermissionsExt::from_mode(0o666));
        let mut f = b.prefix(".twin-").tempfile_in(dir)?;
        match self {
            Src::File(p) => drop(io::copy(&mut std::fs::File::open(p)?, &mut f)?),
            Src::Zip(z, n) => io::Write::write_all(&mut f, &fsops::read_head(z, Some(n.as_str()), u64::MAX)?)?,
            Src::Mem(_, b, _) => io::Write::write_all(&mut f, b)?,
        }
        f.persist(to).map(|_| ()).map_err(|e| e.error)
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
        1 => return v.save(path, de),
        2 => {
            v.find.text = text;
            // the digits stand for bytes of the file, not for letters
            if v.find.hex && v.texty() {
                v.set_mode(3);
            }
            v.search(v.find.back, de);
            return;
        }
        5 => v.go_typed(&text, de).err().unwrap_or_default(),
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
        let rows = |t: &str, w: usize| Enc::Utf8.rows(t.as_bytes(), 0, w);
        let t = "ab cd ef\nlongwordhere z";
        let shown: Vec<&str> = rows(t, 6).iter().map(|r| &t[r.0..r.1]).collect();
        assert_eq!(shown, ["ab cd ", "ef", "longwo", "rdhere", " z"]);
        assert_eq!(rows("\tx\r\n", 80), [(0, 2)]);
        assert_eq!(expand("a\tb\0"), "a       b ");
        assert_eq!(rows("x\n\ny", 80), [(0, 1), (2, 2), (3, 4)]);
        // a line without an end ends up in rows, not in one
        assert_eq!(rows(&"x".repeat(10_000), ROW_MAX).len(), 3);
    }

    #[test]
    fn html_becomes_text() {
        let h = "<html><head><title>T</title><style>p{}</style></head><body><!-- no --><p>Gr&uuml;&#223;e &amp;\n  <a href=\"http://x.test/a\">hier</a></p><script>var a='<b>';</script>Ende<br>neu</body>";
        assert_eq!(
            html_text(h, true),
            ("T\nGrüße & hier {http://x.test/a}\nEnde\nneu".to_string(), vec!["http://x.test/a".to_string()])
        );
        assert_eq!(html_text(h, false).0, "T\nGrüße & hier\nEnde\nneu");
        assert_eq!(
            urls("see https://a.test/x) and ftp://b.test or http://c"),
            ["https://a.test/x", "ftp://b.test", "http://c"]
        );
    }

    fn wait(v: &mut Viewer) {
        let t = Instant::now();
        while v.scan.is_some() || v.loading.is_some() || v.lines.as_ref().is_some_and(|l| !l.done()) {
            assert!(t.elapsed() < Duration::from_secs(60), "the work did not end");
            std::thread::sleep(Duration::from_millis(2));
            v.scan_poll(true);
            v.pic_poll(true);
        }
    }

    fn disk(name: &str, data: &[u8]) -> (tempfile::TempDir, PathBuf, Viewer) {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join(name);
        std::fs::write(&p, data).unwrap();
        let v = Viewer::open(&conf::Settings::default(), vec![Src::File(p.clone())], 0).unwrap();
        (dir, p, v)
    }

    #[test]
    fn a_long_text_scrolls_jumps_and_is_searched_to_its_end() {
        // 100,000 lines of 60 bytes: longer than what is held in memory
        let line = |n: usize| format!("{n:06} grün {}\n", if n == 90_000 { "Nadel im Heu" } else { "nichts nichts" });
        let data: String = (1..=100_000).map(line).map(|l| format!("{:<62}\n", l.trim_end())).collect();
        let (_d, p, mut v) = disk("long.txt", data.as_bytes());
        assert!(v.paged && v.bytes.len() > TEXT_MAX && v.mode == 7);
        v.page = 40;
        let top = |v: &Viewer| v.row_text(v.first)[..6].parse::<usize>().unwrap();
        // row by row over the borders of what is read at a time, down and up again
        for n in (1..60_000).step_by(39) {
            assert_eq!(top(&v), n);
            v.scroll_by(39);
        }
        let at = top(&v);
        for n in 1..500 {
            v.scroll_by(-39);
            assert_eq!(top(&v), at - 39 * n);
        }
        v.go(v.len(), 0);
        assert_eq!((top(&v), v.first + 40), (99_961, v.nrows()));
        v.go(0, 0);
        v.scroll_by(-1);
        assert_eq!(top(&v), 1);
        // lines have their numbers, and can be gone to
        wait(&mut v);
        v.go_typed(":70000", true).unwrap();
        v.go(v.sel.0, 0);
        assert_eq!((top(&v), v.line_at(v.span(v.first).0)), (70_000, (Some(70_000), Some(100_000))));
        assert!(v.go_typed(":100001", true).is_err() && v.go_typed("x", true).is_err());
        v.go_typed("50 %", true).unwrap();
        v.go(v.sel.0, 0);
        assert_eq!(top(&v), 50_001);
        // the search goes through the whole file, both ways, and finds letters beyond ASCII whatever their case
        v.sel = (0, 0);
        v.find = Find { text: "NADEL".into(), ..Default::default() };
        v.search(false, true);
        wait(&mut v);
        assert_eq!((v.selected(false).as_str(), v.show), ("Nadel", Some(v.sel.0)));
        v.go(v.sel.0, 3);
        assert_eq!(top(&v), 89_997);
        assert_eq!(v.hits(v.first, v.first + 40).len(), 1);
        v.find = Find { text: "GRÜN +Nadel$|^000007 grün".into(), regex: true, ..Default::default() };
        v.search(true, true);
        wait(&mut v);
        assert_eq!(v.selected(false), "000007 grün");
        v.find = Find { text: "gibt es nicht".into(), ..Default::default() };
        v.search(false, true);
        wait(&mut v);
        assert_eq!(v.note, "Nicht gefunden: gibt es nicht");
        v.search(false, true);
        // Esc ends the search first, then the line to type in, then the viewer
        v.ask(2, String::new());
        assert!(win::escape(&mut v, true) && v.scan.is_none() && v.typing());
        assert!(win::escape(&mut v, true) && !v.typing());
        assert!(!win::escape(&mut v, true));

        // the file grows, shrinks and goes away while it is shown
        let look = |v: &mut Viewer| {
            v.looked = Some(Instant::now().checked_sub(LOOK * 2).unwrap());
            v.follow();
            v.clamp();
        };
        v.go(v.len(), 0);
        std::fs::write(&p, data.clone() + "100001 neu\n").unwrap();
        look(&mut v);
        wait(&mut v);
        assert_eq!((v.row_text(v.nrows() - 1).as_str(), v.line_at(0).1), ("100001 neu", Some(100_001)));
        std::fs::write(&p, &data[..630]).unwrap();
        look(&mut v);
        assert_eq!((v.nrows(), top(&v)), (10, 1));
        std::fs::remove_file(&p).unwrap();
        look(&mut v);
        assert_eq!((v.nrows(), v.first, v.selected(false)), (0, 0, String::new()));
    }

    #[test]
    fn long_lines_16_bits_and_bytes_of_any_length() {
        // one line of 5 MiB: it has rows all the same, and no letter gets lost between them
        let (_d, _p, mut v) = disk("line.txt", "aé".repeat(2 << 20).as_bytes());
        v.page = 30;
        v.go(3 << 20, 0);
        for n in [-29, 29, 29, 29] {
            v.scroll_by(n);
            assert!(v.nrows() > v.first + 30);
            assert!((v.first..v.first + 30).all(|i| v.row_text(i).chars().all(|c| "aé".contains(c))));
            assert!(v.rows.windows(2).all(|r| r[0].1 == r[1].0));
        }
        let wide: Vec<u8> = std::iter::once(0xFEFFu16)
            .chain((0..200_000).flat_map(|n| format!("{n:07} ä ß\r\n").encode_utf16().collect::<Vec<_>>()))
            .flat_map(u16::to_be_bytes)
            .collect();
        let (_d, _p, mut v) = disk("wide.txt", &wide);
        assert!(v.paged && v.mode == 6);
        (v.page, v.find.text) = (30, "0150000 Ä".into());
        assert_eq!(v.row_text(0), "0000000 ä ß");
        v.search(false, true);
        wait(&mut v);
        v.go(v.sel.0, 0);
        assert_eq!((v.row_text(v.first).as_str(), v.selected(false).as_str()), ("0150000 ä ß", "0150000 ä"));
        assert_eq!(v.line_at(v.sel.0).0, Some(150_001));
        // the hex view is at the same place, and counts its rows exactly
        v.set_mode(3);
        assert_eq!(v.first, v.sel.0 / 16);
        assert_eq!(v.nrows(), wide.len().div_ceil(16));
        v.go(v.len(), 0);
        assert!(v.row_text(v.nrows() - 1).starts_with(&format!("{:08X}:", wide.len() / 16 * 16)));
        v.find = Find { text: "00 DF 00 0D 00 0A".into(), hex: true, ..Default::default() };
        v.sel = (0, 0);
        v.search(true, true);
        wait(&mut v);
        assert_eq!(v.sel, (wide.len() - 6, wide.len()));
    }

    /// Japanese in Shift-JIS, where the second byte of 表 is a backslash: read in parts like any other long text.
    #[test]
    fn a_long_text_with_letters_of_two_bytes() {
        let line = [&b"\x95\x5C\x8E\xA6 \xB1\x8D\x73"[..], b"0000000\r\n"].concat(); // 表示 ｱ行
        let mut data: Vec<u8> = line.repeat(300_000);
        for (n, l) in data.chunks_exact_mut(line.len()).enumerate() {
            l[8..15].copy_from_slice(format!("{n:07}").as_bytes());
        }
        // one line without any blank, longer than what is read before a place
        data.extend(b"\x95\x5C".repeat(1 << 20));
        let (_d, _p, mut v) = disk("jp.txt", &data);
        v.cp = Some(932);
        v.set_mode(1);
        assert!(v.paged && matches!(v.enc, Enc::Multi(_)));
        assert_eq!(v.row_text(0), "表示 ｱ行0000000");
        (v.page, v.find.text) = (30, "行0250000".into());
        v.search(false, true);
        wait(&mut v);
        v.go(v.sel.0, 0);
        assert_eq!((v.row_text(v.first).as_str(), v.selected(false).as_str()), ("表示 ｱ行0250000", "行0250000"));
        assert_eq!(v.line_at(v.sel.0).0, Some(250_001));
        v.go(data.len() - 10_001, 0);
        assert!((v.first..v.first + 5).all(|i| v.row_text(i).chars().all(|c| c == '表')));
    }

    #[test]
    fn rtf_keeps_its_looks_and_a_damaged_picture_shows_as_bytes() {
        let (_d, _p, mut v) = disk("a.rtf", b"{\\rtf1 eins {\\b zwei} drei\\par vier}");
        assert_eq!((v.mode, v.lines()), (1, vec!["eins zwei drei".to_string(), "vier".to_string()]));
        assert!(v.looks.iter().any(|l| l.0 == 5 && l.1.bold));
        v.set_mode(3);
        assert!(v.looks.is_empty());
        // the head says 2000 x 1000, the rest is missing
        let mut png = io::Cursor::new(vec![]);
        image::RgbaImage::new(2000, 1000).write_to(&mut png, image::ImageFormat::Png).unwrap();
        let (_d, _p, mut v) = disk("ok.png", png.get_ref());
        assert!(v.mode == 4 && v.loading.is_some());
        wait(&mut v);
        assert_eq!((v.mode, v.pic_size()), (4, Some([2000, 1000])));
        let (_d, _p, mut v) = disk("bad.png", &png.get_ref()[..200]);
        assert!(v.loading.is_some());
        wait(&mut v);
        assert_eq!((v.mode, v.note.as_str()), (2, "Das Bild ist beschädigt oder zu groß."));
    }

    #[test]
    fn saving_and_printing_never_write_over_a_file_unseen() {
        let (d, p, mut v) = disk("a.txt", b"eins");
        let to = d.path().join("b.txt");
        v.save(to.clone(), true);
        assert_eq!((v.note.as_str(), std::fs::read(&to).unwrap()), ("Gespeichert.", b"eins".to_vec()));
        v.save(p.clone(), true);
        assert_eq!(std::fs::read(&p).unwrap(), b"eins");
        assert_eq!(v.on_disk().unwrap(), p);
        let t = temp_file("x/../../c.txt", b"zwei").unwrap();
        assert_eq!((t.parent(), std::fs::read(&t).unwrap()), (Some(std::env::temp_dir().as_path()), b"zwei".to_vec()));
        std::fs::remove_file(t).unwrap();
        assert_eq!(std::fs::read_dir(d.path()).unwrap().count(), 2);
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
        assert!(!v.status(true).contains("gekürzt"));
        // what is not read whole says so
        let cut = Src::Mem("r.htm".into(), vec![b'a'; 3000], true);
        assert!(Viewer::open(&s, vec![cut], 0)
            .unwrap()
            .status(true)
            .ends_with("(gekürzt, gelesen sind nur die ersten 2 KB)"));
        assert_eq!(v.hits(0, 2).len(), 3);
        v.search(true, true);
        assert_eq!(v.selected(false), "345");
        v.find.text = "(".into();
        v.search(false, true);
        assert_eq!(v.note, "Ungültiger Ausdruck: unclosed group");
        v.go_typed("50", true).unwrap();
        assert_eq!(v.sel, (8, 8));
        v.go_typed(":2", true).unwrap();
        assert_eq!((v.sel, v.line_at(13)), ((13, 13), (Some(2), Some(2))));
        v.go_typed("0xA", true).unwrap();
        assert_eq!(v.sel, (10, 10));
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
        assert_eq!(v.marks(0, v.sel), [(28, 33), (HEX_TEXT + 6, HEX_TEXT + 8)]);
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
        assert_eq!((v.col_of(1, 27), v.off_of(1, 3), v.off_of(1, 8), v.marks(1, v.sel)), (8, 26, 27, vec![(13, 17)]));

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
