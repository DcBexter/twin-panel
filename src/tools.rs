//! File tools for the two-panel manager: split/join, text encodings, checksums, multi-rename, notes, compare, sync.

use crate::raw::{At, Raw};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::UNIX_EPOCH;

use crate::codec::{self, Kind};
use crate::hash::{Algo, Hasher};
use crate::{cmds, fsops, mech};

/// Set to true to cancel; functions then return `Err(Interrupted, "cancelled")`.
pub type Stop = Arc<AtomicBool>;

const BLOCK: usize = 64 * 1024;
const CAP: u64 = 256 * 1024 * 1024;
/// So many files are compared or synchronized at most.
pub const MAX_FILES: usize = 200_000;
pub const TOO_MANY: &str = "too many files, at most 200000 can be compared";

fn check(stop: &Stop) -> io::Result<()> {
    if stop.load(Ordering::Relaxed) {
        Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"))
    } else {
        Ok(())
    }
}

fn create_new(p: &Path) -> io::Result<File> {
    File::options().write(true).create_new(true).open(p).map_err(|e| {
        if e.kind() == io::ErrorKind::AlreadyExists {
            io::Error::other(format!("{} already exists", p.display()))
        } else {
            e
        }
    })
}

/// Never overwrites; a half-written file is removed again.
fn write_new(p: &Path, data: &[u8]) -> io::Result<()> {
    let mut f = create_new(p)?;
    let r = f.write_all(data);
    drop(f);
    if r.is_err() {
        let _ = fs::remove_file(p);
    }
    r
}

fn read_capped(p: &Path) -> io::Result<Vec<u8>> {
    if fs::metadata(p)?.len() > CAP {
        return Err(io::Error::other("file is larger than 256 MB"));
    }
    fs::read(p)
}

fn file_name(p: &Path) -> io::Result<String> {
    p.file_name().map(|n| n.text()).ok_or_else(|| io::Error::other("path has no file name"))
}

/// Final path component (both separators); None for "", "." and ".." and for characters Windows forbids in names.
fn leaf(s: &str) -> Option<&str> {
    let n = s.rsplit(['/', '\\']).next()?;
    (!matches!(n, "" | "." | "..") && !n.contains(|c: char| c.is_control() || ":*?\"<>|".contains(c))).then_some(n)
}

