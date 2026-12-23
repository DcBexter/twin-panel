//! File properties by name: what the search rules, the attributes window and the rename tool read
//! (and, for some, set). They are built in and
//! their source is called "intern".
use super::{mech, sound, sys, tools, tr, HashMap, Path, PathBuf};
use chrono::{Datelike, Timelike};
use std::time::SystemTime;
use std::{fs, io};

/// The name of the built-in source in the lists of the windows.
pub const SOURCE: &str = "intern";

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Text,
    Num,
    Date,
    Time,
    Flag,
}
use Kind::*;

pub struct Prop {
    pub de: &'static str,
    /// also the name a saved rule is stored under
    pub en: &'static str,
    pub kind: Kind,
    /// the attributes window can change it
    pub set: bool,
}

const fn p(de: &'static str, en: &'static str, kind: Kind) -> Prop {
    Prop { de, en, kind, set: false }
}

const fn s(de: &'static str, en: &'static str, kind: Kind) -> Prop {
    Prop { de, en, kind, set: true }
}

/// Left out: decoding html characters and the two
/// properties about upper and lower case on the drive.
pub const PROPS: &[Prop] = &[
    p("Voller Name", "Full name", Text),
    p("Name", "Name", Text),
    p("Erweiterung", "Extension", Text),
    p("DOS-Name", "DOS name", Text),
    s("Kommentar", "Comment", Text),
    p("Pfad", "Path", Text),
    p("Größe", "Size", Num),
    s("Erstelldatum", "Creation date", Date),
    s("Erstellzeit", "Creation time", Time),
    s("Änderungsdatum", "Modification date", Date),
    s("Änderungszeit", "Modification time", Time),
    s("Zugriffsdatum", "Access date", Date),
    s("Zugriffszeit", "Access time", Time),
    p("Attribute", "Attributes", Num),
    p("Attributstr", "Attribute string", Text),
    p("Archiv", "Archive", Flag),
    p("Nur Lesen", "Read only", Flag),
    p("versteckt", "Hidden", Flag),
    p("System", "System", Flag),
    p("Verzeichnis", "Directory", Flag),
    s("Komprimiert", "Compressed", Flag),
    s("Verschlüsselt", "Encrypted", Flag),
    s("Löchrig (sparse)", "Sparse", Flag),
    p("Offline", "Offline", Flag),
    p("Versionstring", "Version string", Text),
    p("Versionsnr", "Version number", Text),
    p("Dateityp", "File type", Text),
    p("Zufallszahl", "Random number", Num),
    p("Pfadlänge", "Path length", Num),
    p("Partnerdatei mit anderer Endung", "Partner file with another extension", Flag),
    p("Zonen-Id", "Zone id", Num),
    p("Server-Url", "Host url", Text),
    p("Verweis-Url", "Referrer url", Text),
    p("Tag vorhanden", "Tag present", Flag),
    p("Titel", "Title", Text),
    p("Künstler", "Artist", Text),
    p("Album", "Album", Text),
    p("Veröffentlichungsjahr", "Release year", Text),
    p("Beschreibung", "Description", Text),
    p("StückNr", "Track number", Text),
    p("Genre", "Genre", Text),
    p("Besitzer", "Owner", Text),
    p("Gruppe", "Group", Text),
    p("Dauer", "Duration", Time),
];

/// A property that files on this system never have.
fn foreign(p: &Prop) -> bool {
    const WINDOWS: [&str; 12] = [
        "DOS name",
        "Archive",
        "System",
        "Compressed",
        "Encrypted",
        "Sparse",
        "Offline",
        "Version string",
        "Version number",
        "Zone id",
        "Host url",
        "Referrer url",
    ];
    if cfg!(windows) {
        ["Owner", "Group"].contains(&p.en)
    } else {
        WINDOWS.contains(&p.en) || (cfg!(target_os = "macos") && ["Owner", "Group"].contains(&p.en))
    }
}

pub fn find(en: &str) -> Option<usize> {
    PROPS.iter().position(|p| p.en == en)
}

pub fn names(de: bool, only_set: bool) -> Vec<(usize, &'static str)> {
    PROPS
        .iter()
        .enumerate()
        .filter(|(_, p)| (p.set || !only_set) && !foreign(p))
        .map(|(i, p)| (i, tr(de, p.de, p.en)))
        .collect()
}

