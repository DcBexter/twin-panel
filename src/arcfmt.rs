//! The compressed formats the crates read and write: XZ, BZIP2 and ZSTD, alone or around a TAR file,
//! and 7z with its passwords. Packing and reading stay streams, so memory does not grow with the archive.
use crate::pack::{self, oe, tar_read, Kind, Out};
use crate::raw::Raw;
use sevenz_rust2::{ArchiveEntry, ArchiveWriter, EncoderConfiguration, SourceReader};
use std::fs;
use std::io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Mutex;
use std::time::SystemTime;

/// The most memory one XZ block may ask the decoder for, in KiB (256 MiB): a bomb with a huge
/// dictionary is refused instead of eating the memory.
const XZ_MEM_KB: u32 = 256 * 1024;

/// A decoder for the stream format `kind` names; gzip, XZ, BZIP2 or ZSTD. A plain TAR file is read as it is.
pub fn decoder<'a>(kind: Kind, r: impl Read + 'a) -> io::Result<Box<dyn Read + 'a>> {
    Ok(match kind {
        Kind::Gz | Kind::Tgz => Box::new(flate2::read::MultiGzDecoder::new(r)),
        Kind::Xz | Kind::TarXz => Box::new(lzma_rust2::XzReader::new_mem_limit(r, true, XZ_MEM_KB)),
        // several streams behind each other are one file: the parallel packers write them that way
        Kind::Bz2 | Kind::TarBz2 => Box::new(bzip2::read::MultiBzDecoder::new(r)),
        Kind::Tar => Box::new(r),
        _ => Box::new(zstd::stream::read::Decoder::new(r)?),
    })
}

/// A single compressed file, decompressed into `w`; the bytes that came out.
pub fn single_read(kind: Kind, r: impl Read, w: &mut dyn Write) -> io::Result<u64> {
    io::copy(&mut decoder(kind, r)?, w)
}

/// A TAR file inside a compressed stream, read by the TAR reader of the packer.
pub fn tar_stream_read(kind: Kind, r: impl Read, out: &mut Out) -> io::Result<()> {
    tar_read(&mut decoder(kind, r)?, out)
}

/// Writes into a compressed stream of `kind` at `level` (0 to 9); `f` writes the bytes, then the
/// stream is finished and the file flushed. A failure leaves a half file, which the caller removes.
pub fn write_stream(
    kind: Kind,
    file: BufWriter<fs::File>,
    level: u8,
    f: &mut dyn FnMut(&mut dyn Write) -> io::Result<()>,
) -> io::Result<()> {
    let level = level.min(9) as u32;
    let mut file = match kind {
        Kind::Tar => {
            let mut w = file;
            f(&mut w)?;
            w
        }
        Kind::Gz | Kind::Tgz => {
            let mut w = flate2::write::GzEncoder::new(file, flate2::Compression::new(level));
            f(&mut w)?;
            w.finish()?
        }
        Kind::Xz | Kind::TarXz => {
            let mut w = lzma_rust2::XzWriter::new(file, lzma_rust2::XzOptions::with_preset(level)).map_err(oe)?;
            f(&mut w)?;
            w.finish().map_err(oe)?
        }
        Kind::Bz2 | Kind::TarBz2 => {
            let mut w = bzip2::write::BzEncoder::new(file, bzip2::Compression::new(level.max(1)));
            f(&mut w)?;
            w.finish()?
        }
        _ => {
            let mut w = zstd::stream::write::Encoder::new(file, zstd_level(level))?;
            f(&mut w)?;
            w.finish()?
        }
    };
    file.flush()
}

/// The zstd level for a level of 0 to 9: 1 for the fastest, 19 for the smallest.
fn zstd_level(level: u32) -> i32 {
    1 + 2 * level.min(9) as i32
}

/// The most memory a 7z archive may ask the reader for, in KiB (512 MiB).
const SEVEN_MEM_KB: usize = 512 * 1024;

/// The 7-Zip way to keep a Unix mode: flagged in the attributes' high 16 bits (see `ArchiveEntry::from_path`).
const UNIX_FLAG: u32 = 0x8000;
const S_IFMT: u32 = 0o170000;
const S_IFLNK: u32 = 0o120000;