fn is_hex(s: &str, len: usize) -> bool {
    s.len() == len && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// "700 k", "1.44 MB", "1,5 gb", "2048" (bytes). 1024-based, None for 0, negative, garbage.
pub fn parse_size(s: &str) -> Option<u64> {
    let s = s.trim().to_lowercase().replace(',', ".");
    let (num, unit) = s.split_at(s.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(s.len()));
    let mul = match unit.trim() {
        "" => 1u64,
        "k" | "kb" => 1 << 10,
        "m" | "mb" => 1 << 20,
        "g" | "gb" => 1 << 30,
        _ => return None,
    };
    let b = (num.parse::<f64>().ok()? * mul as f64).round();
    (1.0..1.8e19).contains(&b).then_some(b as u64)
}

/// Splits `src` into `<name>.001`, `.002`, ... plus `<name>.crc`. Returns the number of parts.
pub fn split(src: &Path, dst_dir: &Path, part: u64, stop: &Stop) -> io::Result<usize> {
    if part == 0 {
        return Err(io::Error::other("part size must be greater than 0"));
    }
    let md = fs::metadata(src)?;
    if !md.is_file() {
        return Err(io::Error::other("source is not a file"));
    }
    let name = file_name(src)?;
    let n = md.len().div_ceil(part).max(1);
    if n > 999 {
        return Err(io::Error::other("more than 999 parts"));
    }
    let n = n as usize;
    let outs: Vec<PathBuf> = (1..=n).map(|i| dst_dir.join(format!("{name}.{i:03}"))).collect();
    let crc = dst_dir.join(format!("{name}.crc"));
    if let Some(p) = outs.iter().chain([&crc]).find(|p| p.exists()) {
        return Err(io::Error::other(format!("{} already exists", p.display())));
    }
    let mut made = Vec::new();
    let r = split_into(src, &name, &outs, &crc, part, stop, &mut made);
    if r.is_err() {
        for p in &made {
            let _ = fs::remove_file(p);
        }
    }
    r.map(|_| n)
}

fn split_into(
    src: &Path,
    name: &str,
    outs: &[PathBuf],
    crc: &Path,
    part: u64,
    stop: &Stop,
    made: &mut Vec<PathBuf>,
) -> io::Result<()> {
    let mut f = File::open(src)?;
    let mut h = Hasher::new(Algo::Crc32);
    let (mut buf, mut total) = (vec![0u8; BLOCK], 0u64);
    for p in outs {
        let mut o = create_new(p)?;
        made.push(p.clone());
        let mut left = part;
        while left > 0 {
            check(stop)?;
            let k = f.read(&mut buf[..left.min(BLOCK as u64) as usize])?;
            if k == 0 {
                break;
            }
            h.update(&buf[..k]);
            o.write_all(&buf[..k])?;
            left -= k as u64;
            total += k as u64;
        }
    }
    made.push(crc.to_path_buf());
    write_new(crc, format!("filename={name}\nsize={total}\ncrc32={}\n", h.finish().to_uppercase()).as_bytes())
}

/// Joins `.001`, `.002`, ... (`first` is the `.001` or the `.crc` file) into `dst_dir`; verifies size and CRC32 when a `.crc` exists.
pub fn combine(first: &Path, dst_dir: &Path, stop: &Stop) -> io::Result<PathBuf> {
    let dir = first.parent().unwrap_or(Path::new("."));
    let fname = file_name(first)?;
    let lower = fname.to_ascii_lowercase();
    if !(lower.ends_with(".001") || lower.ends_with(".crc")) {
        return Err(io::Error::other("not a .001 or .crc file"));
    }
    let base = &fname[..fname.len() - 4];
    let crc_path = if lower.ends_with(".crc") { first.to_path_buf() } else { dir.join(format!("{base}.crc")) };
    let text = match fs::read(&crc_path) {
        Ok(b) => Some(String::from_utf8_lossy(&b).into_owned()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };
    let kv = |k: &str| text.as_deref().and_then(|t| t.lines().find_map(|l| l.trim().strip_prefix(k)));
    let name = match kv("filename=") {
        Some(n) => leaf(n).ok_or_else(|| io::Error::other("invalid file name in .crc file"))?.to_string(),
        None => base.to_string(),
    };
    let parts: Vec<PathBuf> =
        (1..=999).map(|i| dir.join(format!("{base}.{i:03}"))).take_while(|p| p.is_file()).collect();
    if parts.is_empty() {
        return Err(io::Error::other("first part (.001) not found"));
    }
    let (size, crc) =
        (kv("size=").and_then(|s| s.trim().parse::<u64>().ok()), kv("crc32=").map(|c| c.trim().to_string()));
    let target = dst_dir.join(&name);
    let mut o = create_new(&target)?;
    let r = join_into(&parts, &mut o, size, crc.as_deref(), stop);
    drop(o);
    if r.is_err() {
        let _ = fs::remove_file(&target);
    }
    r.map(|_| target)
}

fn join_into(parts: &[PathBuf], o: &mut File, size: Option<u64>, crc: Option<&str>, stop: &Stop) -> io::Result<()> {
    let mut h = Hasher::new(Algo::Crc32);
    let (mut buf, mut total) = (vec![0u8; BLOCK], 0u64);
    for p in parts {
        let mut f = File::open(p)?;
        loop {
            check(stop)?;
            let k = f.read(&mut buf)?;
            if k == 0 {
                break;
            }
            h.update(&buf[..k]);
            o.write_all(&buf[..k])?;
            total += k as u64;
        }
    }
    if size.is_some_and(|s| s != total) {
        return Err(io::Error::other("joined size does not match the .crc file"));
    }
    if crc.is_some_and(|c| !c.eq_ignore_ascii_case(&h.finish())) {
        return Err(io::Error::other("joined CRC32 does not match the .crc file"));
    }
    Ok(())
}

/// Writes `<name>.b64` / `.uue` / `.xxe` into `dst_dir`; never overwrites.
pub fn encode_file(src: &Path, dst_dir: &Path, kind: Kind) -> io::Result<PathBuf> {
    let name = file_name(src)?;
    let ext = match kind {
        Kind::Mime => "b64",
        Kind::Uu => "uue",
        Kind::Xx => "xxe",
    };
    let out = dst_dir.join(format!("{name}.{ext}"));
    if out.exists() {
        return Err(io::Error::other(format!("{} already exists", out.display())));
    }
    // ponytail: whole file in memory, 256 MB cap; stream it if bigger files matter
    let data = read_capped(src)?;
    write_new(&out, codec::encode(kind, &name, &data).as_bytes())?;
    Ok(out)
}

/// Decodes a MIME/UU/XX text file into `dst_dir` under the stored name (or `<stem>.out`); never overwrites.
/// With `rename` a name that is taken gets " (2)", " (3)" ... before its extension instead.
pub fn decode_file(src: &Path, dst_dir: &Path, rename: bool) -> io::Result<PathBuf> {
    let data = read_capped(src)?;
    let (stored, bytes) =
        codec::decode(&String::from_utf8_lossy(&data)).ok_or_else(|| io::Error::other("nothing to decode"))?;
    let name = match leaf(&stored) {
        Some(n) => n.to_string(),
        None => format!("{}.out", src.file_stem().map_or("decoded".into(), |s| s.text())),
    };
    let mut out = dst_dir.at(&name);
    if rename {
        let (stem, ext) = mech::split_name(&name);
        let dot = if ext.is_empty() { "" } else { "." };
        let mut n = 2;
        while out.exists() {
            out = dst_dir.at(format!("{stem} ({n}){dot}{ext}"));
            n += 1;
        }
    }
    write_new(&out, &bytes)?;
    Ok(out)
}

/// Streams the file through the hasher; lowercase hex.
pub fn hash_file(path: &Path, algo: Algo, stop: &Stop) -> io::Result<String> {
    let mut f = File::open(path)?;
    let mut h = Hasher::new(algo);
    let mut buf = vec![0u8; BLOCK];
    loop {
        check(stop)?;
        let k = f.read(&mut buf)?;
        if k == 0 {
            return Ok(h.finish());
        }
        h.update(&buf[..k]);
    }
}

/// How a checksum file is written: the Windows way (CRLF, "\" in names) or the Unix way (LF, "/"),
/// and the names in UTF-8 or in the ANSI set, where what the set lacks becomes "?".
#[derive(Clone, Copy, Default, Debug)]
pub struct SumOpt {
    pub unix: bool,
    pub utf8: bool,
    pub overwrite: bool,
}

/// Text in the ANSI set (the one-byte set of Windows).
fn ansi_bytes(s: &str) -> Vec<u8> {
    s.chars().map(|ch| plain_enc(ch.encode_utf8(&mut [0; 4]), false).map_or(b'?', |v| v[0])).collect()
}

/// Metadata of a file entry: a link is followed, a plain file comes with its listing (no second open).
fn entry_file(e: &fs::DirEntry) -> io::Result<fs::Metadata> {
    if e.file_type().is_ok_and(|t| t.is_symlink()) {
        fs::metadata(e.path())
    } else {
        e.metadata()
    }
}

/// Files below `dir` as (relative name with '/', path, metadata). Symlinked folders are not followed; at most `max` files.
fn walk(
    dir: &Path,
    rel: &str,
    deep: bool,
    stop: &Stop,
    out: &mut Vec<(String, PathBuf, fs::Metadata)>,
    max: usize,
) -> io::Result<()> {
    // a list instead of a call per level: very deep folders would overflow the stack
    let mut todo = vec![(dir.to_path_buf(), rel.to_string())];
    while let Some((dir, rel)) = todo.pop() {
        for e in fs::read_dir(dir)? {
            check(stop)?;
            let e = e?;
            let name = e.file_name().text();
            let r = if rel.is_empty() { name } else { format!("{rel}/{name}") };
            if e.file_type()?.is_dir() {
                if deep {
                    todo.push((e.path(), r));
                }
            } else if let Some(m) = entry_file(&e).ok().filter(|m| m.is_file()) {
                if out.len() >= max {
                    return Err(io::Error::other(TOO_MANY));
                }
                out.push((r, e.path(), m));
            }
        }
    }
    Ok(())
}

/// Writes the checksum file `out` for `names` (files or folders in `dir`). Returns the number of files hashed.
pub fn checksum_create(
    dir: &Path,
    names: &[String],
    algo: Algo,
    out: &Path,
    opt: SumOpt,
    stop: &Stop,
) -> io::Result<usize> {
    if out.exists() && !opt.overwrite {
        return Err(io::Error::other(format!("{} already exists", out.display())));
    }
    let files = collect_sum_files(dir, names, stop)?;
    let eol = if opt.unix { "\n" } else { "\r\n" };
    // Keep an existing list intact on cancellation, disk full or a failed read.
    let mut temp = tempfile::NamedTempFile::new_in(out.parent().unwrap_or(dir))?;
    let mut text = io::BufWriter::new(temp.as_file_mut());
    let mut n = 0;
    for (rel, p, _) in &files {
        if is_sum_output(p, out, opt) {
            return Err(io::Error::other("Checksum output is also an input file"));
        }
        let h = hash_file(p, algo, stop)?;
        write_sum_line(&mut text, rel, &h, algo, opt, eol)?;
        n += 1;
    }
    text.flush()?;
    drop(text);
    check(stop)?;
    if opt.overwrite {
        fsops::persist(temp.into_temp_path(), out)?;
    } else {
        temp.persist_noclobber(out).map_err(|e| e.error)?;
    }
    Ok(n)
}

/// The files of all `names` in `dir`, in the order of `names`.
fn collect_sum_files(dir: &Path, names: &[String], stop: &Stop) -> io::Result<Vec<(String, PathBuf, fs::Metadata)>> {
    let mut files = Vec::new();
    for name in names {
        check(stop)?;
        if name.contains(['/', '\\']) || matches!(name.as_str(), "" | "." | "..") {
            return Err(io::Error::other(format!("invalid name {name}")));
        }
        files.extend(files_of_name(dir, name, stop)?);
    }
    Ok(files)
}

/// One name as an entry: a folder gives its files below it, a file gives itself, anything else nothing.
fn files_of_name(dir: &Path, name: &str, stop: &Stop) -> io::Result<Vec<(String, PathBuf, fs::Metadata)>> {
    let p = dir.at(name);
    if fs::symlink_metadata(&p)?.is_dir() {
        let mut found = Vec::new();
        walk(&p, name, true, stop, &mut found, usize::MAX)?;
        found.sort_by(|a, b| a.0.cmp(&b.0));
        return Ok(found);
    }
    let m = fs::metadata(&p)?;
    Ok(if m.is_file() { vec![(name.to_string(), p, m)] } else { Vec::new() })
}

/// True when the checksum file would be read as one of its own inputs.
fn is_sum_output(p: &Path, out: &Path, opt: SumOpt) -> bool {
    p == out || (opt.overwrite && same_file::is_same_file(p, out).unwrap_or(false))
}

/// Writes one line of a checksum list in the style `opt` asks for.
fn write_sum_line(text: &mut impl Write, rel: &str, h: &str, algo: Algo, opt: SumOpt, eol: &str) -> io::Result<()> {
    let rel = if opt.unix { rel.to_string() } else { rel.replace('/', "\\") };
    let line = if algo == Algo::Crc32 { format!("{rel} {}", h.to_uppercase()) } else { format!("{h} *{rel}") };
    if opt.utf8 {
        text.write_all(line.as_bytes())?;
    } else {
        text.write_all(&ansi_bytes(&line))?;
    }
    text.write_all(eol.as_bytes())
}

/// What a line of a checksum file came to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mark {
    Ok,
    Bad,
    Missing,
    Read,
}

/// Result of a verify run: the counts, the names by kind, and every line in the order of the file.
#[derive(Debug, Default)]
pub struct Verified {
    pub ok: usize,
    pub bad: Vec<String>,
    pub missing: Vec<String>,
    pub read: Vec<String>,
    pub rows: Vec<(Mark, String)>,
}

/// Read a checksum list relative to its own directory, including Windows lists on Unix.
pub fn verify_with_progress(file: &Path, stop: &Stop, mut progress: impl FnMut(&str)) -> io::Result<Verified> {
    let ext = file.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    check(stop)?;
    let family = Algo::from_extension(&ext, 64).ok_or_else(|| io::Error::other("not a checksum file"))?;
    let base = file.parent().unwrap_or(Path::new("."));
    // the same reading as the notes: BOM, UTF-16, UTF-8, else the ANSI set
    let text = note_text(&fs::read(file)?, false);
    let mut v = Verified::default();
    for line in text.trim_start_matches('\u{feff}').lines() {
        check(stop)?;
        let line = line.trim();
        if line.is_empty() || line.starts_with([';', '#']) {
            continue;
        }
        let Some((name, hash, algo)) = parse_sum_line(line, &ext, family) else {
            v.bad.push(line.to_string());
            v.rows.push((Mark::Bad, line.to_string()));
            continue;
        };
        let mark = sum_mark(name, hash, algo, base, stop, &mut progress)?;
        match mark {
            Mark::Ok => v.ok += 1,
            Mark::Bad => v.bad.push(name.to_string()),
            Mark::Missing => v.missing.push(name.to_string()),
            Mark::Read => v.read.push(name.to_string()),
        }
        v.rows.push((mark, name.to_string()));
    }
    Ok(v)
}

/// Splits a line of a checksum list into name, hash and algorithm; None when the line is not one.
fn parse_sum_line<'a>(line: &'a str, ext: &str, family: Algo) -> Option<(&'a str, &'a str, Algo)> {
    let (name, hash) = if family == Algo::Crc32 {
        line.rsplit_once(' ').map(|(n, h)| (n.trim_end(), h))
    } else {
        line.split_once(' ').map(|(h, n)| {
            let n = n.strip_prefix(' ').unwrap_or(n);
            (n.strip_prefix('*').unwrap_or(n), h)
        })
    }?;
    let algo = Algo::from_extension(ext, hash.len())?;
    (!name.is_empty() && is_hex(hash, algo.hex_len())).then_some((name, hash, algo))
}