const TEXT_DE: [&str; 10] = [
    "enthält",
    "!enthält",
    "enthält(groß/klein)",
    "!enthält(groß/klein)",
    "=",
    "!=",
    "=(groß/klein)",
    "!=(groß/klein)",
    "RegEx",
    "!RegEx",
];
const TEXT_EN: [&str; 10] =
    ["contains", "!contains", "contains(case)", "!contains(case)", "=", "!=", "=(case)", "!=(case)", "RegEx", "!RegEx"];
const ORDER: [&str; 6] = ["=", "!=", ">", "<", ">=", "<="];

/// The comparisons a property of this kind offers.
pub fn ops(kind: Kind, de: bool) -> &'static [&'static str] {
    match kind {
        Text => {
            if de {
                &TEXT_DE
            } else {
                &TEXT_EN
            }
        }
        Flag => &ORDER[..2],
        _ => &ORDER,
    }
}

/// What a file has for a property: the text shown and, for all kinds but text, a number to compare.
#[derive(Default, Clone, PartialEq, Debug)]
pub struct Val {
    pub text: String,
    pub num: i64,
}

/// What is read once and used for many files: the comments of each folder, and the names of the last folder
/// asked about. A `Cx` lives for one job, so a folder is read once per job.
#[derive(Default)]
pub struct Cx {
    notes: HashMap<PathBuf, HashMap<String, String>>,
    /// the folder and its entries: lower-case stems, each with the lower-case extensions it has
    // ponytail: only the last folder is kept, so a search over a big tree holds one listing; keep all folders if files are asked in interleaved order
    names: Option<(PathBuf, HashMap<String, Vec<String>>)>,
}

fn local(t: io::Result<SystemTime>) -> Option<chrono::DateTime<chrono::Local>> {
    t.ok().map(Into::into)
}

fn date_val(t: io::Result<SystemTime>) -> Val {
    local(t)
        .map_or_else(Val::default, |d| Val { text: d.format("%d.%m.%Y").to_string(), num: d.num_days_from_ce() as i64 })
}

fn time_val(t: io::Result<SystemTime>) -> Val {
    local(t).map_or_else(Val::default, |d| Val {
        text: d.format("%H:%M:%S").to_string(),
        num: d.num_seconds_from_midnight() as i64,
    })
}

/// The Windows attribute bits; elsewhere only read-only, hidden (a dot in front) and folder are known.
pub fn bits(path: &Path, md: &fs::Metadata) -> u32 {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        let _ = path;
        md.file_attributes()
    }
    #[cfg(not(windows))]
    {
        let dot = path.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.'));
        md.permissions().readonly() as u32 | (dot as u32) << 1 | (md.is_dir() as u32) << 4
    }
}

fn flag(on: bool) -> Val {
    Val { text: if on { "1" } else { "0" }.into(), num: on as i64 }
}

fn text(s: impl Into<String>) -> Val {
    Val { text: s.into(), num: 0 }
}

fn num(n: i64) -> Val {
    Val { text: n.to_string(), num: n }
}