pub fn seven_err(e: sevenz_rust2::Error) -> io::Error {
    use sevenz_rust2::Error as E;
    match e {
        E::PasswordRequired | E::MaybeBadPassword(_) => pack::need_pass(),
        E::Io(e, _) | E::FileOpen(e, _) => e,
        E::MaxMemLimited { .. } => io::Error::new(io::ErrorKind::InvalidData, "7z: the archive needs too much memory"),
        E::UnsupportedCompressionMethod(m) => {
            io::Error::new(io::ErrorKind::InvalidData, format!("7z: unknown compression method: {m}"))
        }
        E::Unsupported(_) | E::UnsupportedVersion { .. } | E::ExternalUnsupported => {
            io::Error::new(io::ErrorKind::InvalidData, "7z: the archive uses something this program cannot read")
        }
        // the library names what it stumbled over in the words of its code
        _ => pack::bad("7z"),
    }
}

/// The Unix mode of an entry, when its attributes carry one.
fn seven_mode(attr: u32) -> Option<u32> {
    (attr & UNIX_FLAG != 0).then_some(attr >> 16)
}

/// The time of an entry as the ZIP-side copy keeps it.
fn seven_time(t: sevenz_rust2::NtTime) -> Option<zip::DateTime> {
    let d = SystemTime::from(t).duration_since(SystemTime::UNIX_EPOCH).ok()?;
    pack::stamp(d.as_secs() as i64)
}

/// A file from a place on: the archive behind the program of a self-extracting file.
pub struct Behind {
    f: fs::File,
    pub at: u64,
}

impl Read for Behind {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        self.f.read(b)
    }
}

impl Seek for Behind {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let to = match to {
            SeekFrom::Start(n) => SeekFrom::Start(self.at.saturating_add(n)),
            other => other,
        };
        self.f.seek(to)?.checked_sub(self.at).ok_or_else(|| io::ErrorKind::InvalidInput.into())
    }
}

const SEVEN_SIG: &[u8; 6] = b"7z\xBC\xAF\x27\x1C";

/// How far into a program its archive is looked for: the unpacking part in front is far smaller.
const SFX_MAX: u64 = 8 << 20;

/// A 7z file for reading, from its signature on.
pub fn seven_open(arc: &Path) -> io::Result<Behind> {
    let mut f = fs::File::open(arc)?;
    let mut head = Vec::new();
    (&mut f).take(32).read_to_end(&mut head)?;
    if !head.starts_with(SEVEN_SIG) {
        (&mut f).take(SFX_MAX).read_to_end(&mut head)?;
    }
    let at = seven_at(&head).unwrap_or(0) as u64;
    f.seek(SeekFrom::Start(at))?;
    Ok(Behind { f, at })
}

/// Where a 7z file begins in `b`: its signature, with a header whose check sum is right.
fn seven_at(b: &[u8]) -> Option<usize> {
    let whole = |i: &usize| {
        let h = &b[*i..*i + 32];
        h.starts_with(SEVEN_SIG) && crc32fast::hash(&h[12..]) == u32::from_le_bytes([h[8], h[9], h[10], h[11]])
    };
    (0..b.len().saturating_sub(31)).find(|i| b[*i] == b'7' && whole(i))
}

/// Every entry of a 7z file into `out`, with a link's target as the link. A password opens the
/// archive and its header.
pub fn seven_read(arc: &Path, pw: Option<&str>, out: &mut Out) -> io::Result<()> {
    let password = sevenz_rust2::Password::new(pw.unwrap_or(""));
    let mut ar = sevenz_rust2::ArchiveReader::new_with_memory_limit(seven_open(arc)?, password, SEVEN_MEM_KB)
        .map_err(seven_err)?;
    ar.for_each_entries(|e, r| {
        let mode = seven_mode(e.windows_attributes);
        let time = seven_time(e.last_modified_date);
        // such an entry only says that a file of an older archive is gone
        if e.is_anti_item {
        } else if e.is_directory {
            out.dir(&e.name, time, mode.map_or(0o755, |m| m & 0o777))?;
        } else if mode.is_some_and(|m| m & S_IFMT == S_IFLNK) {
            let mut target = String::new();
            r.take(4096).read_to_string(&mut target)?;
            out.link(&e.name, &target, time)?;
        } else {
            out.file_m(&e.name, time, mode.map_or(0o644, |m| m & 0o777))?;
            io::copy(r, out)?;
        }
        Ok(true)
    })
    .map_err(|e| {
        // a wrong password shows only in what comes out, where the data was not packed
        match pw.is_some() && format!("{e:?}").contains("ChecksumVerificationFailed") {
            true => pack::need_pass(),
            false => seven_err(e),
        }
    })
}

