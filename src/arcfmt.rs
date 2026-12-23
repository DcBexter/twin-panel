//! The compressed formats the crates read and write: XZ, BZIP2 and ZSTD, alone or around a TAR file,
//! and 7z with its passwords. Packing and reading stay streams, so memory does not grow with the archive.
use crate::pack::{self, tar_read, Kind, Out};
use std::fs;
use std::io::{self, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Mutex;
use std::time::SystemTime;

/// The most memory one XZ block may ask the decoder for, in KiB (256 MiB): a bomb with a huge
/// dictionary is refused instead of eating the memory.
const XZ_MEM_KB: u32 = 256 * 1024;

fn oe(e: impl ToString) -> io::Error {
    io::Error::other(e.to_string())
}

/// A decoder for the stream format `kind` names; gzip, XZ, BZIP2 or ZSTD.
fn decoder<'a>(kind: Kind, r: impl Read + 'a) -> io::Result<Box<dyn Read + 'a>> {
    Ok(match kind {
        Kind::Gz | Kind::Tgz => Box::new(flate2::read::MultiGzDecoder::new(r)),
        Kind::Xz | Kind::TarXz => Box::new(lzma_rust2::XzReader::new_mem_limit(r, true, XZ_MEM_KB)),
        Kind::Bz2 | Kind::TarBz2 => Box::new(bzip2::read::BzDecoder::new(r)),
        _ => Box::new(zstd::stream::read::Decoder::new(r)?),
    })
}

/// A single compressed file, decompressed into `w`; the bytes that came out.
pub fn single_read(kind: Kind, r: impl Read, w: &mut dyn Write) -> io::Result<u64> {
    io::copy(&mut decoder(kind, r)?, w)
}