/// The value of property `i` for one file.
pub fn get(i: usize, path: &Path, md: &fs::Metadata, cx: &mut Cx) -> Val {
    let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let (stem, ext) = if md.is_dir() { (name.as_str(), "") } else { mech::split_name(&name) };
    let dir = path.parent().unwrap_or(Path::new(""));
    let a = bits(path, md);
    let Some(prop) = PROPS.get(i) else {
        return Val::default();
    };
    match prop.en {
        "Full name" => text(name.as_str()),
        "Name" => text(stem),
        "Extension" => text(ext),
        "DOS name" => text(sys::short_path(path).file_name().unwrap_or_default().to_string_lossy()),
        "Comment" => text(
            cx.notes
                .entry(dir.to_path_buf())
                .or_insert_with(|| tools::notes(dir))
                .get(&name)
                .cloned()
                .unwrap_or_default(),
        ),
        "Path" => text(dir.display().to_string()),
        "Size" => num(if md.is_dir() { 0 } else { md.len() as i64 }),
        "Creation date" => date_val(md.created()),
        "Creation time" => time_val(md.created()),
        "Modification date" => date_val(md.modified()),
        "Modification time" => time_val(md.modified()),
        "Access date" => date_val(md.accessed()),
        "Access time" => time_val(md.accessed()),
        "Attributes" => num(a as i64),
        #[cfg(not(windows))]
        "Attribute string" => text(crate::fsops::mode_text(std::os::unix::fs::MetadataExt::mode(md))),
        #[cfg(all(unix, not(target_os = "macos")))]
        "Owner" => text(crate::rights::name_of(false, std::os::unix::fs::MetadataExt::uid(md))),
        #[cfg(all(unix, not(target_os = "macos")))]
        "Group" => text(crate::rights::name_of(true, std::os::unix::fs::MetadataExt::gid(md))),
        #[cfg(windows)]
        "Attribute string" => {
            let f = |bit: u32, c: char| if a & bit != 0 { c } else { '-' };
            text(
                [f(1, 'r'), f(0x20, 'a'), f(2, 'h'), f(4, 's'), f(0x800, 'c'), f(0x4000, 'e')]
                    .iter()
                    .collect::<String>(),
            )
        }
        "Archive" => flag(a & 0x20 != 0),
        "Read only" => flag(a & 1 != 0),
        "Hidden" => flag(a & 2 != 0),
        "System" => flag(a & 4 != 0),
        "Directory" => flag(md.is_dir()),
        "Compressed" => flag(a & 0x800 != 0),
        "Encrypted" => flag(a & 0x4000 != 0),
        "Sparse" => flag(a & 0x200 != 0),
        "Offline" => flag(a & 0x1000 != 0),
        "Version string" => text(version(path, md).1),
        "Version number" => text(version(path, md).0),
        "File type" => text(sys::type_name(path)),
        "Random number" => {
            use std::hash::{BuildHasher, Hasher};
            num((std::collections::hash_map::RandomState::new().build_hasher().finish() % 1_000_000) as i64)
        }
        "Path length" => num(path.display().to_string().chars().count() as i64),
        "Partner file with another extension" => flag(!md.is_dir() && partner(cx, dir, stem, ext)),
        "Zone id" => zone(path, "ZoneId").parse().map_or_else(|_| Val::default(), num),
        "Host url" => text(zone(path, "HostUrl")),
        "Referrer url" => text(zone(path, "ReferrerUrl")),
        "Tag present" => flag(tag(path, md).is_some()),
        "Duration" => {
            let secs = if md.is_dir() { None } else { sound::read(path).and_then(|s| s.secs) };
            let clock = |s: u64| format!("{:02}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60);
            secs.map_or_else(Val::default, |s| Val { text: clock(s), num: s as i64 })
        }
        en => {
            let k = ["Title", "Artist", "Album", "Release year", "Description", "Track number", "Genre"]
                .iter()
                .position(|n| *n == en);
            text(k.and_then(|k| tag(path, md).map(|t| t[k].clone())).unwrap_or_default())
        }
    }
}

/// Whether the folder `dir` holds another file with the same name and a different extension.
fn partner(cx: &mut Cx, dir: &Path, stem: &str, ext: &str) -> bool {
    if cx.names.as_ref().is_none_or(|(d, _)| d != dir) {
        cx.names = Some((dir.to_path_buf(), folder_names(dir)));
    }
    let Some((_, names)) = &cx.names else {
        return false;
    };
    let (stem, ext) = (stem.to_ascii_lowercase(), ext.to_ascii_lowercase());
    names.get(&stem).is_some_and(|exts| exts.iter().any(|e| *e != ext))
}

/// The stems and extensions of the entries of `dir`, in lower case; a folder that cannot be read has none.
fn folder_names(dir: &Path) -> HashMap<String, Vec<String>> {
    let mut names: HashMap<String, Vec<String>> = HashMap::new();
    for e in fs::read_dir(dir).into_iter().flatten().flatten() {
        let other = e.file_name().to_string_lossy().into_owned();
        let (st, ex) = mech::split_name(&other);
        names.entry(st.to_ascii_lowercase()).or_default().push(ex.to_ascii_lowercase());
    }
    names
}

fn version(path: &Path, md: &fs::Metadata) -> (String, String) {
    if md.is_dir() {
        return Default::default();
    }
    sys::version_info(path).unwrap_or_default()
}

/// One line of the mark Windows leaves on downloaded files (the stream "Zone.Identifier").
fn zone(path: &Path, key: &str) -> String {
    if !cfg!(windows) {
        return String::new();
    }
    let s = fs::read_to_string(format!("{}:Zone.Identifier", path.display())).unwrap_or_default();
    s.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix('=')).unwrap_or("").trim().to_string()
}