/// What a 7z file is written with: the method (0 LZMA2, 1 LZMA, 2 PPMd, 3 BZIP2), the level (0 = stored),
/// and a password that encrypts the data with AES-256 (and the names too when `hide` is set).
pub struct SevenOpt<'a> {
    pub how: u8,
    pub level: u8,
    pub pass: &'a str,
    pub hide: bool,
}

/// A 7z writer set up for these options.
pub fn seven_writer<W: Write + Seek>(w: W, o: &SevenOpt) -> io::Result<ArchiveWriter<W>> {
    use sevenz_rust2::encoder_options::{
        AesEncoderOptions, Bzip2Options, EncoderOptions, Lzma2Options, LzmaOptions, PpmdOptions,
    };
    use sevenz_rust2::EncoderMethod as M;
    let l = o.level.min(9) as u32;
    let mut methods = Vec::new();
    // the first method writes last, next to the file: the encryption wraps the compression
    if !o.pass.is_empty() {
        let aes = AesEncoderOptions::new(sevenz_rust2::Password::new(o.pass));
        methods.push(EncoderConfiguration::new(M::AES256_SHA256).with_options(aes.into()));
    }
    methods.push(match (o.how, l) {
        (_, 0) => EncoderConfiguration::new(M::COPY),
        (1, l) => EncoderConfiguration::new(M::LZMA).with_options(EncoderOptions::Lzma(LzmaOptions::from_level(l))),
        (2, l) => EncoderConfiguration::new(M::PPMD).with_options(PpmdOptions::from_level(l).into()),
        (3, l) => EncoderConfiguration::new(M::BZIP2).with_options(Bzip2Options::from_level(l).into()),
        (_, l) => EncoderConfiguration::new(M::LZMA2).with_options(Lzma2Options::from_level(l).into()),
    });
    let mut w = ArchiveWriter::new(w).map_err(seven_err)?;
    w.set_content_methods(methods);
    w.set_encrypt_header(o.hide);
    Ok(w)
}

/// Where the bytes of a new 7z entry come from.
pub enum From7 {
    Nothing,
    File(PathBuf),
    Text(String),
    /// a stretch of a file: an entry of the stored ZIP copy
    Part(PathBuf, u64, u64),
}

/// Reads its source from the first byte asked for on: thousands of files are not all open at once.
struct Feed<'a> {
    from: From7,
    /// its name in the archive
    name: String,
    r: Option<Box<dyn Read>>,
    stop: &'a AtomicBool,
    note: &'a Mutex<String>,
}

impl Feed<'_> {
    fn open(&self) -> io::Result<Box<dyn Read>> {
        Ok(match &self.from {
            From7::Nothing => Box::new(io::empty()),
            From7::Text(t) => Box::new(io::Cursor::new(t.clone())),
            From7::File(p) => {
                crate::extra::say(self.note, p.display());
                Box::new(BufReader::new(fs::File::open(p)?))
            }
            From7::Part(p, at, len) => {
                crate::extra::say(self.note, &self.name);
                let mut f = fs::File::open(p)?;
                f.seek(SeekFrom::Start(*at))?;
                Box::new(BufReader::new(f.take(*len)))
            }
        })
    }
}

impl Read for Feed<'_> {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        pack::flowing(self.stop)?;
        if self.r.is_none() {
            self.r = Some(self.open()?);
        }
        let n = self.r.as_mut().map_or(Ok(0), |r| r.read(b))?;
        if n == 0 {
            // the file at its end is closed again
            self.r = Some(Box::new(io::empty()));
        }
        Ok(n)
    }
}

/// So much data shares one block: small files pack better together, and changing one of them
/// later packs no more than this again.
const SOLID: u64 = 64 << 20;