/// The mark of one entry: whether the file below `base` has the hash it is listed with.
fn sum_mark(
    name: &str,
    hash: &str,
    algo: Algo,
    base: &Path,
    stop: &Stop,
    progress: &mut impl FnMut(&str),
) -> io::Result<Mark> {
    let escapes = Path::new(name).is_absolute()
        || name.starts_with(['/', '\\'])
        || name.contains(':')
        || name.split(['/', '\\']).any(|c| c == "..");
    if escapes {
        return Ok(Mark::Bad);
    }
    progress(name);
    let path = base.join(name.replace('\\', "/"));
    Ok(match hash_file(&path, algo, stop) {
        Ok(h) if h.eq_ignore_ascii_case(hash) => Mark::Ok,
        Ok(_) => Mark::Bad,
        // a name that is not there is missing, whatever the system says about it (a "?" is no name on Windows)
        Err(_) => {
            check(stop)?;
            if path.exists() {
                Mark::Read
            } else {
                Mark::Missing
            }
        }
    })
}

/// How file comments are kept: the settings of the page "Bedienung".
#[derive(Clone, Copy)]
pub struct NoteConf {
    /// 1 plain text, 2 UTF-16, 3 UTF-16 with the high byte first, 4 UTF-8,
    /// 5 to 7 plain text while every character fits and else one of those three, 8 files.bbs
    pub kind: u8,
    /// plain text in the DOS character set
    pub dos: bool,
    /// read descript.ion and files.bbs
    pub both: bool,
    /// comments travel with copied, moved and deleted files
    pub carry: bool,
}

thread_local! {
    // every window thread its own, so tests that run side by side keep theirs
    static NOTE_CONF: std::cell::Cell<NoteConf> = const { std::cell::Cell::new(NoteConf { kind: 5, dos: false, both: true, carry: false }) };
}

pub fn note_conf() -> NoteConf {
    NOTE_CONF.get()
}

pub fn note_conf_set(c: NoteConf) {
    NOTE_CONF.set(c)
}

/// The upper halves of the two one-byte character sets: bytes 80 to 9F of Windows, 80 to FF of DOS.
/// ponytail: one set each (1252 and 437); other countries' sets differ in a few letters
const ANSI_80: &str = "€\u{81}‚ƒ„…†‡ˆ‰Š‹Œ\u{8d}Ž\u{8f}\u{90}‘’“”•–—˜™š›œ\u{9d}žŸ";
const DOS_80: &str = "ÇüéâäàåçêëèïîìÄÅÉæÆôöòûùÿÖÜ¢£¥₧ƒáíóúñÑªº¿⌐¬½¼¡«»░▒▓│┤╡╢╖╕╣║╗╝╜╛┐└┴┬├─┼╞╟╚╔╩╦╠═╬╧╨╤╥╙╘╒╓╫╪┘┌█▄▌▐▀αßΓπΣσµτΦΘΩδ∞φε∩≡±≥≤⌠⌡÷≈°∙·√ⁿ²■\u{a0}";

/// The same bytes in the DOS code page of Western Europe (850): more letters, fewer lines.
pub const DOS_850: &str = "ÇüéâäàåçêëèïîìÄÅÉæÆôöòûùÿÖÜø£Ø×ƒáíóúñÑªº¿®¬½¼¡«»░▒▓│┤ÁÂÀ©╣║╗╝¢¥┐└┴┬├─┼ãÃ╚╔╩╦╠═╬¤ðÐÊËÈıÍÎÏ┘┌█▄¦Ì▀ÓßÔÒõÕµþÞÚÛÙýÝ¯´\u{ad}±‗¾¶§÷¸°¨·¹³²■\u{a0}";

/// Bytes in the DOS code page 437 or 850 as text.
pub fn dos_dec(b: &[u8], cp: u32) -> String {
    let up: Vec<char> = if cp == 850 { DOS_850.chars().collect() } else { upper_half(true) };
    b.iter().map(|&c| if c < 0x80 { c as char } else { up[c as usize - 0x80] }).collect()
}

/// A file name of DOS times in the page it was most likely written with: 437 is the rule, but a byte that is
/// a Latin letter only in 850 gives that one away; in 437 it would be a line, a sign or a Greek letter.
// ponytail: other regions' pages (852, 866 ...) are chosen by hand in the window
pub fn dos_guess(b: &[u8]) -> String {
    let latin = |c: char| c.is_alphabetic() && c < '\u{250}';
    let (a, w) = (dos_dec(b, 437), dos_dec(b, 850));
    if a.chars().zip(w.chars()).any(|(a, w)| latin(w) && !latin(a)) {
        w
    } else {
        a
    }
}

fn upper_half(dos: bool) -> Vec<char> {
    if dos {
        DOS_80.chars().collect()
    } else {
        ANSI_80.chars().chain((0xA0..=0xFFu8).map(char::from)).collect()
    }
}

pub fn plain_dec(b: &[u8], dos: bool) -> String {
    let up = upper_half(dos);
    b.iter().map(|&c| if c < 0x80 { c as char } else { up[c as usize - 0x80] }).collect()
}

/// None when a character has no place in the set.
pub fn plain_enc(s: &str, dos: bool) -> Option<Vec<u8>> {
    let up = upper_half(dos);
    s.chars()
        .map(|c| if c.is_ascii() { Some(c as u8) } else { up.iter().position(|u| *u == c).map(|i| i as u8 + 0x80) })
        .collect()
}

pub fn note_text(b: &[u8], dos: bool) -> String {
    let wide = |r: &[u8], f: fn([u8; 2]) -> u16| {
        String::from_utf16_lossy(&r.as_chunks::<2>().0.iter().map(|&c| f(c)).collect::<Vec<_>>())
    };
    match b {
        [0xFF, 0xFE, r @ ..] => wide(r, u16::from_le_bytes),
        [0xFE, 0xFF, r @ ..] => wide(r, u16::from_be_bytes),
        [0xEF, 0xBB, 0xBF, r @ ..] => String::from_utf8_lossy(r).into_owned(),
        // ponytail: text without a mark that reads as UTF-8 is taken for it; plain text can look the same in rare cases
        _ => std::str::from_utf8(b).map_or_else(|_| plain_dec(b, dos), str::to_string),
    }
}