/// The first megabyte of a tag at the start of a file is read at most.
const TAG_MAX: u64 = 1 << 20;

/// Title, artist, album, year, description, track, genre of a sound file: of an MP3 by its ID3 tag
/// (version 2 at the start of the file, else version 1 in its last 128 bytes), else see `sound`.
fn tag(path: &Path, md: &fs::Metadata) -> Option<sound::Tag> {
    use io::Read;
    if md.is_dir() {
        return None;
    }
    if !path.extension().is_some_and(|e| e.eq_ignore_ascii_case("mp3")) {
        return sound::read(path).map(|s| s.tag).filter(|t| t.iter().any(|s| !s.is_empty()));
    }
    let mut f = fs::File::open(path).ok()?;
    let mut head = [0u8; 10];
    f.read_exact(&mut head).ok()?;
    if &head[..3] == b"ID3" {
        return id3v2(&mut f, &head);
    }
    id3v1(&mut f, md)
}

/// The frames of a version 2 tag at the start of the file.
fn id3v2(f: &mut fs::File, head: &[u8; 10]) -> Option<[String; 7]> {
    use io::Read;
    let size = head[6..10].iter().fold(0u64, |n, b| n << 7 | (*b & 0x7F) as u64).min(TAG_MAX);
    let mut b = vec![0u8; size as usize];
    f.read_exact(&mut b).ok()?;
    let mut out: [String; 7] = Default::default();
    id3v2_frames(&b, head[3], &mut out)?;
    Some(out)
}

/// Reads the frames of a version `v` tag body into the seven slots; None when a frame runs past the body.
fn id3v2_frames(b: &[u8], v: u8, out: &mut [String; 7]) -> Option<()> {
    let mut at = 0usize;
    // version 2.2 has three-letter frame names and three-byte sizes
    let (idn, hdr) = if v == 2 { (3, 6) } else { (4, 10) };
    while at + hdr <= b.len() && b[at] != 0 {
        let id = &b[at..at + idn];
        let len = match v {
            2 => b[at + 3..at + 6].iter().fold(0usize, |n, x| n << 8 | *x as usize),
            4 => b[at + 4..at + 8].iter().fold(0usize, |n, x| n << 7 | (*x & 0x7F) as usize),
            _ => b[at + 4..at + 8].iter().fold(0usize, |n, x| n << 8 | *x as usize),
        };
        let body = b.get(at + hdr..at + hdr + len)?;
        if let Some(k) = frame_slot(id) {
            out[k] = frame_text(k, body)?;
        }
        at += hdr + len;
    }
    Some(())
}

/// The slot of a frame in the seven: by its version 2.4 or 2.3 name, else its version 2.2 name.
fn frame_slot(id: &[u8]) -> Option<usize> {
    [&b"TIT2"[..], b"TPE1", b"TALB", b"TYER", b"COMM", b"TRCK", b"TCON"]
        .iter()
        .position(|n| *n == id)
        .or_else(|| [&b"TT2"[..], b"TP1", b"TAL", b"TYE", b"COM", b"TRK", b"TCO"].iter().position(|n| *n == id))
        .or((id == b"TDRC").then_some(3))
}

/// The text of a frame body in slot `k`, trimmed of its zeros and spaces.
fn frame_text(k: usize, body: &[u8]) -> Option<String> {
    // a description starts with its language and a short title of its own
    let t = if k == 4 {
        tag_text(body.first().copied()?, body.get(4..)?).rsplit('\0').next().unwrap_or("").to_string()
    } else {
        tag_text(body.first().copied()?, &body[1..])
    };
    Some(t.trim_matches('\0').trim().to_string())
}