/// Appends entries to a 7z file, in blocks of `SOLID` bytes.
pub fn seven_push<W: Write + Seek>(
    w: &mut ArchiveWriter<W>,
    all: Vec<(ArchiveEntry, From7)>,
    stop: &AtomicBool,
    note: &Mutex<String>,
) -> io::Result<()> {
    let (mut es, mut rs, mut sum) = (Vec::new(), Vec::new(), 0);
    for (e, from) in all {
        if matches!(from, From7::Nothing) {
            w.push_archive_entry(e, None::<&[u8]>).map_err(seven_err)?;
            continue;
        }
        sum += e.size;
        rs.push(SourceReader::new(Feed { from, name: e.name.clone(), r: None, stop, note }));
        es.push(e);
        if sum >= SOLID {
            sum = 0;
            w.push_archive_entries(std::mem::take(&mut es), std::mem::take(&mut rs)).map_err(seven_err)?;
        }
    }
    if !es.is_empty() {
        w.push_archive_entries(es, rs).map_err(seven_err)?;
    }
    Ok(())
}

/// The entry for a file, folder or link on the disk, and where its bytes come from.
pub fn seven_item(path: &Path, name: &str) -> io::Result<(ArchiveEntry, From7)> {
    let md = fs::symlink_metadata(path)?;
    if md.is_symlink() {
        let target = fs::read_link(path)?.text();
        let e = ArchiveEntry {
            size: target.len() as u64,
            has_windows_attributes: true,
            windows_attributes: 0x20 | UNIX_FLAG | ((S_IFLNK | 0o777) << 16),
            ..ArchiveEntry::new_file(name)
        };
        return Ok((e, From7::Text(target)));
    }
    let len = if md.is_dir() { 0 } else { md.len() };
    // when a file was last looked at is nobody's business
    let e = ArchiveEntry {
        has_access_date: false,
        has_stream: len > 0,
        size: len,
        ..ArchiveEntry::from_path(path, name.into())
    };
    Ok((e, if len > 0 { From7::File(path.to_path_buf()) } else { From7::Nothing }))
}

/// The format of a file by its first bytes, for a name that says nothing (or the wrong thing).
/// Compressed streams are looked into: a TAR file inside makes them TGZ, TAR.XZ and so on.
pub fn sniff(arc: &Path) -> Option<Kind> {
    let mut b = Vec::new();
    fs::File::open(arc).ok()?.take(512).read_to_end(&mut b).ok()?;
    let inner_tar = |k: Kind| {
        let mut block = [0u8; 512];
        let ok = decoder(k, fs::File::open(arc).ok()?).and_then(|mut d| d.read_exact(&mut block)).is_ok();
        Some(if ok && pack::is_tar(&block) { tar_of(k) } else { k })
    };
    let at = |i: usize, m: &[u8]| b.get(i..i + m.len()) == Some(m);
    match &b[..] {
        // the last two: an empty ZIP file, and the first part of a split one
        b if [*b"PK\x03\x04", *b"PK\x05\x06", *b"PK\x07\x08"].iter().any(|s| b.starts_with(s)) => Some(Kind::Zip),
        b if b.starts_with(SEVEN_SIG) => Some(Kind::Seven),
        b if b.starts_with(b"Rar!\x1A\x07") => Some(Kind::Rar),
        [0x60, 0xEA, ..] => Some(Kind::Arj),
        b if at(2, b"-lh") && b.get(6) == Some(&b'-') => Some(Kind::Lha),
        _ if at(7, b"**ACE**") => Some(Kind::Ace),
        [0x1f, 0x8b, ..] => inner_tar(Kind::Gz),
        b if b.starts_with(b"\xFD7zXZ\0") => inner_tar(Kind::Xz),
        b if b.starts_with(b"BZh") && b.get(3).is_some_and(|c| (b'1'..=b'9').contains(c)) => inner_tar(Kind::Bz2),
        [0x28, 0xB5, 0x2F, 0xFD, ..] => inner_tar(Kind::Zst),
        // cabinet, Debian package and RPM package
        b if [&b"MSCF\0\0\0\0"[..], b"!<arch>\n", b"\xED\xAB\xEE\xDB"].iter().any(|s| b.starts_with(s)) => {
            Some(Kind::Sys)
        }
        b if <&[u8; 512]>::try_from(b).is_ok_and(pack::is_tar) => Some(Kind::Tar),
        _ => None,
    }
}