fn note_bytes(s: &str, c: NoteConf) -> Vec<u8> {
    let wide = |f: fn(u16) -> [u8; 2]| s.encode_utf16().flat_map(f).collect::<Vec<u8>>();
    match (c.kind, plain_enc(s, c.dos)) {
        (5..=7, Some(p)) => p,
        (2 | 5, _) => [vec![0xFF, 0xFE], wide(u16::to_le_bytes)].concat(),
        (3 | 6, _) => [vec![0xFE, 0xFF], wide(u16::to_be_bytes)].concat(),
        (4 | 7, _) => [b"\xEF\xBB\xBF", s.as_bytes()].concat(),
        (_, Some(p)) => p,
        // plain text was asked for: what does not fit becomes a question mark
        _ => s.chars().map(|ch| plain_enc(ch.encode_utf8(&mut [0; 4]), c.dos).map_or(b'?', |v| v[0])).collect(),
    }
}

/// The file the comments are written to, and the other kind.
fn note_files(kind: u8) -> [&'static str; 2] {
    if kind == 8 {
        ["files.bbs", "descript.ion"]
    } else {
        ["descript.ion", "files.bbs"]
    }
}

/// ponytail: names are looked up as written; files.bbs from DOS with names in capitals only fits such files
/// Only a file that is not there has no comments; one that cannot be read is an error.
fn notes_in(file: &Path, dos: bool) -> io::Result<HashMap<String, String>> {
    let mut m: HashMap<String, String> = HashMap::new();
    let b = match fs::read(file) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(m),
        b => b?,
    };
    let mut last = String::new();
    for l in note_text(&b, dos).lines() {
        // files.bbs: a line that begins with a blank goes on with the comment above
        if let Some(more) = l.strip_prefix([' ', '\t']) {
            if let Some(c) = m.get_mut(&last) {
                *c = format!("{c} {}", more.trim());
            }
            continue;
        }
        let split = match l.strip_prefix('"') {
            Some(q) => q.split_once('"'),
            None => l.split_once([' ', '\t']),
        };
        if let Some((name, c)) = split.filter(|(n, c)| !n.is_empty() && !c.trim().is_empty()) {
            // a comment of several lines has "\n" for each line break and the mark 0x04 0xC2 at its end
            let c = match c.split_once('\u{4}') {
                // ponytail: a "\n" typed by hand in a comment of several lines reads as a line break too
                Some((body, _)) => body.replace("\\n", "\n"),
                None => c.to_string(),
            };
            m.insert(name.to_string(), c.trim().to_string());
            last = name.to_string();
        }
    }
    Ok(m)
}

/// File comments of `dir` (name -> comment), from descript.ion, files.bbs or both as the settings say.
/// For showing them: a file that cannot be read shows none.
pub fn notes(dir: &Path) -> HashMap<String, String> {
    let c = note_conf();
    let [first, second] = note_files(c.kind);
    let mut m = notes_in(&dir.at(first), c.dos).unwrap_or_default();
    if c.both {
        for (n, t) in notes_in(&dir.at(second), c.dos).unwrap_or_default() {
            m.entry(n).or_insert(t);
        }
    }
    m
}

/// The mark that ends a comment of several lines (its line breaks are written as "\n").
const NOTE_END: &str = "\u{4}\u{c2}";

/// The comment as the file keeps it: one line, or the line breaks escaped and the mark behind.
fn note_line(c: &str) -> String {
    if c.contains('\n') {
        format!("{}{NOTE_END}", c.replace('\n', "\\n"))
    } else {
        c.to_string()
    }
}

/// Sets (empty text removes) the comment of `name`; removes the file when no comments remain.
pub fn set_note(dir: &Path, name: &str, text: &str) -> io::Result<()> {
    set_note_as(dir, name, text, note_conf())
}

/// As `set_note`, with the character set `c` for the file.
pub fn set_note_as(dir: &Path, name: &str, text: &str, c: NoteConf) -> io::Result<()> {
    if name.is_empty() || name.contains(['"', '\n', '\r']) {
        return Err(io::Error::other("invalid file name for a comment"));
    }
    let t = text.replace('\r', "").trim().to_string();
    let gone = t.is_empty();
    // a comment that is taken away must not come back from the file of the other kind
    let files = note_files(c.kind);
    for f in &files[..if gone && c.both { 2 } else { 1 }] {
        set_note_in(&dir.at(f), name, &t, c)?;
    }
    Ok(())
}

/// Puts the comment `t` of `name` into the file `p`; empty `t` takes it out. Removes the file when it ends up empty.
fn set_note_in(p: &Path, name: &str, t: &str, c: NoteConf) -> io::Result<()> {
    let gone = t.is_empty();
    let mut m = notes_in(p, c.dos)?;
    if m.remove(name).is_none() && gone {
        return Ok(());
    }
    if !gone {
        m.insert(name.to_string(), t.to_string());
    }
    if m.is_empty() {
        return match fs::remove_file(p) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        };
    }
    // other programs hide this file: it stays so
    let flags = fsops::get_attrs(p);
    cmds::replace_file(p, &note_bytes(&note_file_text(m), c))?;
    if flags[2] || flags[3] {
        fsops::set_attrs(p, flags.map(Some))?;
    }
    Ok(())
}

/// The lines of a comment file, sorted by name.
fn note_file_text(m: HashMap<String, String>) -> String {
    let mut v: Vec<_> = m.into_iter().collect();
    v.sort();
    v.iter()
        .map(|(n, c)| {
            if n.contains(char::is_whitespace) {
                format!("\"{n}\" {}\n", note_line(c))
            } else {
                format!("{n} {}\n", note_line(c))
            }
        })
        .collect()
}

/// One line of a side-by-side comparison; None = no line on that side.
#[derive(Clone, PartialEq, Debug)]
pub struct DiffRow {
    pub l: Option<String>,
    pub r: Option<String>,
}

/// How two texts are matched line by line (the options of the compare window).
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct CmpOpts {
    /// Upper and lower case count as the same letter.
    pub ignore_case: bool,
    /// A run of spaces and tabs counts as one space.
    pub ignore_spaces: bool,
    /// Lines that occur very often (empty lines, lone braces) are no anchors of the alignment.
    pub ignore_often: bool,
    /// Spaces and tabs do not count at all.
    pub no_spaces: bool,
    /// Blank lines that only one side has are no difference.
    pub ignore_blank: bool,
    /// The end of a line counts too: a line keeps the CR of its CR LF.
    pub line_ends: bool,
}

/// Whether a line has nothing to see.
pub fn blank(s: &str) -> bool {
    s.trim().is_empty()
}

/// The character as it goes into the key that is `k` so far; None = left out.
fn kept(c: char, k: &str, o: &CmpOpts) -> Option<char> {
    let blank = c == ' ' || c == '\t';
    if blank && (o.no_spaces || (o.ignore_spaces && k.ends_with(' '))) {
        return None;
    }
    Some(if o.ignore_spaces && blank { ' ' } else { c })
}

/// A line as the comparison sees it.
pub fn key(s: &str, o: &CmpOpts) -> String {
    let mut k = String::with_capacity(s.len());
    let s = if o.line_ends { s } else { s.strip_suffix('\r').unwrap_or(s) };
    for c in s.chars() {
        if let Some(c) = kept(c, &k, o) {
            k.push(c);
        }
    }
    if o.ignore_case {
        k.to_lowercase()
    } else {
        k
    }
}

/// A line that occurs more often than this in one of the texts is "often".
const OFTEN: usize = 4;

/// Blank lines and lone punctuation ("}", ")") are often by nature, whatever their count.
fn plain_mark(k: &str) -> bool {
    let t = k.trim();
    t.chars().count() <= 1 && !t.chars().any(char::is_alphanumeric)
}