/// The version 1 tag: the last 128 bytes of the file.
fn id3v1(f: &mut fs::File, md: &fs::Metadata) -> Option<[String; 7]> {
    use io::{Read, Seek};
    let mut out: [String; 7] = Default::default();
    if md.len() < 128 {
        return None;
    }
    let mut b = [0u8; 128];
    f.seek(io::SeekFrom::End(-128)).ok()?;
    f.read_exact(&mut b).ok()?;
    if &b[..3] != b"TAG" {
        return None;
    }
    let cut = |r: &[u8]| tools::plain_dec(r, false).trim_matches(['\0', ' ']).to_string();
    out[0] = cut(&b[3..33]);
    out[1] = cut(&b[33..63]);
    out[2] = cut(&b[63..93]);
    out[3] = cut(&b[93..97]);
    // version 1.1: a zero and the track number end the description
    let track = b[125] == 0 && b[126] != 0;
    out[4] = cut(&b[97..if track { 125 } else { 127 }]);
    if track {
        out[5] = b[126].to_string();
    }
    // ponytail: the genre is given as its number in the standard list, not by name
    out[6] = if b[127] == 255 { String::new() } else { b[127].to_string() };
    Some(out)
}

fn tag_text(enc: u8, b: &[u8]) -> String {
    let wide = |b: &[u8], f: fn([u8; 2]) -> u16| {
        String::from_utf16_lossy(&b.as_chunks::<2>().0.iter().map(|c| f([c[0], c[1]])).collect::<Vec<_>>())
    };
    match (enc, b) {
        (1, [0xFE, 0xFF, r @ ..]) | (2, r) => wide(r, u16::from_be_bytes),
        (1, [0xFF, 0xFE, r @ ..]) | (1, r) => wide(r, u16::from_le_bytes),
        (3, r) => String::from_utf8_lossy(r).into_owned(),
        (_, r) => tools::plain_dec(r, false),
    }
}

/// "dd.mm.yyyy" as the number of its day.
pub fn parse_date(s: &str) -> Option<i64> {
    chrono::NaiveDate::parse_from_str(s.trim(), "%d.%m.%Y").ok().map(|d| d.num_days_from_ce() as i64)
}

/// "hh:mm" or "hh:mm:ss" as seconds of the day.
pub fn parse_time(s: &str) -> Option<i64> {
    let s = s.trim();
    let t = chrono::NaiveTime::parse_from_str(s, "%H:%M:%S")
        .or_else(|_| chrono::NaiveTime::parse_from_str(s, "%H:%M"))
        .ok()?;
    Some(t.num_seconds_from_midnight() as i64)
}

fn truthy(s: &str) -> bool {
    matches!(s.trim().to_lowercase().as_str(), "1" | "ja" | "yes" | "true" | "x")
}

/// One condition on a property, ready to be asked for many files.
pub struct Rule {
    pub prop: usize,
    pub op: usize,
    pub want: String,
    re: Option<regex::Regex>,
    num: Option<i64>,
}

impl Rule {
    pub fn new(prop: usize, op: usize, want: &str) -> Rule {
        let kind = PROPS.get(prop).map_or(Text, |p| p.kind);
        let num = match kind {
            Text => None,
            // sizes may carry k, M or G
            Num => want.trim().parse().ok().or_else(|| tools::parse_size(want).map(|n| n as i64)),
            Date => parse_date(want),
            Time => parse_time(want),
            Flag => Some(truthy(want) as i64),
        };
        let re = (kind == Text && op >= 8).then(|| regex::Regex::new(want).ok()).flatten();
        Rule { prop, op, want: want.to_string(), re, num }
    }