/// The archive behind a program that unpacks itself.
pub fn sniff_program(arc: &Path) -> Option<Kind> {
    let mut b = Vec::new();
    let mut f = fs::File::open(arc).ok()?;
    (&mut f).take(4).read_to_end(&mut b).ok()?;
    if ![&b"MZ"[..], b"\x7fELF", b"#!"].iter().any(|s| b.starts_with(s)) {
        return None;
    }
    if zip::ZipArchive::new(BufReader::new(&f)).is_ok_and(|z| !z.is_empty()) {
        return Some(Kind::Zip);
    }
    f.seek(SeekFrom::Start(0)).ok()?;
    b.clear();
    f.take(SFX_MAX).read_to_end(&mut b).ok()?;
    if seven_at(&b).is_some() {
        return Some(Kind::Seven);
    }
    b.windows(7).any(|w| w == b"Rar!\x1A\x07\x00" || w == b"Rar!\x1A\x07\x01").then_some(Kind::Rar)
}

/// The TAR kind of a compressed stream kind.
fn tar_of(k: Kind) -> Kind {
    match k {
        Kind::Gz => Kind::Tgz,
        Kind::Xz => Kind::TarXz,
        Kind::Bz2 => Kind::TarBz2,
        _ => Kind::TarZst,
    }
}

/// The parts of a split archive, in order: "x.7z.001", "x.7z.002" ... (a plain cut), or the ZIP way
/// "x.z01", "x.z02" ... "x.zip". None when the file is not part of such a set.
pub fn split_parts(arc: &Path) -> Option<Vec<PathBuf>> {
    let base = arc.file_name()?.to_str()?;
    let (stem, ext) = base.rsplit_once('.')?;
    // the parts have the case of the first one: "x.ZIP" goes with "x.Z01"
    let z = if ext.starts_with('Z') { 'Z' } else { 'z' };
    let there = |name: String| Some(arc.with_file_name(name)).filter(|p| p.is_file());
    if ext == "001" {
        let parts: Vec<PathBuf> = (1..).map_while(|i| there(format!("{stem}.{i:03}"))).collect();
        return (parts.len() > 1).then_some(parts);
    }
    let numbered = ext.len() > 2 && ext[1..].bytes().all(|c| c.is_ascii_digit()) && ext.starts_with(['z', 'Z']);
    if !numbered && !ext.eq_ignore_ascii_case("zip") {
        return None;
    }
    let mut parts: Vec<PathBuf> = (1..).map_while(|i| there(format!("{stem}.{z}{i:02}"))).collect();
    if parts.is_empty() {
        return None;
    }
    parts.push(there(format!("{stem}.{z}ip")).or_else(|| there(format!("{stem}.{z}IP")))?);
    Some(parts)
}

/// The parts of a split archive joined into one file `out`.
pub fn join_parts(parts: &[PathBuf], out: &Path, stop: &AtomicBool, note: &Mutex<String>) -> io::Result<()> {
    let mut w = BufWriter::new(fs::File::create(out)?);
    let mut starts = Vec::new();
    let mut at = 0;
    for p in parts {
        pack::stopped(stop)?;
        crate::extra::say(note, p.display());
        starts.push(at);
        at += io::copy(&mut fs::File::open(p)?, &mut w)?;
    }
    w.flush()?;
    drop(w);
    // the ZIP way counts places from the start of each part
    if parts.last().is_some_and(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("zip"))) {
        one_disk(out, &starts, at)?;
    }
    Ok(())
}

fn n16(b: &[u8], at: usize) -> u64 {
    b.get(at..at + 2).map_or(0, |b| u16::from_le_bytes([b[0], b[1]]) as u64)
}

fn n32(b: &[u8], at: usize) -> u64 {
    b.get(at..at + 4).map_or(0, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as u64)
}

fn n64(b: &[u8], at: usize) -> u64 {
    n32(b, at) | n32(b, at + 4) << 32
}

const B16: u64 = 0xFFFF;
const B32: u64 = 0xFFFF_FFFF;