/// Rows of two texts, line by line. The lines both texts have in the same order (a longest common
/// subsequence) are the anchors; the lines between two anchors are paired by their position, so a
/// changed line stands as one row. `syncs` are (line of a, line of b) the person has chosen to pair;
/// the parts between them are aligned on their own. Rows keep the texts as they are.
pub fn diff_lines(
    a: &[String],
    b: &[String],
    o: &CmpOpts,
    syncs: &[(usize, usize)],
    stop: &Stop,
) -> io::Result<Vec<DiffRow>> {
    let (ka, kb): (Vec<String>, Vec<String>) =
        (a.iter().map(|s| key(s, o)).collect(), b.iter().map(|s| key(s, o)).collect());
    let mut often = HashSet::new();
    if o.ignore_often {
        for ks in [&ka, &kb] {
            let mut n: HashMap<&str, usize> = HashMap::new();
            for k in ks {
                *n.entry(k).or_default() += 1;
            }
            often.extend(n.into_iter().filter(|x| x.1 > OFTEN || plain_mark(x.0)).map(|x| x.0.to_string()));
        }
    }
    let mut rows = Vec::new();
    let (mut pa, mut pb) = (0, 0);
    for &(i, j) in syncs {
        if i < pa || j < pb || i >= a.len() || j >= b.len() {
            continue;
        }
        seg([&a[pa..i], &b[pb..j]], [&ka[pa..i], &kb[pb..j]], &often, o.ignore_blank, stop, &mut rows)?;
        rows.push(DiffRow { l: Some(a[i].clone()), r: Some(b[j].clone()) });
        (pa, pb) = (i + 1, j + 1);
    }
    seg([&a[pa..], &b[pb..]], [&ka[pa..], &kb[pb..]], &often, o.ignore_blank, stop, &mut rows)?;
    Ok(rows)
}

/// The rows without sync points: equal lines at both ends, the LCS of the anchors in the middle.
fn seg(
    [a, b]: [&[String]; 2],
    [ka, kb]: [&[String]; 2],
    often: &HashSet<String>,
    skip_blank: bool,
    stop: &Stop,
    rows: &mut Vec<DiffRow>,
) -> io::Result<()> {
    let ok = |k: &str| !often.contains(k);
    let pre = ka.iter().zip(kb).take_while(|(x, y)| x == y).count();
    let suf = ka[pre..].iter().rev().zip(kb[pre..].iter().rev()).take_while(|(x, y)| x == y && ok(x)).count();
    rows.extend((0..pre).map(|k| DiffRow { l: Some(a[k].clone()), r: Some(b[k].clone()) }));
    let (ma, mb) = (&ka[pre..ka.len() - suf], &kb[pre..kb.len() - suf]);
    let anchors = lcs(ma, mb, &ok, stop)?;
    let (mut x, mut y) = (0, 0);
    for (i, j) in anchors.into_iter().chain([(ma.len(), mb.len())]) {
        gap(&a[pre + x..pre + i], &b[pre + y..pre + j], skip_blank, rows);
        if i < ma.len() {
            rows.push(DiffRow { l: Some(a[pre + i].clone()), r: Some(b[pre + j].clone()) });
        }
        (x, y) = (i + 1, j + 1);
    }
    let (p, q) = (a.len() - suf, b.len() - suf);
    rows.extend((0..suf).map(|k| DiffRow { l: Some(a[p + k].clone()), r: Some(b[q + k].clone()) }));
    Ok(())
}

/// Lines between two anchors, paired by position. When blank lines do not count, they stand alone and
/// the lines with text are paired.
fn gap(a: &[String], b: &[String], skip_blank: bool, rows: &mut Vec<DiffRow>) {
    let (mut x, mut y) = (0, 0);
    while x < a.len() || y < b.len() {
        let (l, r) = (a.get(x), b.get(y));
        let lone = |s: Option<&String>, t: Option<&String>| {
            skip_blank && s.is_some_and(|s| blank(s)) && !t.is_some_and(|t| blank(t))
        };
        let (l, r) = if lone(l, r) {
            (l, None)
        } else if lone(r, l) {
            (None, r)
        } else {
            (l, r)
        };
        rows.push(DiffRow { l: l.cloned(), r: r.cloned() });
        x += usize::from(l.is_some());
        y += usize::from(r.is_some());
    }
}

/// The pairs of lines that stand exactly once in both texts and keep their order: the anchors of texts too
/// long for the table of `lcs`.
fn unique_pairs(a: &[String], b: &[String], ia: &[usize], ib: &[usize]) -> Vec<(usize, usize)> {
    let mut seen: HashMap<&str, [Vec<usize>; 2]> = HashMap::new();
    for (side, (t, idx)) in [(a, ia), (b, ib)].into_iter().enumerate() {
        for &i in idx {
            seen.entry(&t[i]).or_default()[side].push(i);
        }
    }
    let once = seen.values().filter(|[x, y]| x.len() == 1 && y.len() == 1);
    let mut p: Vec<(usize, usize)> = once.map(|[x, y]| (x[0], y[0])).collect();
    p.sort_unstable();
    // the longest run of them that also rises on the right side: `tails[n]` ends the best run of n + 1 pairs
    let mut tails: Vec<usize> = Vec::new();
    let mut prev = vec![None; p.len()];
    for k in 0..p.len() {
        let n = tails.partition_point(|&t| p[t].1 < p[k].1);
        prev[k] = n.checked_sub(1).map(|m| tails[m]);
        match tails.get_mut(n) {
            Some(t) => *t = k,
            None => tails.push(k),
        }
    }
    let mut out: Vec<(usize, usize)> =
        std::iter::successors(tails.last().copied(), |&k| prev[k]).map(|k| p[k]).collect();
    out.reverse();
    out
}

/// For every pair of positions how long the common part from there on is, `ib.len() + 1` values a row.
fn lcs_lengths(a: &[String], b: &[String], ia: &[usize], ib: &[usize], stop: &Stop) -> io::Result<Vec<u16>> {
    let (n, m) = (ia.len(), ib.len());
    // the lengths stay below 65,536: min(n, m)^2 <= n * m <= 16 million
    let w = m + 1;
    let mut t = vec![0u16; (n + 1) * w];
    for i in (0..n).rev() {
        check(stop)?;
        for j in (0..m).rev() {
            t[i * w + j] = if a[ia[i]] == b[ib[j]] {
                t[(i + 1) * w + j + 1] + 1
            } else {
                t[(i + 1) * w + j].max(t[i * w + j + 1])
            };
        }
    }
    Ok(t)
}

/// Index pairs of a longest common subsequence of the keys that may be anchors.
fn lcs(a: &[String], b: &[String], ok: &impl Fn(&str) -> bool, stop: &Stop) -> io::Result<Vec<(usize, usize)>> {
    let ia: Vec<usize> = (0..a.len()).filter(|&i| ok(&a[i])).collect();
    let ib: Vec<usize> = (0..b.len()).filter(|&j| ok(&b[j])).collect();
    let (n, m) = (ia.len(), ib.len());
    if n as u64 * m as u64 > 16_000_000 {
        return lcs_split(a, b, (&ia, &ib), ok, stop);
    }
    lcs_table(a, b, &ia, &ib, stop)
}

/// Too long for the table: the lines that occur once split the text, each part is done on its own.
/// ponytail: a part without any such line is paired by position
fn lcs_split(
    a: &[String],
    b: &[String],
    (ia, ib): (&[usize], &[usize]),
    ok: &impl Fn(&str) -> bool,
    stop: &Stop,
) -> io::Result<Vec<(usize, usize)>> {
    let (mut out, mut x, mut y) = (Vec::new(), 0, 0);
    let once = unique_pairs(a, b, ia, ib);
    for (i, j) in once.iter().copied().chain((!once.is_empty()).then_some((a.len(), b.len()))) {
        out.extend(lcs(&a[x..i], &b[y..j], ok, stop)?.into_iter().map(|(p, q)| (x + p, y + q)));
        if i < a.len() {
            out.push((i, j));
        }
        (x, y) = (i + 1, j + 1);
    }
    Ok(out)
}