    /// A rule that cannot be read (no number, a broken expression) holds for no file.
    pub fn ok(&self, path: &Path, md: &fs::Metadata, cx: &mut Cx) -> bool {
        let v = get(self.prop, path, md, cx);
        if PROPS.get(self.prop).is_some_and(|p| p.kind == Text) {
            let (low, want) = (v.text.to_lowercase(), self.want.to_lowercase());
            return match self.op {
                0 => low.contains(&want),
                1 => !low.contains(&want),
                2 => v.text.contains(&self.want),
                3 => !v.text.contains(&self.want),
                4 => low == want,
                5 => low != want,
                6 => v.text == self.want,
                7 => v.text != self.want,
                8 => self.re.as_ref().is_some_and(|r| r.is_match(&v.text)),
                _ => self.re.as_ref().is_some_and(|r| !r.is_match(&v.text)),
            };
        }
        let Some(n) = self.num else { return false };
        // a file without the value (no creation time on this drive) matches nothing
        if v.text.is_empty() {
            return false;
        }
        match self.op {
            0 => v.num == n,
            1 => v.num != n,
            2 => v.num > n,
            3 => v.num < n,
            4 => v.num >= n,
            _ => v.num <= n,
        }
    }
}

/// Changes a property of a file; only those marked `set` can be changed.
pub fn set(i: usize, path: &Path, value: &str) -> io::Result<()> {
    let bad = || io::Error::new(io::ErrorKind::InvalidInput, format!("\"{value}\"?"));
    let Some(prop) = PROPS.get(i).filter(|p| p.set) else {
        return Err(bad());
    };
    let which = match prop.en {
        "Comment" => {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            return tools::set_note(path.parent().unwrap_or(Path::new("")), &name, value);
        }
        "Compressed" => return sys::ntfs_flag(path, 0, truthy(value)),
        "Encrypted" => return sys::ntfs_flag(path, 1, truthy(value)),
        "Sparse" => return sys::ntfs_flag(path, 2, truthy(value)),
        "Creation date" | "Creation time" => 0,
        "Modification date" | "Modification time" => 1,
        _ => 2,
    };
    let md = fs::metadata(path)?;
    let old: chrono::DateTime<chrono::Local> = [md.created(), md.modified(), md.accessed()][which]
        .as_ref()
        .map_or_else(|_| chrono::Local::now(), |t| (*t).into());
    let naive = if prop.kind == Date {
        chrono::NaiveDate::parse_from_str(value.trim(), "%d.%m.%Y").map_err(|_| bad())?.and_time(old.time())
    } else {
        let secs = parse_time(value).ok_or_else(bad)?;
        old.date_naive()
            .and_time(chrono::NaiveTime::from_num_seconds_from_midnight_opt(secs as u32, 0).ok_or_else(bad)?)
    };
    let t: SystemTime = naive.and_local_timezone(chrono::Local).earliest().ok_or_else(bad)?.into();
    let times = fs::FileTimes::new();
    let times = match which {
        0 => {
            #[cfg(windows)]
            {
                use std::os::windows::fs::FileTimesExt;
                times.set_created(t)
            }
            // only Windows lets a program set the creation time
            #[cfg(not(windows))]
            return Err(io::Error::new(io::ErrorKind::Unsupported, "not available on this system"));
        }
        1 => times.set_modified(t),
        _ => times.set_accessed(t),
    };
    #[cfg(windows)]
    let f = {
        use std::os::windows::fs::OpenOptionsExt;
        // only the right to change attributes, and folders too
        fs::File::options().access_mode(0x100).custom_flags(0x0200_0000).open(path)?
    };
    #[cfg(not(windows))]
    let f = if path.is_dir() { fs::File::open(path)? } else { fs::File::options().write(true).open(path)? };
    f.set_times(times)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules_read_and_set_properties() {
        let dir = std::env::temp_dir().join(format!("twin-panel-props-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let (a, b) = (dir.join("Report.TXT"), dir.join("report.bak"));
        fs::write(&a, "12345").unwrap();
        fs::write(&b, "").unwrap();
        let md = fs::metadata(&a).unwrap();
        let mut cx = Cx::default();
        let ok = |cx: &mut Cx, en: &str, op: usize, want: &str| Rule::new(find(en).unwrap(), op, want).ok(&a, &md, cx);
        assert!(
            ok(&mut cx, "Full name", 0, "report")
                && !ok(&mut cx, "Full name", 2, "report")
                && ok(&mut cx, "Full name", 6, "Report.TXT")
        );
        assert!(
            ok(&mut cx, "Name", 4, "REPORT")
                && ok(&mut cx, "Extension", 8, "^T.T$")
                && ok(&mut cx, "Extension", 9, "^t")
        );
        assert!(ok(&mut cx, "Size", 0, "5") && ok(&mut cx, "Size", 3, "1k") && !ok(&mut cx, "Size", 2, "five"));
        assert!(ok(&mut cx, "Directory", 0, "nein") && ok(&mut cx, "Partner file with another extension", 0, "ja"));
        assert!(ok(&mut cx, "Path length", 2, "10") && !ok(&mut cx, "Tag present", 0, "1"));
        // a date and a time are set one after the other and read back
        set(find("Modification date").unwrap(), &a, "03.02.2001").unwrap();
        set(find("Modification time").unwrap(), &a, "04:05:06").unwrap();
        let md = fs::metadata(&a).unwrap();
        let v = |en: &str| get(find(en).unwrap(), &a, &md, &mut Cx::default()).text;
        assert_eq!((v("Modification date"), v("Modification time")), ("03.02.2001".into(), "04:05:06".into()));
        assert!(Rule::new(find("Modification date").unwrap(), 3, "01.01.2002").ok(&a, &md, &mut cx));
        assert!(
            set(find("Modification date").unwrap(), &a, "tomorrow").is_err()
                && set(find("Size").unwrap(), &a, "1").is_err()
        );
        set(find("Comment").unwrap(), &a, "first draft").unwrap();
        assert_eq!(get(find("Comment").unwrap(), &a, &md, &mut Cx::default()).text, "first draft");
        // an ID3 tag of version 1.1 at the end of a file
        let m = dir.join("song.mp3");
        let mut t = vec![0u8; 300];
        let mut tagb = [0u8; 128];
        tagb[..3].copy_from_slice(b"TAG");
        tagb[3..8].copy_from_slice(b"Title");
        tagb[33..37].copy_from_slice(b"Band");
        tagb[93..97].copy_from_slice(b"1999");
        tagb[126] = 7;
        tagb[127] = 17;
        t.extend_from_slice(&tagb);
        fs::write(&m, t).unwrap();
        let got = tag(&m, &fs::metadata(&m).unwrap()).unwrap();
        assert_eq!(
            (got[0].as_str(), got[1].as_str(), got[3].as_str(), got[5].as_str(), got[6].as_str()),
            ("Title", "Band", "1999", "7", "17")
        );
        // and one of version 2.3 at its start
        let mut t = b"ID3\x03\x00\x00\x00\x00\x00\x1b".to_vec();
        t.extend_from_slice(b"TIT2\x00\x00\x00\x05\x00\x00\x00Song");
        t.extend_from_slice(b"TPE1\x00\x00\x00\x02\x00\x00\x03X\x00\x00\x00\x00");
        fs::write(&m, t).unwrap();
        let got = tag(&m, &fs::metadata(&m).unwrap()).unwrap();
        assert_eq!((got[0].as_str(), got[1].as_str()), ("Song", "X"));
        // ten seconds of sound: 384 frames of 417 bytes
        fs::write(&m, [&[0xFF, 0xFB, 0x90, 0][..], &[0; 413]].concat().repeat(384)).unwrap();
        let (md, i) = (fs::metadata(&m).unwrap(), find("Duration").unwrap());
        assert_eq!(get(i, &m, &md, &mut cx), Val { text: "00:00:10".into(), num: 10 });
        assert!(Rule::new(i, 2, "0:00:09").ok(&m, &md, &mut cx) && !Rule::new(i, 2, "0:01").ok(&m, &md, &mut cx));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn partner_files_are_found_per_folder_once() {
        let dir = std::env::temp_dir().join(format!("twin-panel-partner-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        for n in ["a.txt", "A.MD", "b.txt", "c.x.y"] {
            fs::write(dir.join(n), b"").unwrap();
        }
        let mut cx = Cx::default();
        assert!(partner(&mut cx, &dir, "a", "txt"));
        assert!(partner(&mut cx, &dir, "A", "md"));
        assert!(!partner(&mut cx, &dir, "b", "txt"));
        assert!(!partner(&mut cx, &dir, "missing", "txt"));
        // the listing is kept by the job: a file added later is not seen by this job
        fs::write(dir.join("b.md"), b"").unwrap();
        assert!(!partner(&mut cx, &dir, "b", "txt"));
        let _ = fs::remove_dir_all(&dir);
    }
}