/// Gives the joined parts of a split ZIP file (`starts` says where each began) a directory with
/// places in the whole file.
fn one_disk(zip: &Path, starts: &[u64], len: u64) -> io::Result<()> {
    let broken = || io::Error::new(io::ErrorKind::InvalidData, "ZIP: a part is missing or damaged");
    let mut f = fs::File::options().read(true).write(true).open(zip)?;
    // the end record, and in front of it the one for big archives and its signpost
    let mut tail = Vec::new();
    f.seek(SeekFrom::Start(len.saturating_sub(B16 + 22 + 20)))?;
    f.read_to_end(&mut tail)?;
    let end = tail.windows(4).rposition(|w| w == b"PK\x05\x06").ok_or_else(broken)?;
    let e = &tail[end..];
    let (mut disk, mut count, mut size, mut at) = (n16(e, 6), n16(e, 10), n32(e, 12), n32(e, 16));
    let comment = e.get(22..22 + n16(e, 20) as usize).unwrap_or_default().to_vec();
    if end >= 20 && tail[end - 20..].starts_with(b"PK\x06\x07") {
        let post = &tail[end - 20..end];
        let place = starts.get(n32(post, 4) as usize).and_then(|s| s.checked_add(n64(post, 8))).ok_or_else(broken)?;
        let mut big = [0u8; 56];
        f.seek(SeekFrom::Start(place))?;
        f.read_exact(&mut big)?;
        (disk, count, size, at) = (n32(&big, 20), n64(&big, 32), n64(&big, 40), n64(&big, 48));
    }
    let at = starts.get(disk as usize).and_then(|s| s.checked_add(at)).filter(|a| *a <= len).ok_or_else(broken)?;
    if size > len - at {
        return Err(broken());
    }
    let mut dir = vec![0; size as usize];
    f.seek(SeekFrom::Start(at))?;
    f.read_exact(&mut dir)?;
    let mut new = Vec::with_capacity(dir.len());
    let mut rest = &dir[..];
    for _ in 0..count {
        rest = one_disk_entry(rest, starts, &mut new).ok_or_else(broken)?;
    }
    f.set_len(at)?;
    f.seek(SeekFrom::Start(at))?;
    f.write_all(&new)?;
    let size = new.len() as u64;
    let mut out = Vec::new();
    if count >= B16 || size >= B32 || at >= B32 {
        out.extend(b"PK\x06\x06");
        out.extend(44u64.to_le_bytes());
        out.extend([45, 0, 45, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        [count, count, size, at].iter().for_each(|n| out.extend(n.to_le_bytes()));
        out.extend(b"PK\x06\x07\0\0\0\0");
        out.extend((at + size).to_le_bytes());
        out.extend(1u32.to_le_bytes());
    }
    out.extend(b"PK\x05\x06\0\0\0\0");
    [count, count].iter().for_each(|n| out.extend(((*n).min(B16) as u16).to_le_bytes()));
    [size, at].iter().for_each(|n| out.extend(((*n).min(B32) as u32).to_le_bytes()));
    out.extend((comment.len() as u16).to_le_bytes());
    out.extend(comment);
    f.write_all(&out)
}

/// The field for big files holds only the numbers that did not fit.
fn big_numbers(field: &[u8], nums: [&mut u64; 3], disk: &mut u64) {
    let mut i = 4;
    for v in nums {
        if *v == B32 {
            *v = n64(field, i);
            i += 8;
        }
    }
    if *disk == B16 {
        *disk = n32(field, i);
    }
}

/// One entry of the directory with its place in the whole file; what follows it comes back.
fn one_disk_entry<'a>(d: &'a [u8], starts: &[u64], new: &mut Vec<u8>) -> Option<&'a [u8]> {
    let (name, extra, note) = (n16(d, 28) as usize, n16(d, 30) as usize, n16(d, 32) as usize);
    let (head, body) = (d.get(..46)?, d.get(46..)?);
    if !head.starts_with(b"PK\x01\x02") || body.len() < name + extra + note {
        return None;
    }
    let (mut size, mut packed, mut disk, mut at) = (n32(head, 24), n32(head, 20), n16(head, 34), n32(head, 42));
    let mut keep = Vec::new();
    let mut x = &body[name..name + extra];
    while x.len() >= 4 {
        let n = (4 + n16(x, 2) as usize).min(x.len());
        if n16(x, 0) != 1 {
            keep.extend(&x[..n]);
        } else {
            big_numbers(&x[..n], [&mut size, &mut packed, &mut at], &mut disk);
        }
        x = &x[n..];
    }
    let at = starts.get(disk as usize)?.checked_add(at)?;
    let big: Vec<u8> = [size, packed, at].iter().filter(|v| **v >= B32).flat_map(|v| v.to_le_bytes()).collect();
    if !big.is_empty() {
        keep.extend([1, 0, big.len() as u8, 0]);
        keep.extend(big);
    }
    let from = new.len();
    new.extend(head);
    let mut put = |i: usize, b: &[u8]| new[from + i..from + i + b.len()].copy_from_slice(b);
    put(20, &(packed.min(B32) as u32).to_le_bytes());
    put(24, &(size.min(B32) as u32).to_le_bytes());
    put(30, &(keep.len() as u16).to_le_bytes());
    put(34, &[0, 0]);
    put(42, &(at.min(B32) as u32).to_le_bytes());
    new.extend(&body[..name]);
    new.extend(keep);
    new.extend(&body[name + extra..name + extra + note]);
    Some(&body[name + extra + note..])
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::BufReader;

    #[test]
    fn every_stream_format_comes_back_as_it_went_in() {
        let d = std::env::temp_dir().join(format!("tp-arcfmt-{}", std::process::id()));
        fs::create_dir_all(&d).unwrap();
        let text = b"the same words again and again ".repeat(400);
        for kind in [Kind::Xz, Kind::Bz2, Kind::Zst] {
            let p = d.join("x.bin");
            let file = BufWriter::new(fs::File::create(&p).unwrap());
            write_stream(kind, file, 6, &mut |w| w.write_all(&text)).unwrap();
            let mut back = Vec::new();
            single_read(kind, BufReader::new(fs::File::open(&p).unwrap()), &mut back).unwrap();
            assert_eq!(back, text, "{kind:?}");
        }
        let _ = fs::remove_dir_all(&d);
    }

    /// Names and texts of an archive, as the lists see it.
    fn list(arc: &Path, conf: &pack::Conf) -> Vec<String> {
        let (stop, note) = (AtomicBool::new(false), Mutex::new(String::new()));
        let mut ar =
            zip::ZipArchive::new(fs::File::open(pack::prepare(arc, conf, &stop, &note).unwrap()).unwrap()).unwrap();
        (0..ar.len())
            .map(|i| {
                let (mut f, mut text) = (ar.by_index(i).unwrap(), String::new());
                f.read_to_string(&mut text).unwrap();
                format!("{}={text}", f.name().unwrap())
            })
            .collect()
    }

    #[test]
    fn split_and_self_extracting_archives_are_read() {
        let t = tempfile::tempdir().unwrap();
        let p = |n: &str| t.path().join(n);
        let conf = pack::Conf { temp: Some(p("tmp")), rig: true, ..Default::default() };
        let (long, want) = ("long ".repeat(200), "short");
        let make = |arc: &Path, kind: Kind| {
            fs::write(p("a.txt"), want).unwrap();
            fs::write(p("b.txt"), &long).unwrap();
            let add = pack::items(&[p("a.txt"), p("b.txt")], true, true, false, false).unwrap();
            let c = crate::arcedit::Change { add, ..Default::default() };
            let how = crate::fsops::ZipOpt { level: Some(0), ..Default::default() };
            crate::arcedit::change((arc, kind), &conf, &c, &how, &AtomicBool::new(false), &Mutex::default()).unwrap();
            fs::read(arc).unwrap()
        };
        let all = [format!("a.txt={want}"), format!("b.txt={long}")];

        // a plain cut: x.7z.001, x.7z.002, x.7z.003; the content tells the format of a name that does not
        let raw = make(&p("x.7z"), Kind::Seven);
        for (n, part) in raw.chunks(raw.len() / 3 + 1).enumerate() {
            fs::write(p(&format!("cut.7z.{:03}", n + 1)), part).unwrap();
            fs::write(p(&format!("cut.{:03}", n + 1)), part).unwrap();
        }
        assert_eq!(list(&p("cut.7z.001"), &conf), all);
        assert_eq!(list(&p("cut.001"), &conf), all);
        assert!(!crate::arcedit::changes(&p("cut.7z.001"), &conf) && crate::arcedit::changes(&p("x.7z"), &conf));

        // the ZIP way: each place counts from the start of its part
        let raw = make(&p("x.zip"), Kind::Zip);
        let find = |sig: &[u8], from: usize| from + raw[from..].windows(4).position(|w| w == sig).unwrap();
        let (dir, end) = (find(b"PK\x01\x02", 0), find(b"PK\x05\x06", 0));
        // the cut goes through the data of the second file
        let cut = find(b"PK\x03\x04", 4) + 100;
        let mut last = raw[cut..].to_vec();
        last[end - cut + 4..end - cut + 8].copy_from_slice(&[1, 0, 1, 0]);
        last[end - cut + 16..end - cut + 20].copy_from_slice(&((dir - cut) as u32).to_le_bytes());
        fs::write(p("cut.z01"), &raw[..cut]).unwrap();
        fs::write(p("cut.zip"), &last).unwrap();
        assert_eq!(list(&p("cut.zip"), &conf), all);
        // a part that is gone is an error, not half an archive
        fs::write(p("lost.zip"), &last).unwrap();
        let res = pack::prepare(&p("lost.zip"), &conf, &AtomicBool::new(false), &Mutex::default());
        assert!(res.is_err());

        // a program in front of the archive
        for (kind, name) in [(Kind::Zip, "x.zip"), (Kind::Seven, "x.7z")] {
            let exe = p(&format!("{name}.exe"));
            fs::write(&exe, [&b"MZ"[..], &[7; 5000], &fs::read(p(name)).unwrap()].concat()).unwrap();
            assert_eq!(conf.kind_at(&exe), Some(kind), "{name}");
            assert_eq!(list(&exe, &conf), all, "{name}");
            assert!(!crate::arcedit::changes(&exe, &conf));
        }
        fs::write(p("plain.exe"), [&b"MZ"[..], &[7; 5000]].concat()).unwrap();
        assert_eq!(conf.kind_at(&p("plain.exe")), None);
    }

    #[test]
    fn formats_are_told_by_their_content() {
        let t = tempfile::tempdir().unwrap();
        let p = |n: &str| t.path().join(n);
        let conf = pack::Conf { temp: Some(p("tmp")), rig: true, ..Default::default() };
        fs::write(p("a.txt"), "text").unwrap();
        for kind in [
            Kind::Zip,
            Kind::Seven,
            Kind::Tar,
            Kind::Tgz,
            Kind::TarXz,
            Kind::TarBz2,
            Kind::TarZst,
            Kind::Gz,
            Kind::Xz,
            Kind::Bz2,
            Kind::Zst,
        ] {
            let arc = p(&format!("{kind:?}"));
            let c = crate::arcedit::Change { add: vec![(p("a.txt"), "a.txt".into(), false)], ..Default::default() };
            let how = Default::default();
            crate::arcedit::change((&arc, kind), &conf, &c, &how, &AtomicBool::new(false), &Mutex::default()).unwrap();
            assert_eq!(sniff(&arc), Some(kind));
        }
        assert_eq!((sniff(&p("a.txt")), conf.kind_at(&p("a.txt"))), (None, None));
        // a dictionary beyond all reason is refused before it takes the memory
        let mut raw = Vec::new();
        let mut w = lzma_rust2::XzWriter::new(&mut raw, lzma_rust2::XzOptions::with_preset(0)).unwrap();
        w.write_all(b"x").unwrap();
        w.finish().unwrap();
        assert!(single_read(Kind::Xz, &raw[..], &mut io::sink()).is_ok());
        // its size is a byte of the block header, 36 = 1 GB; the check sum of the header follows
        let head = 12..12 + (raw[12] as usize + 1) * 4 - 4;
        raw[16] = 36;
        let sum = crc32fast::hash(&raw[head.clone()]).to_le_bytes();
        raw[head.end..head.end + 4].copy_from_slice(&sum);
        assert!(single_read(Kind::Xz, &raw[..], &mut io::sink()).is_err());
    }
}