/// The same with the table of lengths, for the lines `ia` of `a` and `ib` of `b`.
fn lcs_table(a: &[String], b: &[String], ia: &[usize], ib: &[usize], stop: &Stop) -> io::Result<Vec<(usize, usize)>> {
    let (n, m) = (ia.len(), ib.len());
    let w = m + 1;
    let t = lcs_lengths(a, b, ia, ib, stop)?;
    let (mut i, mut j, mut out) = (0, 0, Vec::new());
    while i < n && j < m {
        if a[ia[i]] == b[ib[j]] {
            out.push((ia[i], ib[j]));
            (i, j) = (i + 1, j + 1);
        } else if t[(i + 1) * w + j] >= t[i * w + j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    Ok(out)
}

/// 0 same, 1 left newer, 2 right newer, 3 same time but other size.
/// Settings: files whose times lie one hour apart count as equally old (summer time on some drives).
pub static HOUR_OFF: AtomicBool = AtomicBool::new(false);

pub fn same_time(lt: i64, rt: i64, hour: bool) -> bool {
    let d = lt.abs_diff(rt);
    d <= 2 || (hour && d.abs_diff(3600) <= 2)
}

fn verdict(ls: u64, lt: i64, rs: u64, rt: i64) -> u8 {
    if same_time(lt, rt, HOUR_OFF.load(Ordering::Relaxed)) {
        if ls == rs {
            0
        } else {
            3
        }
    } else if lt > rt {
        1
    } else {
        2
    }
}

/// (mark left, mark right, same as (left name, right name)) for two (name, size, mtime seconds) lists.
pub fn dir_diff(
    l: &[(String, u64, i64)],
    r: &[(String, u64, i64)],
) -> (Vec<String>, Vec<String>, Vec<(String, String)>) {
    let rm: HashMap<String, &(String, u64, i64)> = r.iter().map(|x| (x.0.to_lowercase(), x)).collect();
    let lk: HashSet<String> = l.iter().map(|x| x.0.to_lowercase()).collect();
    let (mut ml, mut mr, mut same) = (Vec::new(), Vec::new(), Vec::new());
    for x in l {
        match rm.get(&x.0.to_lowercase()) {
            None => ml.push(x.0.clone()),
            Some(y) => match verdict(x.1, x.2, y.1, y.2) {
                0 => same.push((x.0.clone(), y.0.clone())),
                1 => ml.push(x.0.clone()),
                2 => mr.push(y.0.clone()),
                _ => {
                    ml.push(x.0.clone());
                    mr.push(y.0.clone());
                }
            },
        }
    }
    mr.extend(r.iter().filter(|y| !lk.contains(&y.0.to_lowercase())).map(|y| y.0.clone()));
    (ml, mr, same)
}

/// One file of a synchronisation plan. act: 0 equal, 1 copy left -> right, 2 copy right -> left, 3 undecided (same time, other size).
#[derive(Clone, PartialEq, Debug)]
pub struct SyncRow {
    pub rel: String,
    pub l: Option<(u64, i64)>,
    pub r: Option<(u64, i64)>,
    pub act: u8,
}

pub fn secs(m: &fs::Metadata) -> i64 {
    m.modified().ok().map_or(0, |t| match t.duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_secs() as i64,
        Err(e) => -(e.duration().as_secs() as i64),
    })
}

fn index(v: Vec<(String, PathBuf, fs::Metadata)>) -> HashMap<String, (String, u64, i64)> {
    let key = |s: &str| if cfg!(windows) { s.to_lowercase() } else { s.to_string() };
    v.into_iter().map(|(rel, _, m)| (key(&rel), (rel, m.len(), secs(&m)))).collect()
}

/// Pairs the files of two folders by relative path and decides the copy direction.
pub fn sync_plan(l: &Path, r: &Path, subdirs: bool, stop: &Stop) -> io::Result<Vec<SyncRow>> {
    let (mut lv, mut rv) = (Vec::new(), Vec::new());
    walk(l, "", subdirs, stop, &mut lv, MAX_FILES)?;
    walk(r, "", subdirs, stop, &mut rv, MAX_FILES - lv.len())?;
    let (lm, rm) = (index(lv), index(rv));
    let mut rows = Vec::new();
    for (k, (rel, ls, lt)) in &lm {
        let o = rm.get(k);
        let act = o.map_or(1, |&(_, rs, rt)| verdict(*ls, *lt, rs, rt));
        rows.push(SyncRow { rel: rel.clone(), l: Some((*ls, *lt)), r: o.map(|x| (x.1, x.2)), act });
    }
    for (k, (rel, s, t)) in &rm {
        if !lm.contains_key(k) {
            rows.push(SyncRow { rel: rel.clone(), l: None, r: Some((*s, *t)), act: 2 });
        }
    }
    rows.sort_by_cached_key(|x| (x.rel.to_lowercase(), x.rel.clone()));
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn tmp(t: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("twin-panel-tools-{}-{}", t, std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn stop() -> Stop {
        Arc::new(AtomicBool::new(false))
    }

    #[test]
    fn very_deep_folders_do_not_overflow_the_stack() {
        let t = tempfile::tempdir().unwrap();
        fsops::deep_folder(&t.path().join("a"));
        assert_eq!(files_of_name(t.path(), "a", &stop()).unwrap()[0].0, "a/a");
    }

    fn touch(p: &Path, s: u64) {
        File::options().write(true).open(p).unwrap().set_modified(UNIX_EPOCH + Duration::from_secs(s)).unwrap();
    }

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    fn checksum_verify(file: &Path, stop: &Stop) -> io::Result<Verified> {
        verify_with_progress(file, stop, |_| {})
    }

    #[test]
    fn sizes() {
        assert_eq!(parse_size("700 k"), Some(700 * 1024));
        assert_eq!(parse_size("1.44 MB"), Some(1_509_949));
        assert_eq!(parse_size("1,5 gb"), Some(1_610_612_736));
        assert_eq!(parse_size(" 2048 "), Some(2048));
        assert_eq!(parse_size("10KB"), Some(10240));
        for bad in ["0", "-5", "abc", "", "5 tb", "1.2.3", "k"] {
            assert_eq!(parse_size(bad), None, "{bad}");
        }
    }

    #[test]
    fn split_and_combine() {
        let d = tmp("split");
        let data: Vec<u8> = (0..2500u32).map(|i| (i * 7) as u8).collect();
        fs::write(d.join("data.bin"), &data).unwrap();
        let st = stop();
        assert!(split(&d.join("data.bin"), &d, 0, &st).is_err());
        assert_eq!(split(&d.join("data.bin"), &d, 1000, &st).unwrap(), 3);
        assert_eq!(fs::metadata(d.join("data.bin.001")).unwrap().len(), 1000);
        assert_eq!(fs::metadata(d.join("data.bin.003")).unwrap().len(), 500);
        let crc = fs::read_to_string(d.join("data.bin.crc")).unwrap();
        let mut h = Hasher::new(Algo::Crc32);
        h.update(&data);
        assert_eq!(crc, format!("filename=data.bin\nsize=2500\ncrc32={}\n", h.finish().to_uppercase()));
        assert!(split(&d.join("data.bin"), &d, 1000, &st).is_err()); // never overwrites
        assert!(split(&d.join("data.bin"), &d.join("none"), 1, &st).is_err()); // > 999 parts / missing folder

        let out = d.join("out");
        fs::create_dir(&out).unwrap();
        let joined = combine(&d.join("data.bin.001"), &out, &st).unwrap();
        assert_eq!(fs::read(&joined).unwrap(), data);
        assert!(combine(&d.join("data.bin.001"), &out, &st).is_err());
        fs::remove_file(&joined).unwrap();
        assert_eq!(combine(&d.join("data.bin.crc"), &out, &st).unwrap(), joined);
        fs::remove_file(&joined).unwrap();

        let mut p2 = fs::read(d.join("data.bin.002")).unwrap();
        p2[10] ^= 1;
        fs::write(d.join("data.bin.002"), p2).unwrap();
        assert!(combine(&d.join("data.bin.001"), &out, &st).is_err());
        assert!(!joined.exists());

        let cancel: Stop = Arc::new(AtomicBool::new(true));
        let d2 = d.join("c");
        fs::create_dir(&d2).unwrap();
        let e = split(&d.join("data.bin"), &d2, 1000, &cancel).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::Interrupted);
        assert_eq!(fs::read_dir(&d2).unwrap().count(), 0);
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn encode_and_decode_files() {
        let d = tmp("codec");
        let data: Vec<u8> = (0..200u32).map(|i| (i * 13) as u8).collect();
        fs::write(d.join("my file.bin"), &data).unwrap();
        for (kind, ext) in [(Kind::Mime, "b64"), (Kind::Uu, "uue"), (Kind::Xx, "xxe")] {
            let enc = encode_file(&d.join("my file.bin"), &d, kind).unwrap();
            assert_eq!(enc.file_name().unwrap().to_string_lossy(), format!("my file.bin.{ext}"));
            assert!(encode_file(&d.join("my file.bin"), &d, kind).is_err());
            let od = d.join(ext);
            fs::create_dir(&od).unwrap();
            let dec = decode_file(&enc, &od, false).unwrap();
            assert_eq!(dec, od.join("my file.bin"));
            assert_eq!(fs::read(&dec).unwrap(), data);
            assert!(decode_file(&enc, &od, false).is_err());
            // taken: with the renaming on, the next free name
            let again = decode_file(&enc, &od, true).unwrap();
            assert_eq!(again.file_name().unwrap().to_string_lossy(), "my file (2).bin");
            assert_eq!(fs::read(&again).unwrap(), data);
        }
        fs::write(d.join("plain.txt"), "!!! nothing !!!").unwrap();
        assert!(decode_file(&d.join("plain.txt"), &d, false).is_err());
        // unnamed Base64 falls back to <stem>.out
        fs::write(d.join("raw.b64"), "Zm9vYmFy").unwrap();
        let o = decode_file(&d.join("raw.b64"), &d, false).unwrap();
        assert_eq!(o.file_name().unwrap().to_string_lossy(), "raw.out");
        assert_eq!(fs::read(o).unwrap(), b"foobar");
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn checksums() {
        let d = tmp("sums");
        let st = stop();
        fs::create_dir(d.join("sub")).unwrap();
        fs::write(d.join("a.txt"), "hello").unwrap();
        fs::write(d.join("sub").join("b.txt"), "world").unwrap();
        let names = s(&["a.txt", "sub"]);
        let unix = SumOpt { unix: true, utf8: true, overwrite: false };
        for algo in [Algo::Crc32, Algo::Sha256] {
            let out = d.join(format!("sums.{}", algo.extension()));
            assert_eq!(checksum_create(&d, &names, algo, &out, unix, &st).unwrap(), 2);
            let text = fs::read_to_string(&out).unwrap();
            match algo {
                Algo::Crc32 => assert!(text.contains("a.txt 3610A686\n") && text.contains("sub/b.txt ")),
                _ => {
                    assert!(text.contains("2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824 *a.txt\n"))
                }
            }
            assert!(checksum_create(&d, &names, algo, &out, unix, &st).is_err());
            let v = checksum_verify(&out, &st).unwrap();
            assert_eq!((v.ok, v.bad.len(), v.missing.len()), (2, 0, 0));

            fs::write(d.join("sub").join("b.txt"), "WORLD").unwrap();
            fs::rename(d.join("a.txt"), d.join("a.moved")).unwrap();
            let mut f = File::options().append(true).open(&out).unwrap();
            let line =
                if algo == Algo::Crc32 { "../x 00000000\n".to_string() } else { format!("{} *../x\n", "0".repeat(64)) };
            f.write_all(line.as_bytes()).unwrap();
            drop(f);
            let v = checksum_verify(&out, &st).unwrap();
            assert_eq!((v.ok, v.bad, v.missing), (0, s(&["sub/b.txt", "../x"]), s(&["a.txt"])));
            fs::write(d.join("sub").join("b.txt"), "world").unwrap();
            fs::rename(d.join("a.moved"), d.join("a.txt")).unwrap();
        }
        // md5 with the text-mode double space, comments, upper-case hex
        fs::write(d.join("t.md5"), "; c\n\n5D41402ABC4B2A76B9719D911017C592  a.txt\n").unwrap();
        assert_eq!(checksum_verify(&d.join("t.md5"), &st).unwrap().ok, 1);
        assert!(checksum_verify(&d.join("a.txt"), &st).is_err());
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn checksum_windows_format_and_ansi_names() {
        let d = tmp("sums_win");
        let st = stop();
        fs::create_dir(d.join("sub")).unwrap();
        fs::write(d.join("ä.txt"), "hello").unwrap();
        fs::write(d.join("sub").join("b.txt"), "world").unwrap();
        let names = s(&["ä.txt", "sub"]);
        let out = d.join("win.sha256");
        assert_eq!(checksum_create(&d, &names, Algo::Sha256, &out, SumOpt::default(), &st).unwrap(), 2);
        // CRLF line ends, "\" in the names, the ANSI byte 0xE4 for "ä"
        let raw = fs::read(&out).unwrap();
        let has = |hay: &[u8], needle: &[u8]| hay.windows(needle.len()).any(|w| w == needle);
        assert!(has(&raw, b"\r\n") && has(&raw, b" *sub\\b.txt\r\n"));
        assert!(has(&raw, b" *\xE4.txt\r\n"));
        // read back: the ANSI name is found, the lines count
        let v = checksum_verify(&out, &st).unwrap();
        assert_eq!((v.ok, v.bad.len(), v.missing.len(), v.read.len()), (2, 0, 0, 0));
        assert_eq!(v.rows.len(), 2);
        // a name the ANSI set lacks becomes "?" in the file, and is then missing
        fs::write(d.join("漢.txt"), "x").unwrap();
        let out2 = d.join("q.sha256");
        checksum_create(&d, &s(&["漢.txt"]), Algo::Sha256, &out2, SumOpt::default(), &st).unwrap();
        assert!(has(&fs::read(&out2).unwrap(), b" *?.txt\r\n"));
        let v = checksum_verify(&out2, &st).unwrap();
        assert_eq!((v.ok, v.missing.len()), (0, 1));
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn checksum_families_windows_paths_and_failed_replacement() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        let st = stop();
        fs::create_dir(d.join("data")).unwrap();
        let file = d.join("data/Ä abc");
        fs::write(&file, vec![7; BLOCK + 19]).unwrap();
        let mut lines = String::new();
        for algo in Algo::SAVED {
            let sum = hash_file(&file, algo, &st).unwrap();
            assert_eq!(Algo::from_extension(algo.extension(), sum.len()), Some(algo));
            if algo.extension() != "sha3" {
                continue;
            }
            let line = format!("{} *data\\Ä abc\r\n", sum.to_uppercase());
            lines.push_str(&line);
            for sep in ["_", "-"] {
                let path = d.join(format!("test.SHA3{sep}{}", sum.len() * 4));
                fs::write(&path, &line).unwrap();
                assert_eq!(checksum_verify(&path, &st).unwrap().ok, 1);
            }
        }
        let out = d.join("all.sha3");
        lines.push_str("ffff *data/Ä abc\n");
        fs::write(&out, &lines).unwrap();
        let result = checksum_verify(&out, &st).unwrap();
        assert_eq!((result.ok, result.bad.len()), (4, 1));
        let opt = SumOpt { overwrite: true, ..Default::default() };
        for input in ["missing", "all.sha3"] {
            assert!(checksum_create(d, &s(&[input]), Algo::Sha3_512, &out, opt, &st).is_err());
            assert_eq!(fs::read_to_string(&out).unwrap(), lines);
        }
        st.store(true, Ordering::Relaxed);
        assert_eq!(
            checksum_create(d, &s(&["data"]), Algo::Blake3, &out, opt, &st).unwrap_err().kind(),
            io::ErrorKind::Interrupted
        );
        assert_eq!(fs::read_to_string(&out).unwrap(), lines);
    }

    #[test]
    fn comments() {
        let d = tmp("notes");
        assert!(notes(&d).is_empty());
        set_note(&d, "a.txt", "hello").unwrap();
        set_note(&d, "my file.txt", "two\nlines").unwrap();
        assert_eq!(fs::read(d.join("descript.ion")).unwrap(), b"a.txt hello\n\"my file.txt\" two\\nlines\x04\xc2\n");
        let m = notes(&d);
        assert_eq!((m["a.txt"].as_str(), m["my file.txt"].as_str()), ("hello", "two\nlines"));
        fs::write(d.join("descript.ion"), "\u{feff}x.txt  bom comment\r\n\"y z\" q\r\n").unwrap();
        assert_eq!(notes(&d)["x.txt"], "bom comment");
        assert_eq!(notes(&d)["y z"], "q");
        set_note(&d, "x.txt", " \n ").unwrap();
        assert_eq!(notes(&d).len(), 1);
        set_note(&d, "y z", "").unwrap();
        assert!(!d.join("descript.ion").exists());
        fs::remove_dir_all(&d).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn comments_that_cannot_be_read_are_not_lost() {
        use std::os::windows::fs::OpenOptionsExt;
        let d = tmp("notes-locked");
        let file = d.join("descript.ion");
        set_note(&d, "a.txt", "hello").unwrap();
        fsops::set_attrs(&file, [None, None, Some(true), None]).unwrap();
        // another program has it open: others may write (2) and delete (4) it, not read it
        let lock = File::options().read(true).share_mode(2 | 4).open(&file).unwrap();
        assert!(set_note(&d, "b.txt", "new").is_err() && set_note(&d, "a.txt", "").is_err());
        drop(lock);
        assert_eq!(notes(&d)["a.txt"], "hello");
        set_note(&d, "b.txt", "new").unwrap();
        assert!(notes(&d).len() == 2 && fsops::get_attrs(&file)[2], "a hidden file stays hidden");
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn comments_of_several_lines_survive() {
        let d = tmp("notes-lines");
        // umlauts fit the plain set; a check mark forces UTF-16, where the line breaks must survive too
        set_note(&d, "ä.txt", "Zeile eins\nÖl zwei\n\nvier").unwrap();
        set_note(&d, "b.txt", "Häkchen ✓\nzweite").unwrap();
        // a single line with a backslash-n in it is kept as it is
        set_note(&d, "c.txt", "C:\\new").unwrap();
        let m = notes(&d);
        assert_eq!(m["ä.txt"], "Zeile eins\nÖl zwei\n\nvier");
        assert_eq!(m["b.txt"], "Häkchen ✓\nzweite");
        assert_eq!(m["c.txt"], "C:\\new");
        assert_eq!(m.len(), 3);
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn folder_diff() {
        let f = |v: &[(&str, u64, i64)]| v.iter().map(|(n, s, t)| (n.to_string(), *s, *t)).collect::<Vec<_>>();
        let l = f(&[("A.txt", 10, 100), ("b.txt", 5, 100), ("c.txt", 5, 100), ("d.txt", 5, 200), ("only.txt", 1, 1)]);
        let r = f(&[("a.TXT", 10, 101), ("B.txt", 6, 102), ("c.txt", 5, 300), ("d.txt", 5, 100), ("new.txt", 1, 1)]);
        let (ml, mr, same) = dir_diff(&l, &r);
        assert_eq!(ml, s(&["b.txt", "d.txt", "only.txt"]));
        assert_eq!(mr, s(&["B.txt", "c.txt", "new.txt"]));
        assert_eq!(same, vec![("A.txt".to_string(), "a.TXT".to_string())]);
    }

    #[test]
    fn syncing() {
        let d = tmp("sync");
        let st = stop();
        let (l, r) = (d.join("l"), d.join("r"));
        fs::create_dir_all(l.join("sub")).unwrap();
        fs::create_dir_all(&r).unwrap();
        let w = |side: &Path, n: &str, c: &str, t: u64| {
            fs::write(side.join(n), c).unwrap();
            touch(&side.join(n), t);
        };
        w(&l, "same.txt", "x", 1000);
        w(&r, "same.txt", "y", 1001);
        w(&l, "newl.txt", "x", 2000);
        w(&r, "newl.txt", "x", 1000);
        w(&l, "newr.txt", "x", 1000);
        w(&r, "newr.txt", "x", 2000);
        w(&l, "size.txt", "x", 1000);
        w(&r, "size.txt", "xx", 1000);
        w(&l, "OnlyL.txt", "x", 1000);
        w(&r, "onlyr.txt", "x", 1000);
        w(&l, "sub/x.txt", "x", 1000);
        let rows = sync_plan(&l, &r, true, &st).unwrap();
        let acts: Vec<(&str, u8)> = rows.iter().map(|x| (x.rel.as_str(), x.act)).collect();
        assert_eq!(
            acts,
            vec![
                ("newl.txt", 1),
                ("newr.txt", 2),
                ("OnlyL.txt", 1),
                ("onlyr.txt", 2),
                ("same.txt", 0),
                ("size.txt", 3),
                ("sub/x.txt", 1)
            ]
        );
        assert_eq!(rows[0].l, Some((1, 2000)));
        assert_eq!(rows[0].r, Some((1, 1000)));
        assert_eq!(rows[3].l, None);
        assert_eq!(sync_plan(&l, &r, false, &st).unwrap().len(), 6);
        let cancel: Stop = Arc::new(AtomicBool::new(true));
        assert!(sync_plan(&l, &r, true, &cancel).is_err());
        fs::remove_dir_all(&d).unwrap();
    }
}

#[cfg(test)]
mod note_tests {
    use super::*;

    #[test]
    fn comments_in_every_kind_of_file() {
        let d = std::env::temp_dir().join(format!("tp-notes-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        assert_eq!((DOS_80.chars().count(), DOS_850.chars().count()), (128, 128));
        assert_eq!(plain_enc("äß€", false), Some(vec![0xE4, 0xDF, 0x80]));
        assert_eq!(plain_enc("äß", true), Some(vec![0x84, 0xE1]));
        assert_eq!(plain_enc("€", true), None);
        let conf = |kind, dos| note_conf_set(NoteConf { kind, dos, both: true, carry: false });
        let file = |d: &Path| fs::read(d.join("descript.ion")).unwrap();
        // plain text, in the Windows and in the DOS character set
        conf(1, false);
        set_note(&d, "a.txt", "Größe ✓").unwrap();
        assert_eq!(file(&d), b"a.txt Gr\xF6\xDFe ?\n");
        conf(1, true);
        assert_eq!(notes(&d)["a.txt"], "Gr÷▀e ?");
        set_note(&d, "a.txt", "Größe").unwrap();
        assert_eq!(file(&d), b"a.txt Gr\x94\xE1e\n");
        // Unicode with its mark, both byte orders, and UTF-8
        conf(2, false);
        set_note(&d, "a.txt", "ä✓").unwrap();
        assert_eq!(file(&d)[..14], [0xFF, 0xFE, b'a', 0, b'.', 0, b't', 0, b'x', 0, b't', 0, b' ', 0]);
        assert_eq!(notes(&d)["a.txt"], "ä✓");
        conf(3, false);
        set_note(&d, "b c", "x").unwrap();
        assert_eq!(file(&d)[..4], [0xFE, 0xFF, 0, b'a']);
        assert_eq!((notes(&d)["a.txt"].as_str(), notes(&d)["b c"].as_str()), ("ä✓", "x"));
        conf(4, false);
        set_note(&d, "b c", "").unwrap();
        assert_eq!(file(&d), "\u{feff}a.txt ä✓\n".as_bytes());
        // plain text while it fits, Unicode when it has to be
        conf(5, false);
        set_note(&d, "a.txt", "ä").unwrap();
        assert_eq!(file(&d), b"a.txt \xE4\n");
        set_note(&d, "a.txt", "✓").unwrap();
        assert_eq!(file(&d)[..2], [0xFF, 0xFE]);
        conf(7, false);
        set_note(&d, "a.txt", "✓").unwrap();
        assert_eq!(file(&d)[..3], [0xEF, 0xBB, 0xBF]);
        // the other kind of file: lines that go on, and both files read together
        fs::write(d.join("files.bbs"), "A.TXT  from the bbs\nB.TXT  first\n   second\n").unwrap();
        assert_eq!((notes(&d)["a.txt"].as_str(), notes(&d)["B.TXT"].as_str()), ("✓", "first second"));
        conf(8, false);
        set_note(&d, "c.txt", "new").unwrap();
        assert!(fs::read_to_string(d.join("files.bbs")).unwrap().contains("c.txt new\n"));
        assert_eq!(notes(&d).len(), 4);
        note_conf_set(NoteConf { kind: 8, dos: false, both: false, carry: false });
        assert_eq!(notes(&d).len(), 3);
        // a comment taken away is gone from both files
        note_conf_set(NoteConf { kind: 5, dos: false, both: true, carry: false });
        set_note(&d, "B.TXT", "").unwrap();
        assert!(!notes(&d).contains_key("B.TXT"));
        // several lines: "\n" for each break, the mark behind
        fs::write(d.join("descript.ion"), b"m.txt one\\ntwo\x04\xC2\n").unwrap();
        assert_eq!(notes(&d)["m.txt"], "one\ntwo");
        fs::remove_dir_all(&d).unwrap();
    }
}