/// A TAR file inside a compressed stream, read by the TAR reader of the packer.
pub fn tar_stream_read(kind: Kind, r: impl Read, out: &mut Out, stop: &AtomicBool) -> io::Result<()> {
    tar_read(&mut decoder(kind, r)?, out, stop)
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

fn seven_err(e: sevenz_rust2::Error) -> io::Error {
    use sevenz_rust2::Error as E;
    match e {
        E::PasswordRequired | E::MaybeBadPassword(_) => pack::need_pass(),
        E::Io(e, _) | E::FileOpen(e, _) => e,
        other => io::Error::new(io::ErrorKind::InvalidData, other.to_string()),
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

/// Every entry of a 7z file into `out`, with a link's target as the link. A password opens the
/// archive and its header.
pub fn seven_read(arc: &Path, pw: Option<&str>, out: &mut Out, stop: &AtomicBool) -> io::Result<()> {
    let file = fs::File::open(arc)?;
    let password = sevenz_rust2::Password::new(pw.unwrap_or(""));
    let mut ar = sevenz_rust2::ArchiveReader::new_with_memory_limit(file, password, SEVEN_MEM_KB).map_err(seven_err)?;
    ar.for_each_entries(|e, r| {
        pack::stopped(stop)?;
        let mode = seven_mode(e.windows_attributes);
        let time = seven_time(e.last_modified_date);
        if e.is_directory {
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
    .map_err(seven_err)
}

/// What a 7z file is written with: the method (0 LZMA2, 1 LZMA, 2 PPMd, 3 BZIP2), the level, and a
/// password that encrypts the data with AES-256 (and the header too when `hide` is set).
pub struct SevenOpt<'a> {
    pub how: u8,
    pub level: u8,
    pub pass: &'a str,
    pub hide: bool,
}

/// Writes `all` (the list the other writers take) as a 7z file. A copy at level 0.
pub fn seven_write(
    arc: &Path,
    all: &[(PathBuf, String, bool)],
    o: &SevenOpt,
    stop: &AtomicBool,
    note: &Mutex<String>,
) -> io::Result<()> {
    use sevenz_rust2::encoder_options::PpmdOptions;
    use sevenz_rust2::encoder_options::{AesEncoderOptions, Bzip2Options, EncoderOptions, Lzma2Options, LzmaOptions};
    use sevenz_rust2::{ArchiveEntry, ArchiveWriter, EncoderConfiguration, EncoderMethod, Password};
    let level = o.level.min(9) as u32;
    let mut methods = Vec::new();
    // the first method writes last, next to the file: the encryption wraps the compression
    if !o.pass.is_empty() {
        let aes = AesEncoderOptions::new(Password::new(o.pass));
        methods.push(EncoderConfiguration::new(EncoderMethod::AES256_SHA256).with_options(EncoderOptions::Aes(aes)));
    }
    methods.push(match (o.how, level) {
        (_, 0) => EncoderConfiguration::new(EncoderMethod::COPY),
        (1, l) => EncoderConfiguration::new(EncoderMethod::LZMA)
            .with_options(EncoderOptions::Lzma(LzmaOptions::from_level(l))),
        (2, l) => EncoderConfiguration::new(EncoderMethod::PPMD)
            .with_options(EncoderOptions::Ppmd(PpmdOptions::from_level(l))),
        (3, l) => EncoderConfiguration::new(EncoderMethod::BZIP2)
            .with_options(EncoderOptions::Bzip2(Bzip2Options::from_level(l))),
        (_, l) => EncoderConfiguration::new(EncoderMethod::LZMA2)
            .with_options(EncoderOptions::Lzma2(Lzma2Options::from_level(l))),
    });
    let mut w = ArchiveWriter::create(arc).map_err(seven_err)?;
    w.set_content_methods(methods);
    w.set_encrypt_header(o.hide);
    for (path, name, is_dir) in all {
        pack::stopped(stop)?;
        pack::say(note, path.display());
        let md = fs::symlink_metadata(path)?;
        if md.is_symlink() {
            let target = fs::read_link(path)?.to_string_lossy().into_owned();
            let entry = ArchiveEntry {
                has_windows_attributes: true,
                windows_attributes: 0x20 | UNIX_FLAG | ((S_IFLNK | 0o777) << 16),
                ..ArchiveEntry::new_file(name)
            };
            w.push_archive_entry(entry, Some(target.as_bytes())).map_err(seven_err)?;
        } else if *is_dir {
            w.push_archive_entry(ArchiveEntry::from_path(path, name.clone()), None::<&[u8]>).map_err(seven_err)?;
        } else {
            let entry = ArchiveEntry::from_path(path, name.clone());
            w.push_archive_entry(entry, Some(fs::File::open(path)?)).map_err(seven_err)?;
        }
    }
    w.finish().map(drop)
}

/// The format of a file by its first bytes, for a name that says nothing (or the wrong thing).
/// Gzip and XZ streams are looked into: a TAR file inside them makes them TGZ or TAR.XZ.
pub fn sniff(arc: &Path) -> Option<Kind> {
    let mut head = [0u8; 512];
    let n = fs::File::open(arc).ok()?.read(&mut head).ok()?;
    let b = &head[..n];
    let inner_tar = |k: Kind| {
        let mut block = [0u8; 262];
        let ok = decoder(k, fs::File::open(arc).ok()?).and_then(|mut d| d.read_exact(&mut block)).is_ok();
        Some(if ok && &block[257..262] == b"ustar" { tar_of(k) } else { k })
    };
    let at = |i: usize, m: &[u8]| b.get(i..i + m.len()) == Some(m);
    match b {
        _ if b.starts_with(b"PK\x03\x04") || b.starts_with(b"PK\x05\x06") => Some(Kind::Zip),
        _ if b.starts_with(b"7z\xBC\xAF\x27\x1C") => Some(Kind::Seven),
        _ if b.starts_with(b"Rar!\x1A\x07") => Some(Kind::Rar),
        _ if b.starts_with(&[0x60, 0xEA]) => Some(Kind::Arj),
        _ if at(2, b"-lh") && b.get(5) == Some(&b'-') => Some(Kind::Lha),
        _ if at(7, b"**ACE**") => Some(Kind::Ace),
        _ if at(257, b"ustar") => Some(Kind::Tar),
        _ if b.starts_with(&[0x1f, 0x8b]) => inner_tar(Kind::Gz),
        _ if b.starts_with(b"\xFD7zXZ\0") => inner_tar(Kind::Xz),
        _ if b.starts_with(b"BZh") && b.get(3).is_some_and(|c| (b'1'..=b'9').contains(c)) => inner_tar(Kind::Bz2),
        _ if b.starts_with(&[0x28, 0xB5, 0x2F, 0xFD]) => inner_tar(Kind::Zst),
        _ => None,
    }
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

/// Whether an extension is "z01" to "z99".
fn split_ext(e: &str) -> bool {
    e.len() == 3 && e.starts_with('z') && e[1..].bytes().all(|c| c.is_ascii_digit())
}

/// The parts of a split ZIP archive, in order: "x.zip.001", "x.zip.002" ... or "x.z01" ... "x.zip".
/// None when the file is not part of such a set.
pub fn split_parts(arc: &Path) -> Option<Vec<PathBuf>> {
    let base = arc.file_name()?.to_string_lossy().into_owned();
    let dir = arc.parent()?;
    let lower = base.to_lowercase();
    if let Some(stem) = lower.strip_suffix(".zip.001") {
        let orig = &base[..stem.len()];
        let parts: Vec<PathBuf> =
            (1..1000).map(|i| dir.join(format!("{orig}.zip.{i:03}"))).take_while(|p| p.is_file()).collect();
        return (parts.len() > 1).then_some(parts);
    }
    let (stem, ext) = lower.rsplit_once('.')?;
    if ext != "zip" && !split_ext(ext) {
        return None;
    }
    let orig = &base[..stem.len()];
    let mut parts: Vec<PathBuf> =
        (1..100).map(|i| dir.join(format!("{orig}.z{i:02}"))).take_while(|p| p.is_file()).collect();
    if parts.is_empty() {
        return None;
    }
    parts.push(dir.join(format!("{orig}.zip")));
    Some(parts)
}

/// The parts of a split archive joined into one file `out`.
pub fn join_parts(parts: &[PathBuf], out: &Path, stop: &AtomicBool) -> io::Result<()> {
    let mut w = BufWriter::new(fs::File::create(out)?);
    for p in parts {
        pack::stopped(stop)?;
        io::copy(&mut fs::File::open(p)?, &mut w)?;
    }
    w.flush()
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
}
