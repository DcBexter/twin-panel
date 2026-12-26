//! Archives beside the plain ZIP file: own readers and writers for TAR, GZ, ARJ and LZH, the
//! system's archive tool, and the packer programs the settings name. Whatever is read becomes one
//! stored ZIP in the temp folder first, so that lists, the viewer and unpacking know a single format.
use crate::raw::{self, Raw};
use std::collections::HashMap;
use std::fs;
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf, MAIN_SEPARATOR};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, SystemTime};
use zip::write::SimpleFileOptions;

use crate::arcedit::{Change, Clash};
use crate::fsops::ZipOpt;

pub fn oe<E: ToString>(e: E) -> io::Error {
    io::Error::other(e.to_string())
}

pub fn bad(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("{what}: damaged archive"))
}

/// Something the own code cannot do: the packer program gets its turn.
pub fn cannot(what: impl ToString) -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported, what.to_string())
}

const NEED: &str = "password needed";

pub fn need_pass() -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, NEED)
}

/// True when the archive could be read with a (different) password.
pub fn wants_pass(e: &io::Error) -> bool {
    e.kind() == io::ErrorKind::PermissionDenied && e.to_string() == NEED
}

pub fn stopped(stop: &AtomicBool) -> io::Result<()> {
    match stop.load(Ordering::Relaxed) {
        true => Err(io::ErrorKind::Interrupted.into()),
        false => Ok(()),
    }
}

/// The same check inside a stream of data. "Interrupted" would mean "try again" to the loops there, for ever.
pub fn flowing(stop: &AtomicBool) -> io::Result<()> {
    stopped(stop).map_err(|_| oe("cancelled"))
}

/// What a run says that was stopped, whatever its streams made of it.
pub fn or_stopped<T>(stop: &AtomicBool, r: io::Result<T>) -> io::Result<T> {
    r.or_else(|e| stopped(stop).and(Err(e)))
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Zip,
    Arj,
    Lha,
    Rar,
    Seven,
    Ace,
    Uc2,
    Tar,
    Gz,
    Tgz,
    /// XZ, BZIP2 and ZSTD: one file, or with a TAR file inside (`TarXz` and so on)
    Xz,
    Bz2,
    Zst,
    TarXz,
    TarBz2,
    TarZst,
    /// further formats the system's archive tool reads
    Sys,
    /// a line of the table of further packers
    Row(usize),
}

impl Kind {
    /// A TAR file, plain or packed.
    pub fn is_tar(self) -> bool {
        matches!(self, Kind::Tar | Kind::Tgz | Kind::TarXz | Kind::TarBz2 | Kind::TarZst)
    }

    /// One packed file without a list of names.
    pub fn is_single(self) -> bool {
        matches!(self, Kind::Gz | Kind::Xz | Kind::Bz2 | Kind::Zst)
    }

    /// The formats the program writes itself.
    pub fn is_own(self) -> bool {
        self.is_tar() || self.is_single() || matches!(self, Kind::Zip | Kind::Seven)
    }
}

/// The format a file name stands for.
pub fn kind(name: &str) -> Option<Kind> {
    let n = name.to_lowercase();
    // the first part of an archive cut in pieces opens the whole
    let n = n.strip_suffix(".001").unwrap_or(&n);
    let ends = |e: &[&str]| e.iter().any(|e| n.ends_with(e));
    Some(if ends(&[".tar.gz", ".tgz"]) {
        Kind::Tgz
    } else if ends(&[".tar.xz", ".txz"]) {
        Kind::TarXz
    } else if ends(&[".tar.bz2", ".tbz", ".tbz2"]) {
        Kind::TarBz2
    } else if ends(&[".tar.zst", ".tzst"]) {
        Kind::TarZst
    } else if ends(&[".cab", ".iso", ".cpio", ".tar.lz", ".tar.lzma", ".rpm", ".deb"]) {
        Kind::Sys
    } else {
        match n.rsplit_once('.')?.1 {
            "zip" | "jar" => Kind::Zip,
            "xz" => Kind::Xz,
            "bz2" => Kind::Bz2,
            "zst" => Kind::Zst,
            "arj" => Kind::Arj,
            "lha" | "lzh" => Kind::Lha,
            "rar" => Kind::Rar,
            "7z" => Kind::Seven,
            "ace" => Kind::Ace,
            "uc2" => Kind::Uc2,
            "tar" => Kind::Tar,
            "gz" => Kind::Gz,
            _ => return None,
        }
    })
}

/// The places of the programs in `Conf::progs`.
pub const ARJ: usize = 0;
pub const LHA: usize = 1;
pub const RAR: usize = 2;
pub const UC2: usize = 3;
pub const ACE: usize = 4;
pub const ZIP: usize = 5;
pub const UNZIP: usize = 6;
pub const SEVEN: usize = 7;

/// What the settings say about archives.
#[derive(Clone)]
pub struct Conf {
    /// the programs: ARJ, LHA, RAR, UC2, ACE, ZIP packer, ZIP unpacker, 7-Zip
    pub progs: [String; 8],
    /// read without a program where possible: ARJ, LZH, RAR, ZIP
    pub own: [bool; 4],
    /// write without a program: ZIP, 7-Zip
    pub own_pack: [bool; 2],
    /// ZIP files are made by the 7-Zip program
    pub zip_7z: bool,
    /// the ZIP program understands the switches of Info-ZIP instead of those of PKZIP
    pub zip_nt: bool,
    /// ARJ gets long names
    pub long_arj: bool,
    /// ZIP gets short (8.3) names
    pub short_zip: bool,
    /// TAR the GNU way; off: plain POSIX (ustar)
    pub gnu_tar: bool,
    /// read ZIP files that lost their directory
    pub partial: bool,
    /// keep files whose check sum is wrong
    pub keep_broken: bool,
    /// the folder for copies, when not the system's
    pub temp: Option<PathBuf>,
    /// further packers: ending, program, arguments to unpack (%A %D), arguments to pack (%A %F)
    pub rows: Vec<[String; 4]>,
    /// a line of that table for "7z" comes before the own ways
    pub row_7z: bool,
    /// own 7-Zip writer: 0 LZMA2, 1 LZMA, 2 PPMd, 3 Bzip2
    pub seven_how: u8,
    /// the 7-Zip program: its further switches, and whether a password hides the names too
    pub seven_sw: Vec<String>,
    pub seven_names: bool,
    /// the test rig: only programs named with their whole path are started
    pub rig: bool,
}

impl Default for Conf {
    fn default() -> Conf {
        Conf {
            progs: ["arj32.exe", "lha32.exe", "rar.exe", "uc.exe", "winace.exe", "pkzip.exe", "pkunzip.exe", "7zg.exe"]
                .map(String::from),
            own: [true; 4],
            own_pack: [true; 2],
            zip_7z: false,
            zip_nt: false,
            long_arj: false,
            short_zip: false,
            gnu_tar: true,
            partial: false,
            keep_broken: false,
            temp: None,
            rows: Vec::new(),
            row_7z: true,
            seven_how: 0,
            seven_sw: Vec::new(),
            seven_names: false,
            rig: false,
        }
    }
}

impl Conf {
    /// The format of a file: the table of further packers first, then the formats known here.
    pub fn kind(&self, name: &str) -> Option<Kind> {
        let n = name.to_lowercase();
        let row = self.rows.iter().position(|r| {
            let e = r[0].trim().trim_start_matches(['*', '.']).to_lowercase();
            !e.is_empty() && n.ends_with(&format!(".{e}")) && (e != "7z" || self.row_7z)
        });
        row.map(Kind::Row).or_else(|| kind(name))
    }

    /// The format of a file on the disk: what its first bytes say counts more than its name.
    pub fn kind_at(&self, arc: &Path) -> Option<Kind> {
        let named = self.kind(&arc.file_name()?.to_string_lossy());
        if matches!(named, Some(Kind::Row(_))) {
            return named;
        }
        match (crate::arcfmt::sniff(arc).or_else(|| crate::arcfmt::sniff_program(arc)), named) {
            // an empty TAR file inside looks like any other file
            (Some(k), Some(n)) if k.is_single() && n.is_tar() => named,
            (found, _) => found.or(named),
        }
    }

    /// The program in place `i`, where it can be started.
    fn prog(&self, i: usize) -> io::Result<PathBuf> {
        self.find(&self.progs[i]).or_else(|e| match self.other(i) {
            Some(p) => Ok(p),
            None => Err(e),
        })
    }

    /// No program for place `i` is installed; one that only unpacks does not count for RAR.
    pub fn lacks(&self, i: usize) -> bool {
        let named = self.find(&self.progs[i]).is_ok_and(|p| there(&p));
        !named && self.other(i).is_none_or(|p| p.file_stem().is_some_and(|s| s.eq_ignore_ascii_case("unrar")))
    }

    /// Another program that takes the same arguments as the one in place `i`, where one is installed.
    fn other(&self, i: usize) -> Option<PathBuf> {
        let names: &[&str] = match i {
            ARJ => &["arj"],
            LHA => &["lha"],
            RAR => &["rar", "unrar"],
            ZIP => &["zip"],
            UNZIP => &["unzip"],
            SEVEN => &["7zz", "7z", "7za"],
            _ => &[],
        };
        names.iter().find_map(|n| self.find(n).ok())
    }

    /// A program by its whole path, or by its name where the system looks for programs.
    fn find(&self, name: &str) -> io::Result<PathBuf> {
        let name = name.trim();
        let p = PathBuf::from(name);
        if p.is_absolute() {
            return Ok(p);
        }
        let none = || io::Error::new(io::ErrorKind::NotFound, name.to_string());
        if name.is_empty() || self.rig {
            return Err(none());
        }
        // the settings name the programs the Windows way; elsewhere they have no ending
        let ending = std::env::consts::EXE_SUFFIX;
        let file = match name.to_lowercase().strip_suffix(".exe") {
            Some(stem) => format!("{}{ending}", &name[..stem.len()]),
            None => format!("{name}{ending}"),
        };
        // both install themselves beside the search path
        let near = std::env::var_os("ProgramFiles").into_iter().flat_map(|d| {
            let d = PathBuf::from(d);
            [d.join("7-Zip"), d.join("WinRAR")]
        });
        let path = std::env::var_os("PATH").unwrap_or_default();
        std::env::split_paths(&path).chain(near).map(|d| d.join(&file)).find(|f| there(f)).ok_or_else(none)
    }
}

/// A program file. The names that apps of the Microsoft Store put into the search path (NanaZip as `7z.exe`) are links
/// only the system can follow; what they lead to cannot be asked for.
fn there(f: &Path) -> bool {
    f.is_file() || fs::symlink_metadata(f).is_ok_and(|m| m.is_file())
}

// ----- small helpers for the readers -----

/// Fills `buf`; false at the end of the data.
pub fn fill(r: &mut dyn Read, buf: &mut [u8]) -> io::Result<bool> {
    let mut n = 0;
    while n < buf.len() {
        match r.read(&mut buf[n..])? {
            0 if n == 0 => return Ok(false),
            0 => return Err(io::ErrorKind::UnexpectedEof.into()),
            k => n += k,
        }
    }
    Ok(true)
}

fn read_n(r: &mut dyn Read, n: u64) -> io::Result<Vec<u8>> {
    let mut v = Vec::new();
    r.take(n).read_to_end(&mut v)?;
    match v.len() as u64 == n {
        true => Ok(v),
        false => Err(io::ErrorKind::UnexpectedEof.into()),
    }
}

fn le16(b: &[u8]) -> u16 {
    u16::from_le_bytes([b[0], b[1]])
}

fn le32(b: &[u8]) -> u32 {
    u32::from_le_bytes([b[0], b[1], b[2], b[3]])
}

/// The bytes before the first zero.
fn to_zero(b: &[u8]) -> &[u8] {
    &b[..b.iter().position(|c| *c == 0).unwrap_or(b.len())]
}

/// A name out of a TAR file: UTF-8, or the Latin-1 of old Unix systems.
pub fn text(b: &[u8]) -> String {
    let b = to_zero(b);
    String::from_utf8(b.to_vec()).unwrap_or_else(|_| b.iter().map(|c| *c as char).collect())
}

/// A name out of an archive of DOS times (ZIP, ARJ, LZH): UTF-8, or one of the DOS code pages.
fn dos_text(b: &[u8]) -> String {
    let b = to_zero(b);
    String::from_utf8(b.to_vec()).unwrap_or_else(|_| crate::tools::dos_guess(b))
}

/// Seconds since 1970 as the local time a ZIP file keeps.
pub fn stamp(secs: i64) -> Option<zip::DateTime> {
    let t = chrono::DateTime::from_timestamp(secs, 0)?.with_timezone(&chrono::Local).naive_local();
    zip::DateTime::try_from(t).ok()
}

fn file_stamp(md: &fs::Metadata) -> Option<zip::DateTime> {
    let t = md.modified().ok()?.duration_since(SystemTime::UNIX_EPOCH).ok()?;
    stamp(t.as_secs() as i64)
}

const fn crc16_table() -> [u16; 256] {
    let mut t = [0u16; 256];
    let mut i = 0;
    while i < 256 {
        let (mut c, mut k) = (i as u16, 0);
        while k < 8 {
            c = if c & 1 != 0 { c >> 1 ^ 0xA001 } else { c >> 1 };
            k += 1;
        }
        t[i] = c;
        i += 1;
    }
    t
}

static CRC16: [u16; 256] = crc16_table();

/// Passes everything on and keeps both check sums the formats here use.
struct Crc<'a> {
    w: &'a mut dyn Write,
    c16: u16,
    c32: crc32fast::Hasher,
}

impl<'a> Crc<'a> {
    fn new(w: &'a mut dyn Write) -> Crc<'a> {
        Crc { w, c16: 0, c32: crc32fast::Hasher::new() }
    }

    fn sums(self) -> (u16, u32) {
        (self.c16, self.c32.finalize())
    }
}

impl Write for Crc<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.w.write_all(buf)?;
        self.c16 = buf.iter().fold(self.c16, |c, b| c >> 8 ^ CRC16[((c ^ *b as u16) & 0xFF) as usize]);
        self.c32.update(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// The stored ZIP file a foreign archive is copied into.
pub struct Out<'a> {
    w: zip::ZipWriter<BufWriter<fs::File>>,
    /// the names so far, and whether each is a folder
    seen: HashMap<String, bool>,
    /// the entry at hand is left out: its bytes go nowhere
    skip: bool,
    stop: &'a AtomicBool,
    /// the folder it is written to, and the bytes since its drive was last looked at
    dir: PathBuf,
    since: u64,
}

/// So much room stays free on the drive of the copies: a small file can unpack to more than any disk holds.
const SPARE: u64 = 256 << 20;

impl<'a> Out<'a> {
    fn new(p: &Path, stop: &'a AtomicBool) -> io::Result<Out<'a>> {
        let w = zip::ZipWriter::new(BufWriter::new(fs::File::create(p)?));
        let dir = p.parent().unwrap_or(Path::new("")).to_path_buf();
        Ok(Out { w, seen: HashMap::new(), skip: false, stop, dir, since: 0 })
    }

    fn opt(t: Option<zip::DateTime>, mode: u32) -> SimpleFileOptions {
        let o = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored).unix_permissions(mode);
        t.map_or(o, |t| o.last_modified_time(t))
    }

    /// The name as a ZIP file keeps it; nothing for names that try to leave the folder.
    /// One that comes twice replaces the first, as in a TAR file that was added to.
    fn name(&mut self, name: &str, dir: bool) -> io::Result<Option<String>> {
        let Some(n) = clean_name(name) else { return Ok(None) };
        match self.seen.insert(n.clone(), dir) {
            Some(true) if dir => return Ok(None),
            Some(true) => self.w.hide_file(&format!("{n}/")).map_err(oe)?,
            Some(false) => self.w.hide_file(&n).map_err(oe)?,
            None => {}
        }
        Ok(Some(n))
    }

    /// Begins a file; its bytes follow through `write`.
    fn file(&mut self, name: &str, t: Option<zip::DateTime>) -> io::Result<()> {
        self.file_m(name, t, 0o644)
    }

    /// Begins a file with its Unix mode (its rights only; the x bit travels with it).
    pub fn file_m(&mut self, name: &str, t: Option<zip::DateTime>, mode: u32) -> io::Result<()> {
        stopped(self.stop)?;
        let name = self.name(name, false)?;
        self.skip = name.is_none();
        match name {
            Some(n) => self.w.start_file(n, Out::opt(t, mode).large_file(true)).map_err(oe),
            None => Ok(()),
        }
    }

    pub fn dir(&mut self, name: &str, t: Option<zip::DateTime>, mode: u32) -> io::Result<()> {
        // a folder has no bytes: whatever data its entry still carries is dropped
        self.skip = true;
        match self.name(name, true)? {
            Some(n) => self.w.add_directory(n, Out::opt(t, mode)).map_err(oe),
            None => Ok(()),
        }
    }

    /// A symbolic link: an entry whose bytes are the target path, as ZIP tools that keep links store it.
    pub fn link(&mut self, name: &str, target: &str, t: Option<zip::DateTime>) -> io::Result<()> {
        self.skip = true;
        match self.name(name, false)? {
            Some(n) => self.w.add_symlink(n, target, Out::opt(t, 0o777)).map_err(oe),
            None => Ok(()),
        }
    }

    /// A second name for a file that came before (a hard link): both share its bytes.
    fn twin(&mut self, name: &str, of: &str) -> io::Result<()> {
        self.skip = true;
        let (new, of) = (clean_name(name), clean_name(of).filter(|n| self.seen.get(n) == Some(&false)));
        match (new, of) {
            // ponytail: the other name is not in this archive (an incremental backup): there is nothing to show
            (_, None) => Ok(()),
            (new, of) if new == of => Ok(()),
            (_, Some(of)) => match self.name(name, false)? {
                Some(n) => self.w.shallow_copy_file(&of, &n).map_err(oe),
                None => Ok(()),
            },
        }
    }

    /// Takes the file begun last out again.
    fn undo(&mut self, name: &str) -> io::Result<()> {
        if self.skip {
            return Ok(());
        }
        clean_name(name).and_then(|n| self.seen.remove(&n));
        self.w.abort_file().map_err(oe)
    }

    fn finish(self) -> io::Result<()> {
        self.w.finish().map_err(oe)?.flush()
    }
}

/// The name of an entry without "./" and doubled slashes; nothing for one that tries to leave the folder.
pub fn clean_name(name: &str) -> Option<String> {
    let n = name.replace('\\', "/");
    let parts: Vec<&str> = n.split('/').filter(|c| !c.is_empty() && *c != ".").collect();
    (!parts.is_empty() && !parts.contains(&"..")).then(|| parts.join("/"))
}

impl Write for Out<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.since += buf.len() as u64;
        if self.since > SPARE / 4 {
            self.since = 0;
            flowing(self.stop)?;
            if (1..SPARE).contains(&crate::fsops::vol_info(&self.dir).1) {
                return Err(io::Error::new(io::ErrorKind::StorageFull, self.dir.display().to_string()));
            }
        }
        match self.skip {
            true => Ok(buf.len()),
            false => self.w.write(buf),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// The rights of a file as an archive keeps them: its Unix mode, or the usual one on Windows.
pub fn mode_of(md: &fs::Metadata) -> u32 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        md.permissions().mode() & 0o777
    }
    #[cfg(not(unix))]
    {
        if md.is_dir() {
            0o755
        } else {
            0o644
        }
    }
}

/// The target of a symbolic link, as text.
pub fn link_target(p: &Path) -> io::Result<String> {
    fs::read_link(p).map(|t| t.text())
}

/// A folder with all it holds, as entries below `pre`. Links are kept as links, not followed.
fn dir_to_zip(dir: &Path, pre: &str, out: &mut Out) -> io::Result<()> {
    // the last name first: the list is worked off from its end
    let list = |dir: &Path, pre: &str| -> io::Result<Vec<(PathBuf, String)>> {
        let mut all: Vec<_> = fs::read_dir(dir)?.filter_map(|e| e.ok()).collect();
        all.sort_by_key(|e| std::cmp::Reverse(e.file_name()));
        Ok(all.iter().map(|e| (e.path(), format!("{pre}{}", e.file_name().text()))).collect())
    };
    // a list instead of a call per level: very deep folders would overflow the stack
    let mut todo = list(dir, pre)?;
    while let Some((path, name)) = todo.pop() {
        stopped(out.stop)?;
        let md = fs::symlink_metadata(&path)?;
        if md.is_symlink() {
            out.link(&name, &link_target(&path)?, file_stamp(&md))?;
        } else if md.is_dir() {
            out.dir(&name, file_stamp(&md), mode_of(&md))?;
            todo.extend(list(&path, &format!("{name}/"))?);
        } else if md.is_file() {
            out.file_m(&name, file_stamp(&md), mode_of(&md))?;
            io::copy(&mut fs::File::open(&path)?, out)?;
        }
    }
    Ok(())
}

// ----- TAR and GZ -----

/// A number of a TAR header: octal digits, or (big files) the bytes themselves.
pub fn tar_num(b: &[u8]) -> u64 {
    if b[0] & 0x80 != 0 {
        return b[1..].iter().fold(0u64, |n, c| n << 8 | *c as u64);
    }
    b.iter().filter(|c| (b'0'..=b'7').contains(c)).fold(0u64, |n, c| n << 3 | (*c - b'0') as u64)
}

/// The longest text (names, further fields) an entry may bring along.
const TAR_TEXT: u64 = 1 << 20;

/// The bytes of an entry with text and the padding to the next block of 512.
pub fn tar_body(r: &mut dyn Read, size: u64) -> io::Result<Vec<u8>> {
    if size > TAR_TEXT {
        return Err(bad("TAR"));
    }
    let v = read_n(r, size)?;
    read_n(r, (512 - size % 512) % 512)?;
    Ok(v)
}

/// Reads past the bytes of an entry and its block padding, without keeping them.
pub fn tar_skip(r: &mut dyn Read, size: u64) -> io::Result<()> {
    if io::copy(&mut (&mut *r).take(size), &mut io::sink())? != size {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    read_n(r, (512 - size % 512) % 512)?;
    Ok(())
}

/// The header of a TAR entry, as far as the reader needs it.
struct Tin {
    typ: u8,
    size: u64,
    time: Option<zip::DateTime>,
    name: String,
    mode: u32,
    link: String,
}

/// What entries of their own say about the entry after them: long names (GNU), and the PAX fields.
#[derive(Default)]
pub struct Long {
    pub name: Option<String>,
    pub link: Option<String>,
    pub size: Option<u64>,
    time: Option<i64>,
    /// a file with holes, whose bytes are not simply its content
    pub sparse: bool,
}

impl Long {
    /// Takes the body of such an entry in.
    pub fn take(&mut self, typ: u8, body: &[u8]) {
        match typ {
            b'L' => self.name = Some(text(body)),
            b'K' => self.link = Some(text(body)),
            _ => {
                for (k, v) in pax(body) {
                    let v = String::from_utf8_lossy(v).into_owned();
                    match &*String::from_utf8_lossy(k) {
                        "path" => self.name = Some(v),
                        "linkpath" => self.link = Some(v),
                        "size" => self.size = v.parse().ok(),
                        "mtime" => self.time = v.split('.').next().and_then(|t| t.parse().ok()),
                        k => self.sparse |= k.starts_with("GNU.sparse"),
                    }
                }
            }
        }
    }
}

/// The fields of a PAX header: lines "length key=value", the length counting all of the line.
pub fn pax(mut b: &[u8]) -> Vec<(&[u8], &[u8])> {
    let mut all = Vec::new();
    while let Some(gap) = b.iter().position(|c| *c == b' ') {
        let len = std::str::from_utf8(&b[..gap]).ok().and_then(|n| n.parse::<usize>().ok()).unwrap_or(0);
        let Some(line) = b.get(gap + 1..len.wrapping_sub(1)) else { break };
        if let Some(eq) = line.iter().position(|c| *c == b'=') {
            all.push((&line[..eq], &line[eq + 1..]));
        }
        b = b.get(len..).unwrap_or_default();
    }
    all
}

/// Whether a block is the header of a TAR entry: its check sum is right.
pub fn is_tar(h: &[u8; 512]) -> bool {
    tar_sum(h) == tar_num(&h[148..156])
}

/// The name in a header block, with the folders that go in front of it.
pub fn tar_name(h: &[u8; 512]) -> String {
    match &h[257..263] == b"ustar\0" && h[345] != 0 {
        true => format!("{}/{}", text(&h[345..500]), text(&h[..100])),
        false => text(&h[..100]),
    }
}

/// How many bytes follow a header block. Links, devices and folders have no data; a size they give
/// means something else (POSIX ustar).
pub fn tar_size(h: &[u8; 512], long: &Long) -> u64 {
    match h[156] {
        b'1'..=b'6' => 0,
        b'L' | b'K' | b'x' | b'g' => tar_num(&h[124..136]),
        _ => long.size.unwrap_or_else(|| tar_num(&h[124..136])),
    }
}

pub fn tar_read(r: &mut dyn Read, out: &mut Out) -> io::Result<()> {
    let mut h = [0u8; 512];
    let mut long = Long::default();
    while fill(r, &mut h)? {
        stopped(out.stop)?;
        if h.iter().all(|b| *b == 0) {
            break;
        }
        if !is_tar(&h) {
            return Err(bad("TAR"));
        }
        let e = Tin {
            typ: h[156],
            size: tar_size(&h, &long),
            time: stamp(long.time.unwrap_or(tar_num(&h[136..148]) as i64)),
            name: long.name.clone().unwrap_or_else(|| tar_name(&h)),
            mode: tar_num(&h[100..108]) as u32 & 0o7777,
            link: long.link.clone().unwrap_or_else(|| text(&h[157..257])),
        };
        tar_entry(r, out, e, &mut long)?;
    }
    Ok(())
}

/// The check sum of a header block: the sum of all its bytes, its own check sum field counted as spaces.
pub fn tar_sum(h: &[u8; 512]) -> u64 {
    h.iter().enumerate().map(|(i, b)| if (148..156).contains(&i) { 32 } else { *b as u64 }).sum()
}

/// One entry by its type byte.
fn tar_entry(r: &mut dyn Read, out: &mut Out, e: Tin, long: &mut Long) -> io::Result<()> {
    match e.typ {
        b'L' | b'K' | b'x' => {
            long.take(e.typ, &tar_body(r, e.size)?);
            return Ok(());
        }
        // fields for all entries: none of them matters here
        b'g' => return tar_skip(r, e.size),
        b'S' => return Err(cannot("TAR: a file with holes")),
        _ if long.sparse => return Err(cannot("TAR: a file with holes")),
        b'0' | 0 | b'7' => tar_file(r, out, &e.name, e.time, e.size, e.mode)?,
        b'1' => out.twin(&e.name, &e.link)?,
        b'2' => out.link(&e.name, &e.link, e.time)?,
        b'5' => out.dir(&e.name, e.time, e.mode)?,
        // devices and pipes have no content
        _ => tar_skip(r, e.size)?,
    }
    *long = Long::default();
    Ok(())
}

/// A file entry: its data is copied out and the block padding skipped.
fn tar_file(
    r: &mut dyn Read,
    out: &mut Out,
    name: &str,
    time: Option<zip::DateTime>,
    size: u64,
    mode: u32,
) -> io::Result<()> {
    if name.ends_with('/') {
        out.dir(name, time, mode)?;
    } else {
        out.file_m(name, time, mode)?;
    }
    if io::copy(&mut (&mut *r).take(size), out)? != size {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    read_n(r, (512 - size % 512) % 512)?;
    Ok(())
}

/// What a TAR header says about an entry besides its name.
#[derive(Clone, Copy)]
pub struct Hd<'a> {
    typ: u8,
    size: u64,
    secs: u64,
    mode: u32,
    /// the target of a link
    link: &'a [u8],
}

/// One header block; the name must fit (see `tar_names`).
fn tar_head(name: &[u8], prefix: &[u8], h: &Hd, gnu: bool) -> [u8; 512] {
    let mut b = [0u8; 512];
    let mut put = |at: usize, s: &[u8]| b[at..at + s.len()].copy_from_slice(s);
    put(0, name);
    put(100, format!("{:07o}\0", h.mode & 0o7777).as_bytes());
    put(108, b"0000000\0");
    put(116, b"0000000\0");
    if h.size < 1 << 33 {
        put(124, format!("{:011o}\0", h.size).as_bytes());
    } else {
        put(124, &[0x80, 0, 0, 0]);
        put(128, &h.size.to_be_bytes());
    }
    put(136, format!("{:011o}\0", h.secs.min((1 << 33) - 1)).as_bytes());
    put(148, b"        ");
    put(156, &[h.typ]);
    put(157, &h.link[..h.link.len().min(100)]);
    put(257, if gnu { b"ustar  \0" } else { b"ustar\x0000" });
    put(345, prefix);
    let sum: u32 = b.iter().map(|b| *b as u32).sum();
    b[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
    b
}

/// A GNU entry whose data is one long string (a name or a link target), with its padding.
pub fn tar_long(w: &mut dyn Write, typ: u8, text: &[u8]) -> io::Result<()> {
    let hd = Hd { typ, size: text.len() as u64 + 1, secs: 0, mode: 0o644, link: &[] };
    w.write_all(&tar_head(b"././@LongLink", b"", &hd, true))?;
    w.write_all(text)?;
    w.write_all(&vec![0u8; 512 - text.len() % 512])
}

/// The header block of one entry; a name or link target too long for it comes first as a GNU
/// long-name entry, or is cut at a folder for plain POSIX.
fn tar_names(w: &mut dyn Write, name: &str, h: &Hd, gnu: bool) -> io::Result<()> {
    let n = name.as_bytes();
    let mut h = *h;
    if h.link.len() > 100 {
        if !gnu {
            return Err(oe(format!("{name}: the link target is too long for this kind of TAR file")));
        }
        tar_long(w, b'K', h.link)?;
        h.link = &h.link[..100];
    }
    if n.len() <= 100 {
        w.write_all(&tar_head(n, b"", &h, gnu))?;
    } else if gnu {
        tar_long(w, b'L', n)?;
        w.write_all(&tar_head(&n[..100], b"", &h, true))?;
    } else {
        let cut = (0..n.len()).find(|i| n[*i] == b'/' && *i <= 155 && n.len() - i - 1 <= 100 && n.len() - i > 1);
        let Some(cut) = cut else {
            return Err(oe(format!("{name}: the name is too long for this kind of TAR file")));
        };
        w.write_all(&tar_head(&n[cut + 1..], &n[..cut], &h, false))?;
    }
    Ok(())
}

/// Appends files to a TAR file: the GNU way (long names in an entry of their own), or plain POSIX, where
/// a name has 100 bytes and its folders another 155. Links stay links; the rights go with each entry.
pub fn tar_write(
    w: &mut dyn Write,
    items: &[(PathBuf, String, bool)],
    gnu: bool,
    stop: &AtomicBool,
    note: &Mutex<String>,
) -> io::Result<()> {
    for (path, name, is_dir) in items {
        stopped(stop)?;
        crate::work::say(note, path.display());
        let md = fs::symlink_metadata(path)?;
        let secs =
            md.modified().ok().and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
        let mode = mode_of(&md);
        if md.is_symlink() {
            let target = link_target(path)?;
            tar_names(w, name, &Hd { typ: b'2', size: 0, secs, mode: 0o777, link: target.as_bytes() }, gnu)?;
        } else if *is_dir {
            tar_dir(w, name, secs, mode, gnu)?;
        } else {
            let size = md.len();
            tar_names(w, name, &Hd { typ: b'0', size, secs, mode, link: &[] }, gnu)?;
            if io::copy(&mut Halt(fs::File::open(path)?, stop).take(size), w)? != size {
                return Err(oe(format!("{}: the file changed while it was read", path.display())));
            }
            w.write_all(&vec![0u8; ((512 - size % 512) % 512) as usize])?;
        }
    }
    Ok(())
}

/// The entry of a folder.
pub fn tar_dir(w: &mut dyn Write, name: &str, secs: u64, mode: u32, gnu: bool) -> io::Result<()> {
    tar_names(w, &format!("{name}/"), &Hd { typ: b'5', size: 0, secs, mode, link: &[] }, gnu)
}

/// A reader that "cancel" ends, for files that take their time.
pub struct Halt<'a, R>(pub R, pub &'a AtomicBool);

impl<R: Read> Read for Halt<'_, R> {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        flowing(self.1)?;
        self.0.read(b)
    }
}

// ----- LZH and ARJ: the same way of packing -----

/// Reads bits from the top of each byte; past the end there are zeros.
struct Bits<'a> {
    d: &'a [u8],
    at: usize,
}

impl Bits<'_> {
    // ponytail: one bit at a time; a word-wide buffer would be several times faster
    fn get(&mut self, n: u32) -> u32 {
        let mut v = 0;
        for _ in 0..n {
            let byte = self.d.get(self.at >> 3).copied().unwrap_or(0);
            v = v << 1 | (byte >> (7 - (self.at & 7)) & 1) as u32;
            self.at += 1;
        }
        v
    }

    /// True once more was read than can belong to the data.
    fn over(&self) -> bool {
        self.at > self.d.len() * 8 + 64
    }
}

/// A prefix code given by the length of each symbol's code: shorter codes first, then by symbol.
#[derive(Default)]
struct Huff {
    count: [u16; 17],
    syms: Vec<u16>,
    /// no code at all: always this symbol
    one: Option<u16>,
}

fn huff(lens: &[u8]) -> Huff {
    let mut h = Huff::default();
    for l in 1..=16u8 {
        for (s, _) in lens.iter().enumerate().filter(|(_, x)| **x == l) {
            h.count[l as usize] += 1;
            h.syms.push(s as u16);
        }
    }
    h
}

impl Huff {
    fn get(&self, b: &mut Bits) -> usize {
        if let Some(s) = self.one {
            return s as usize;
        }
        let (mut code, mut first, mut index) = (0i32, 0i32, 0i32);
        for l in 1..=16 {
            code |= b.get(1) as i32;
            let c = self.count[l] as i32;
            if code - first < c {
                return self.syms.get((index + code - first) as usize).copied().unwrap_or(0) as usize;
            }
            index += c;
            first = (first + c) << 1;
            code <<= 1;
        }
        0
    }
}

/// The code lengths of a small table: three bits each, longer ones counted out in one-bits.
fn pt_len(b: &mut Bits, nn: usize, nbit: u32, special: Option<usize>) -> io::Result<Huff> {
    let n = b.get(nbit) as usize;
    if n == 0 {
        return Ok(Huff { one: Some(b.get(nbit) as u16), ..Default::default() });
    }
    let mut lens = vec![0u8; nn];
    let mut i = 0;
    while i < n {
        let mut c = b.get(3);
        while c >= 7 && b.get(1) == 1 {
            c += 1;
        }
        if i >= nn || c > 16 {
            return Err(bad("LZH"));
        }
        lens[i] = c as u8;
        i += 1;
        if Some(i) == special {
            i += b.get(2) as usize;
        }
    }
    Ok(huff(&lens))
}

/// The code lengths of the 510 letters and lengths, themselves coded with the small table.
fn c_len(b: &mut Bits, pt: &Huff) -> io::Result<Huff> {
    let n = b.get(9) as usize;
    if n == 0 {
        return Ok(Huff { one: Some(b.get(9) as u16), ..Default::default() });
    }
    let mut lens = vec![0u8; 510];
    let mut i = 0;
    while i < n {
        match pt.get(b) {
            0 => i += 1,
            1 => i += b.get(4) as usize + 3,
            2 => i += b.get(9) as usize + 20,
            c if i < 510 => {
                lens[i] = (c - 2) as u8;
                i += 1;
            }
            _ => return Err(bad("LZH")),
        }
    }
    Ok(huff(&lens))
}

/// The last `dict` bytes written, for the copies the packed data asks for.
struct Window<'a> {
    w: &'a mut dyn Write,
    buf: Vec<u8>,
    at: usize,
    left: u64,
}

impl Window<'_> {
    fn put(&mut self, b: u8) -> io::Result<()> {
        self.buf[self.at] = b;
        self.at += 1;
        self.left -= 1;
        if self.at == self.buf.len() {
            self.w.write_all(&self.buf)?;
            self.at = 0;
        }
        Ok(())
    }

    /// `len` bytes again, beginning `pos + 1` bytes back.
    fn copy(&mut self, pos: usize, len: usize) -> io::Result<()> {
        let n = self.buf.len();
        let mut from = (self.at + n - pos % n - 1) % n;
        for _ in 0..len.min(self.left.min(usize::MAX as u64) as usize) {
            self.put(self.buf[from])?;
            from = (from + 1) % n;
        }
        Ok(())
    }

    fn end(self) -> io::Result<()> {
        self.w.write_all(&self.buf[..self.at])
    }
}

/// Unpacks what LHA calls -lh4- to -lh7- and ARJ its methods 1 to 3: blocks, each with its own codes.
fn unlzh(d: &[u8], size: u64, dict: usize, np: usize, pbit: u32, fill: u8, w: &mut dyn Write) -> io::Result<()> {
    let mut b = Bits { d, at: 0 };
    let mut win = Window { w, buf: vec![fill; dict], at: 0, left: size };
    let (mut ct, mut pt) = (Huff::default(), Huff::default());
    let mut block = 0;
    while win.left > 0 {
        if b.over() {
            return Err(bad("LZH"));
        }
        if block == 0 {
            block = b.get(16);
            if block == 0 {
                block = 1 << 16;
            }
            let small = pt_len(&mut b, 19, 5, Some(3))?;
            ct = c_len(&mut b, &small)?;
            pt = pt_len(&mut b, np, pbit, None)?;
        }
        block -= 1;
        let c = ct.get(&mut b);
        if c < 256 {
            win.put(c as u8)?;
        } else {
            let j = pt.get(&mut b) as u32;
            let pos = if j == 0 { 0 } else { (1usize << (j - 1)) + b.get(j - 1) as usize };
            win.copy(pos, c - 253)?;
        }
    }
    win.end()
}

/// ARJ's method 4: no code tables; lengths and distances as counted-out bit widths.
fn unarj4(d: &[u8], size: u64, w: &mut dyn Write) -> io::Result<()> {
    let mut b = Bits { d, at: 0 };
    let mut win = Window { w, buf: vec![0; 26624], at: 0, left: size };
    // as many one-bits as the width grows by (at most `to`), then the number itself
    let grown = |b: &mut Bits, from: u32, to: u32| {
        let (mut width, mut plus) = (from, 0);
        while width < to && b.get(1) == 1 {
            plus += 1 << width;
            width += 1;
        }
        plus + b.get(width) as usize
    };
    while win.left > 0 {
        if b.over() {
            return Err(bad("ARJ"));
        }
        match grown(&mut b, 0, 7) {
            0 => win.put(b.get(8) as u8)?,
            len => {
                let pos = grown(&mut b, 9, 13);
                win.copy(pos, len + 2)?;
            }
        }
    }
    win.end()
}

fn lzh_read(r: &mut dyn Read, out: &mut Out) -> io::Result<()> {
    loop {
        stopped(out.stop)?;
        let mut b = [0u8; 21];
        // the end: a zero byte, or nothing more
        if !fill(r, &mut b[..1])? || b[0] == 0 {
            return Ok(());
        }
        fill(r, &mut b[1..])?.then_some(()).ok_or_else(|| bad("LZH"))?;
        if b[2] != b'-' || b[6] != b'-' {
            return Err(bad("LZH"));
        }
        let (mut csize, osize) = (le32(&b[7..]) as u64, le32(&b[11..]) as u64);
        let (mut name, mut dir) = (Vec::new(), Vec::new());
        let (crc, time) = match b[20] {
            0 | 1 => lzh_level1(r, &b, &mut csize, &mut name, &mut dir)?,
            2 => lzh_level2(r, &b, &mut name, &mut dir)?,
            _ => return Err(cannot("LZH: unknown kind of header")),
        };
        let full = format!("{}{}", dos_text(&dir), dos_text(&name));
        let data = read_n(r, csize)?;
        if &b[2..7] == b"-lhd-" {
            out.dir(&full, time, 0o755)?;
            continue;
        }
        let how = lzh_method(&b[2..7])?;
        out.file(&full, time)?;
        let mut w = Crc::new(out);
        match how {
            None => w.write_all(&data)?,
            Some((dict, np, pbit)) => unlzh(&data, osize, dict, np, pbit, b' ', &mut w)?,
        }
        if w.sums().0 != crc {
            return Err(oe(format!("{full}: CRC error")));
        }
    }
}

/// The dictionary size, code count and bit count of an LZH method; `None` for stored data.
fn lzh_method(m: &[u8]) -> io::Result<Option<(usize, usize, u32)>> {
    Ok(match m {
        b"-lh0-" | b"-lz4-" => None,
        b"-lh4-" => Some((1 << 12, 14, 4)),
        b"-lh5-" => Some((1 << 13, 14, 4)),
        b"-lh6-" => Some((1 << 15, 16, 5)),
        b"-lh7-" => Some((1 << 16, 17, 5)),
        m => return Err(cannot(format!("LZH: method {}", text(m)))),
    })
}

/// One extension field of an LZH header: 1 = the file name, 2 = the folder (0xFF stands for '/').
fn lzh_ext(e: &[u8], name: &mut Vec<u8>, dir: &mut Vec<u8>) {
    match e.first() {
        Some(1) => *name = e[1..].to_vec(),
        Some(2) => *dir = e[1..].iter().map(|c| if *c == 0xFF { b'/' } else { *c }).collect(),
        _ => {}
    }
}

/// The rest of a level 0 or 1 header: its fields, and for level 1 the chained ones behind the data.
fn lzh_level1(
    r: &mut dyn Read,
    b: &[u8; 21],
    csize: &mut u64,
    name: &mut Vec<u8>,
    dir: &mut Vec<u8>,
) -> io::Result<(u16, Option<zip::DateTime>)> {
    let short = || bad("LZH");
    let rest = read_n(r, (b[0] as u64 + 2).checked_sub(21).ok_or_else(short)?)?;
    let n = *rest.first().ok_or_else(short)? as usize;
    lzh_ext(&[&[1u8][..], rest.get(1..1 + n).ok_or_else(short)?].concat(), name, dir);
    let crc = le16(rest.get(1 + n..3 + n).ok_or_else(short)?);
    let time = zip::DateTime::try_from_msdos(le16(&b[17..]), le16(&b[15..])).ok();
    let mut next = if b[20] == 1 { le16(&rest[rest.len() - 2..]) as u64 } else { 0 };
    while next != 0 {
        let e = read_n(r, next.max(3))?;
        *csize = csize.checked_sub(next).ok_or_else(short)?;
        lzh_ext(&e[..e.len() - 2], name, dir);
        next = le16(&e[e.len() - 2..]) as u64;
    }
    Ok((crc, time))
}

/// The rest of a level 2 header: its check sum and the chained fields, the time in the header.
fn lzh_level2(
    r: &mut dyn Read,
    b: &[u8; 21],
    name: &mut Vec<u8>,
    dir: &mut Vec<u8>,
) -> io::Result<(u16, Option<zip::DateTime>)> {
    let short = || bad("LZH");
    let rest = read_n(r, (le16(b) as u64).checked_sub(21).ok_or_else(short)?)?;
    let crc = le16(rest.get(..2).ok_or_else(short)?);
    let (mut at, mut next) = (5, le16(rest.get(3..5).ok_or_else(short)?) as usize);
    while next != 0 {
        let e = rest.get(at..at + next.max(3)).ok_or_else(short)?;
        lzh_ext(&e[..e.len() - 2], name, dir);
        at += e.len();
        next = le16(&e[e.len() - 2..]) as usize;
    }
    Ok((crc, stamp(le32(&b[15..]) as i64)))
}

/// `known`: a password is at hand, so that the ARJ program can be tried for scrambled files.
fn arj_read(r: &mut dyn Read, out: &mut Out, known: bool) -> io::Result<()> {
    let mut first = true;
    loop {
        stopped(out.stop)?;
        let Some(head) = arj_head(r)? else {
            return Ok(());
        };
        // the first header describes the archive itself
        if std::mem::take(&mut first) {
            continue;
        }
        arj_entry(r, out, known, &head)?;
    }
}

/// The main header of the next block (`None` at the end), checked; its further headers are read past.
fn arj_head(r: &mut dyn Read) -> io::Result<Option<Vec<u8>>> {
    let mut h = [0u8; 4];
    if !fill(r, &mut h)? || h[0] != 0x60 || h[1] != 0xEA {
        return Err(bad("ARJ"));
    }
    let n = le16(&h[2..]) as u64;
    if n == 0 {
        return Ok(None);
    }
    let head = read_n(r, n)?;
    if !(30..=2600).contains(&n) || crc32fast::hash(&head) != le32(&read_n(r, 4)?) {
        return Err(bad("ARJ"));
    }
    // further headers, each with its length in front and its check sum behind
    loop {
        let e = le16(&read_n(r, 2)?) as u64;
        if e == 0 {
            break;
        }
        read_n(r, e + 4)?;
    }
    Ok(Some(head))
}

/// One file or folder of an ARJ archive: its data is read, then unpacked into `out` unless it is a folder.
fn arj_entry(r: &mut dyn Read, out: &mut Out, known: bool, head: &[u8]) -> io::Result<()> {
    let (flags, method, kind) = (head[4], head[5], head[6]);
    let time = zip::DateTime::try_from_msdos(le16(&head[10..]), le16(&head[8..])).ok();
    let (csize, osize, crc) = (le32(&head[12..]) as u64, le32(&head[16..]) as u64, le32(&head[20..]));
    let name = dos_text(head.get(head[0] as usize..).ok_or_else(|| bad("ARJ"))?);
    let data = read_n(r, csize)?;
    if flags & 1 != 0 {
        return Err(if known { cannot("ARJ: scrambled with a password") } else { need_pass() });
    }
    if flags & 0x0C != 0 {
        return Err(cannot("ARJ: an archive in several parts"));
    }
    if kind == 3 {
        return out.dir(&name, time, 0o755);
    }
    out.file(&name, time)?;
    let mut w = Crc::new(out);
    match method {
        0 => w.write_all(&data)?,
        1..=3 => unlzh(&data, osize, 26624, 17, 5, 0, &mut w)?,
        4 => unarj4(&data, osize, &mut w)?,
        m => return Err(cannot(format!("ARJ: method {m}"))),
    }
    if w.sums().1 != crc {
        return Err(oe(format!("{name}: CRC error")));
    }
    Ok(())
}

/// A ZIP file without its directory at the end (cut off, or still being loaded): the files are
/// found by the header in front of each. A broken one stays only when `keep` says so.
fn salvage(arc: &Path, out: &mut Out, keep: bool) -> io::Result<()> {
    let mut r = BufReader::new(fs::File::open(arc)?);
    let mut found = 0;
    loop {
        stopped(out.stop)?;
        let mut h = [0u8; 30];
        if !fill(&mut r, &mut h).unwrap_or(false) || h[..4] != *b"PK\x03\x04" {
            break;
        }
        let (flags, method) = (le16(&h[6..]), le16(&h[8..]));
        let time = zip::DateTime::try_from_msdos(le16(&h[12..]), le16(&h[10..])).ok();
        let Some(name) = salvage_name(&mut r, &h) else {
            break;
        };
        if name.ends_with('/') {
            out.dir(&name, time, 0o755)?;
            continue;
        }
        if !salvage_supported(flags, method) {
            break;
        }
        let (kept, whole) = salvage_copy(&mut r, out, keep, &h, &name, time)?;
        found += usize::from(kept);
        if !whole {
            break;
        }
    }
    match found {
        0 => Err(bad("ZIP")),
        _ => Ok(()),
    }
}

/// The name of an entry and the extra field behind it, which is read past; `None` when the data ends there.
fn salvage_name(r: &mut BufReader<fs::File>, h: &[u8; 30]) -> Option<String> {
    let name = read_n(r, le16(&h[26..]) as u64).map(|n| dos_text(&n)).ok()?;
    read_n(r, le16(&h[28..]) as u64).ok()?;
    Some(name)
}

/// ponytail: an entry with a password, or packed another way than "deflate", ends the search
fn salvage_supported(flags: u16, method: u16) -> bool {
    let late = flags & 8 != 0;
    flags & 1 == 0 && (method == 8 || (method == 0 && !late))
}

/// Copies the data of one file entry into `out`. `Ok((kept, whole))`: whether the file stays
/// (it is good, or `keep` says so), and whether all of its data came.
fn salvage_copy(
    r: &mut BufReader<fs::File>,
    out: &mut Out,
    keep: bool,
    h: &[u8; 30],
    name: &str,
    time: Option<zip::DateTime>,
) -> io::Result<(bool, bool)> {
    let (method, late) = (le16(&h[8..]), le16(&h[6..]) & 8 != 0);
    let (crc, csize) = (le32(&h[14..]), le32(&h[18..]) as u64);
    out.file(name, time)?;
    let mut w = Crc::new(out);
    let got = salvage_data(r, &mut w, method, late, csize);
    let whole = matches!(got, Ok(true));
    // sizes and check sum follow the data
    let crc = if whole && late { salvage_late_crc(r, crc) } else { crc };
    let good = whole && w.sums().1 == crc;
    if !(good || keep) {
        out.undo(name)?;
    }
    Ok((good || keep, whole))
}

/// The data of one entry, stored or deflated, copied through `w`. `Ok(true)` when all of it came.
fn salvage_data<W: Write>(
    r: &mut BufReader<fs::File>,
    w: &mut W,
    method: u16,
    late: bool,
    csize: u64,
) -> io::Result<bool> {
    if method == 0 {
        io::copy(&mut (&mut *r).take(csize), w).map(|n| n == csize)
    } else if late {
        io::copy(&mut flate2::bufread::DeflateDecoder::new(&mut *r), w).map(|_| true)
    } else {
        let mut part = (&mut *r).take(csize);
        let got = io::copy(&mut flate2::bufread::DeflateDecoder::new(&mut part), w).map(|_| true);
        got.and_then(|ok| io::copy(&mut part, &mut io::sink()).map(|_| ok))
    }
}

/// The check sum behind the data of a late entry; a missing signature in front of it is skipped.
/// Without a complete check sum the one in the header stays.
fn salvage_late_crc(r: &mut BufReader<fs::File>, crc: u32) -> u32 {
    let mut d = [0u8; 4];
    let ok = fill(r, &mut d).unwrap_or(false) && (d != *b"PK\x07\x08" || fill(r, &mut d).unwrap_or(false));
    if ok && read_n(r, 8).is_ok() {
        le32(&d)
    } else {
        crc
    }
}

// ----- programs -----

fn tail<R: Read + Send + 'static>(r: Option<R>) -> std::thread::JoinHandle<Vec<u8>> {
    std::thread::spawn(move || {
        let mut v = Vec::new();
        if let Some(mut r) = r {
            let _ = r.read_to_end(&mut v);
        }
        v
    })
}

/// A packer program ready to run.
#[derive(Default)]
pub struct Line {
    pub prog: PathBuf,
    pub args: Vec<String>,
    /// the folder it is started in
    pub cwd: Option<PathBuf>,
    /// what it reads from its standard input: the password, or the names
    pub input: Vec<u8>,
    /// the password stands among the arguments, where other programs can see it
    pub shows_pass: bool,
    /// the file with the names, for as long as the program needs it
    list: Option<tempfile::TempPath>,
}

impl Line {
    /// The names go to the program in a file, one in each line, after `sign`.
    fn list(&mut self, conf: &Conf, sign: &str, text: &[u8]) -> io::Result<()> {
        let base = conf.temp.clone().unwrap_or_else(std::env::temp_dir);
        fs::create_dir_all(&base)?;
        let mut f = tempfile::Builder::new().prefix("twin-panel-names-").suffix(".lst").tempfile_in(base)?;
        f.write_all(text)?;
        let f = f.into_temp_path();
        self.args.push(format!("{sign}{}", f.display()));
        self.list = Some(f);
        Ok(())
    }

    /// The names, by the way their program knows: a file, the standard input, or the line itself.
    // ponytail: only 7-Zip could be tried here; the others get a list where the line would be too long to start at all
    fn names(&mut self, conf: &Conf, kind: Kind, seven: bool, names: Vec<String>) -> io::Result<()> {
        // more than the system takes in one line; Linux takes megabytes, but no single argument beyond 128 KB
        const MOST: usize = if cfg!(windows) { 30_000 } else { 1_000_000 };
        let long = self.args.iter().chain(&names).map(|a| a.len() + 3).sum::<usize>() > MOST;
        // one line for each name is all a list knows, and it is text
        let fit = names.iter().all(|n| !n.contains(['\n', '\r']) && raw::path(n).to_str() == Some(n));
        match kind {
            // the quotes keep a blank at the end of a name
            _ if seven && fit => {
                self.args.push("-scsUTF-8".into());
                let text: String = names.iter().map(|n| format!("\"{n}\"\n")).collect();
                self.list(conf, "@", text.as_bytes())
            }
            // UTF-16 with its mark in front is what RAR tells apart by itself
            Kind::Rar if long && fit => {
                let text: String =
                    std::iter::once("\u{feff}".into()).chain(names.iter().map(|n| format!("{n}\r\n"))).collect();
                let text: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
                self.list(conf, "@", &text)
            }
            Kind::Arj if long && fit => {
                let text: String = names.iter().map(|n| format!("{n}\r\n")).collect();
                self.list(conf, "!", &crate::sys::encode(1, &text).unwrap_or(text.into_bytes()))
            }
            Kind::Zip if conf.zip_nt && long && fit => {
                self.args.push("-@".into());
                self.input = names.join("\n").into_bytes();
                Ok(())
            }
            _ => {
                self.args.extend(names);
                Ok(())
            }
        }
    }
}

/// Runs a program to its end; "cancel" ends it. An error carries what the program said last.
fn run(prog: &Path, args: &[String], cwd: Option<&Path>, stop: &AtomicBool) -> io::Result<()> {
    let line = Line { prog: prog.into(), args: args.into(), cwd: cwd.map(Path::to_path_buf), ..Default::default() };
    run_line(&line, stop)
}

fn run_line(line: &Line, stop: &AtomicBool) -> io::Result<()> {
    let (prog, given) = (&line.prog, !line.input.is_empty());
    let mut c = Command::new(prog);
    c.args(line.args.iter().map(|a| raw::path(a))).stdout(Stdio::piped()).stderr(Stdio::piped());
    c.stdin(if given { Stdio::piped() } else { Stdio::null() });
    if let Some(d) = &line.cwd {
        c.current_dir(d);
    }
    #[cfg(unix)]
    if given {
        extern "C" {
            fn setsid() -> i32;
        }
        // away from the terminal this program may have been started in: a password is asked for there first
        // SAFETY: setsid is allowed between fork and exec, and touches nothing of this process
        unsafe {
            std::os::unix::process::CommandExt::pre_exec(&mut c, || {
                setsid();
                Ok(())
            });
        }
    }
    let mut child = crate::sys::quiet(&mut c).spawn().map_err(|e| match e.kind() {
        io::ErrorKind::NotFound => io::Error::new(io::ErrorKind::NotFound, prog.display().to_string()),
        _ => e,
    })?;
    if let Some(mut to) = child.stdin.take() {
        let input = line.input.clone();
        // a program that does not read it to the end says itself what is wrong
        std::thread::spawn(move || drop(to.write_all(&input)));
    }
    // what the program says is read beside it: a full pipe would hold it up
    let (o, e) = (tail(child.stdout.take()), tail(child.stderr.take()));
    let status = loop {
        if let Some(s) = child.try_wait()? {
            break s;
        }
        if stop.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::ErrorKind::Interrupted.into());
        }
        std::thread::sleep(Duration::from_millis(30));
    };
    let mut said = e.join().unwrap_or_default();
    said.extend(o.join().unwrap_or_default());
    if status.success() {
        return Ok(());
    }
    let said = String::from_utf8_lossy(&said);
    let lines: Vec<&str> = said.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    let name = prog.file_name().unwrap_or_default().to_string_lossy();
    Err(oe(format!("{name}: {status}\n{}", lines[lines.len().saturating_sub(6)..].join("\n"))))
}

/// The archive tool that comes with the system; it reads RAR, CAB, ISO and more.
fn run_sys(kind: Kind, args: &[String], stop: &AtomicBool) -> io::Result<()> {
    if let (true, Some(root)) = (cfg!(windows), std::env::var_os("SystemRoot")) {
        return run(&Path::new(&root).join("System32").join("tar.exe"), args, None, stop);
    }
    match run(Path::new("bsdtar"), args, None, stop) {
        // GNU tar knows nothing but TAR files
        Err(e) if e.kind() == io::ErrorKind::NotFound && kind.is_tar() => run(Path::new("tar"), args, None, stop),
        r => r,
    }
}

/// True when a program's complaint is about a password.
fn locked(e: &io::Error) -> bool {
    let t = e.to_string().to_lowercase();
    wants_pass(e) || ["passphrase", "password", "passwort", "encrypt"].iter().any(|w| t.contains(w))
}

/// "%A" and the like in the arguments of a table line; `many` stands for several arguments.
fn fill_args(line: &str, one: &[(&str, String)], many: (&str, &[String])) -> Vec<String> {
    let mut out = Vec::new();
    for a in crate::cmds::split_args(line) {
        if a == many.0 {
            out.extend(many.1.iter().cloned());
        } else {
            out.push(one.iter().fold(a, |a, (k, v)| a.replace(k, v)));
        }
    }
    out
}

/// 7-Zip for a run with a password: its window asks on the screen, its console program takes it from the standard
/// input. None = only the window is there.
fn seven_console(prog: &Path) -> Option<PathBuf> {
    match prog.file_stem()?.eq_ignore_ascii_case("7zg") {
        true => Some(prog.with_file_name("7z.exe")).filter(|p| p.is_file()),
        false => Some(prog.to_path_buf()),
    }
}

/// The password as 7-Zip reads it; twice, for the versions that want it repeated.
fn seven_pass(pw: &str) -> Vec<u8> {
    format!("{pw}\n{pw}\n").into_bytes()
}

/// The program and its arguments that unpack all of `arc` into the folder `dir`: the one for the format,
/// or 7-Zip, which reads nearly all of them.
pub fn unpack_line(kind: Kind, conf: &Conf, arc: &Path, dir: &Path, pw: Option<&str>) -> io::Result<Line> {
    match unpack_with(kind, conf, arc, dir, pw) {
        Err(e) if e.kind() == io::ErrorKind::NotFound && !matches!(kind, Kind::Row(_) | Kind::Seven) => {
            unpack_with(Kind::Seven, conf, arc, dir, pw).map_err(|_| e)
        }
        r => r,
    }
}

fn unpack_with(kind: Kind, conf: &Conf, arc: &Path, dir: &Path, pw: Option<&str>) -> io::Result<Line> {
    let a = Some(arc.text());
    let d = Some(format!("{}{MAIN_SEPARATOR}", dir.display()));
    // the Linux programs for these two know no target folder: they are started in it
    let here = d.clone().filter(|_| cfg!(windows));
    let s = |t: &str| Some(t.to_string());
    let p = |sw: &str| pw.map(|p| format!("{sw}{p}"));
    let talk = if kind == Kind::Seven && pw.is_some() { seven_console(&conf.prog(SEVEN)?) } else { None };
    let (i, args) = match kind {
        Kind::Arj => (ARJ, vec![s("x"), s("-y"), p("-g"), a, d]),
        Kind::Lha => (LHA, vec![s("x"), a, here]),
        Kind::Rar => (RAR, vec![s("x"), s("-y"), p("-p").or(s("-p-")), a, d]),
        Kind::Uc2 => (UC2, vec![s("x"), a, d.map(|d| format!("#{d}"))]),
        Kind::Ace => (ACE, vec![s("x"), s("-y"), p("-p"), a, here]),
        Kind::Seven => {
            (SEVEN, vec![s("x"), s("-y"), Some(format!("-o{}", dir.display())), p("-p").filter(|_| talk.is_none()), a])
        }
        Kind::Zip if conf.zip_nt => {
            (UNZIP, vec![s("-o"), pw.map(|_| "-P".into()), pw.map(String::from), a, s("-d"), Some(dir.text())])
        }
        Kind::Zip => (UNZIP, vec![s("-d"), s("-o"), p("-s"), a, d]),
        Kind::Row(n) => {
            let row = conf
                .rows
                .get(n)
                .filter(|r| !r[2].trim().is_empty())
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, ""))?;
            let one = [("%A", arc.text()), ("%D", dir.text())];
            let args = fill_args(&row[2], &one, ("", &[]));
            return Ok(Line { prog: conf.find(&row[1])?, args, ..Default::default() });
        }
        _ => return Err(io::Error::new(io::ErrorKind::NotFound, "")),
    };
    let args = args.into_iter().flatten().collect();
    if let (Some(prog), Some(pw)) = (talk, pw) {
        let args = [args, vec!["-sccUTF-8".to_string()]].concat();
        return Ok(Line { prog, args, input: seven_pass(pw), ..Default::default() });
    }
    let shows_pass = pw.is_some() && !matches!(kind, Kind::Lha | Kind::Uc2);
    Ok(Line { prog: conf.prog(i)?, args, shows_pass, ..Default::default() })
}

// ----- reading: the copy in the temp folder -----

struct Copied {
    arc: PathBuf,
    /// time and length of the archive when it was copied
    key: (Option<SystemTime>, u64),
    zip: PathBuf,
}

static CACHE: Mutex<Vec<Copied>> = Mutex::new(Vec::new());
static PASS: Mutex<Vec<(PathBuf, String)>> = Mutex::new(Vec::new());

pub fn key(arc: &Path) -> (Option<SystemTime>, u64) {
    fs::metadata(arc).map(|m| (m.modified().ok(), m.len())).unwrap_or((None, 0))
}

/// The copy of an archive that was read before and did not change since.
pub fn cached(arc: &Path) -> Option<PathBuf> {
    let k = key(arc);
    let c = CACHE.lock().ok()?;
    c.iter().rev().find(|c| c.arc == arc && c.key == k && c.zip.is_file()).map(|c| c.zip.clone())
}

/// The password typed for an archive; it is kept until the program ends.
pub fn pass(arc: &Path) -> Option<String> {
    PASS.lock().ok()?.iter().find(|p| p.0 == arc).map(|p| p.1.clone())
}

/// Remembers a password; an empty one forgets it.
pub fn pass_set(arc: &Path, pw: &str) {
    if let Ok(mut p) = PASS.lock() {
        p.retain(|x| x.0 != arc);
        if !pw.is_empty() {
            p.push((arc.to_path_buf(), pw.to_string()));
        }
    }
}

/// Forgets the copy of an archive that was changed.
pub fn forget(arc: &Path) {
    if let Ok(mut c) = CACHE.lock() {
        c.retain(|c| {
            if c.arc == arc {
                // a reader that is still at it keeps the file; it goes at the end of the program
                c.zip.parent().into_iter().for_each(crate::ftptemp::arc_clear);
            }
            c.arc != arc
        });
    }
}

/// True for a ZIP file that is read as it is.
fn plain_zip(arc: &Path, conf: &Conf) -> bool {
    conf.own[3] && conf.kind_at(arc) == Some(Kind::Zip) && crate::arcfmt::split_parts(arc).is_none()
}

/// The ZIP file to read instead of `arc`: itself, or its copy. An archive that was not prepared
/// (or changed since) is copied on the spot, the way that needs no settings.
pub fn resolve(arc: &Path) -> io::Result<PathBuf> {
    if let Some(z) = cached(arc) {
        return Ok(z);
    }
    let conf = Conf::default();
    match conf.kind_at(arc) {
        None => Ok(arc.to_path_buf()),
        Some(_) if plain_zip(arc, &conf) => Ok(arc.to_path_buf()),
        Some(_) => prepare(arc, &conf, &AtomicBool::new(false), &Mutex::new(String::new())),
    }
}

/// Whether Enter opens a file as an archive: its name says so, or it has no ending and its first bytes do.
/// Documents that are ZIP files inside stay documents.
pub fn openable(conf: &Conf, path: &Path) -> bool {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    conf.kind(&name).is_some() || !name.contains('.') && crate::arcfmt::sniff(path).is_some()
}

/// True when `arc` can be listed right away.
pub fn ready(arc: &Path, conf: &Conf) -> bool {
    cached(arc).is_some()
        || plain_zip(arc, conf) && fs::File::open(arc).is_ok_and(|f| zip::ZipArchive::new(BufReader::new(f)).is_ok())
}

/// Makes `arc` readable: a plain ZIP file is its own answer, anything else is copied into a stored
/// ZIP file in the temp folder - once, as long as the archive does not change.
// ponytail: a big archive lies on the disk twice while the program runs; reading entries straight
// from each format would save that
pub fn prepare(arc: &Path, conf: &Conf, stop: &AtomicBool, note: &Mutex<String>) -> io::Result<PathBuf> {
    if let Some(z) = cached(arc) {
        return Ok(z);
    }
    let Some(kind) = conf.kind_at(arc) else {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "not an archive"));
    };
    if plain_zip(arc, conf) {
        match zip::ZipArchive::new(BufReader::new(fs::File::open(arc)?)) {
            Ok(_) => return Ok(arc.to_path_buf()),
            Err(e) if !conf.partial => return Err(oe(e)),
            Err(_) => {}
        }
    }
    crate::work::say(note, arc.display());
    // a folder of its own that nobody else can look into: what was locked lies open in it
    let dir = crate::ftptemp::arc_dir(crate::ftptemp::READ, conf.temp.as_deref())?;
    let (zip, tmp) = (dir.join("copy.zip"), dir.join("files"));
    let k = key(arc);
    let res = convert((arc, kind), conf, (&zip, &tmp), stop, note);
    let _ = fs::remove_dir_all(&tmp);
    match res {
        Ok(()) => {
            if let Ok(mut c) = CACHE.lock() {
                c.push(Copied { arc: arc.to_path_buf(), key: k, zip: zip.clone() });
            }
            Ok(zip)
        }
        Err(e) => {
            crate::ftptemp::arc_clear(&dir);
            // a password that did not help is asked for again
            pass_set(arc, "");
            Err(e)
        }
    }
}

fn convert(
    (arc, kind): (&Path, Kind),
    conf: &Conf,
    (zip, tmp): (&Path, &Path),
    stop: &AtomicBool,
    note: &Mutex<String>,
) -> io::Result<()> {
    let pw = pass(arc);
    let Some(parts) = crate::arcfmt::split_parts(arc) else {
        return convert_one((arc, kind), conf, (zip, tmp), pw.as_deref(), stop);
    };
    if kind == Kind::Zip && conf.own[3] {
        return crate::arcfmt::join_parts(&parts, zip, stop, note);
    }
    // the name without the number of the part tells what is inside
    let whole = tmp.with_extension("w");
    fs::create_dir_all(&whole)?;
    let one = whole.join(arc.file_stem().unwrap_or_default());
    let res = crate::arcfmt::join_parts(&parts, &one, stop, note)
        .and_then(|()| convert_one((&one, kind), conf, (zip, tmp), pw.as_deref(), stop));
    let _ = fs::remove_dir_all(&whole);
    res
}

fn convert_one(
    (arc, kind): (&Path, Kind),
    conf: &Conf,
    (zip, tmp): (&Path, &Path),
    pw: Option<&str>,
    stop: &AtomicBool,
) -> io::Result<()> {
    let own = match own_read((arc, kind), conf, (zip, tmp), pw, stop).map(|r| or_stopped(stop, r)) {
        Some(Ok(())) => return Ok(()),
        Some(Err(e)) if matches!(e.kind(), io::ErrorKind::Interrupted | io::ErrorKind::StorageFull) => return Err(e),
        Some(Err(e)) if pw.is_none() && locked(&e) => return Err(need_pass()),
        other => other.and_then(|r| r.err()),
    };
    // what the own code cannot read goes to the program for it, when there is one
    let res = unpack_line(kind, conf, arc, tmp, pw).and_then(|line| {
        let _ = fs::remove_dir_all(tmp);
        fs::create_dir_all(tmp)?;
        run_line(&Line { cwd: Some(tmp.into()), ..line }, stop)?;
        let mut out = Out::new(zip, stop)?;
        dir_to_zip(tmp, "", &mut out)?;
        out.finish()
    });
    match (res, own) {
        // without a program its lack is the news only where a program could have helped
        (Err(x), Some(e)) if x.kind() == io::ErrorKind::NotFound => {
            let lack = e.kind() == io::ErrorKind::Unsupported || kind == Kind::Rar && pw.is_some();
            Err(if lack { x } else { e })
        }
        (Err(x), _) if pw.is_none() && locked(&x) => Err(need_pass()),
        (r, _) => r,
    }
}

/// The ways to read without a packer program; nothing when the settings (or the format) leave none.
fn own_read(
    (arc, kind): (&Path, Kind),
    conf: &Conf,
    (zip, tmp): (&Path, &Path),
    pw: Option<&str>,
    stop: &AtomicBool,
) -> Option<io::Result<()>> {
    let file = || fs::File::open(arc).map(|f| BufReader::new(Halt(f, stop)));
    let with = |f: &mut dyn FnMut(&mut Out) -> io::Result<()>| {
        let mut out = Out::new(zip, stop)?;
        f(&mut out)?;
        out.finish()
    };
    let sys = || {
        let s = |p: &Path| p.text();
        // no password: of what comes here the tool opens nothing that is locked, and it would stand there for all to see
        let args = ["-xf".to_string(), s(arc), "-C".into(), s(tmp)];
        fs::create_dir_all(tmp)?;
        run_sys(kind, &args, stop)?;
        with(&mut |o| dir_to_zip(tmp, "", o))
    };
    Some(match kind {
        Kind::Zip if conf.own[3] => with(&mut |o| salvage(arc, o, conf.keep_broken)),
        k if k.is_tar() => match with(&mut |o| crate::arcfmt::tar_stream_read(kind, file()?, o)) {
            Err(e) if e.kind() == io::ErrorKind::Unsupported => sys(),
            r => r,
        },
        k if k.is_single() => with(&mut |o| {
            let name = arc.file_name().unwrap_or_default().text();
            // a name without the ending of its format stays whole
            let inner = match conf.kind(&name) {
                Some(_) => arc.file_stem().unwrap_or_default().text(),
                None => name,
            };
            o.file(&inner, file_stamp(&fs::metadata(arc)?))?;
            crate::arcfmt::single_read(kind, file()?, o).map(drop)
        }),
        Kind::Arj if conf.own[0] => with(&mut |o| arj_read(&mut file()?, o, pw.is_some())),
        Kind::Lha if conf.own[1] => with(&mut |o| lzh_read(&mut file()?, o)),
        Kind::Seven => with(&mut |o| crate::arcfmt::seven_read(arc, pw, o)),
        Kind::Rar if !conf.own[2] => return None,
        Kind::Rar | Kind::Sys => sys(),
        _ => return None,
    })
}

// ----- packing -----

/// One packing run, as the pack window describes it.
#[derive(Clone)]
pub struct Req {
    pub kind: Kind,
    pub arc: PathBuf,
    pub srcs: Vec<PathBuf>,
    /// keep the folders in the names
    pub paths: bool,
    /// take what the chosen folders hold
    pub recurse: bool,
    /// a chosen folder gives its content, not itself
    pub nobase: bool,
    /// the level, the password and what else the own writers go by
    pub how: ZipOpt,
    /// files of the same name in an archive that exists
    pub clash: Clash,
    /// megabytes per part; 0 = one file
    pub volume: u64,
    /// an archive that unpacks itself
    pub sfx: bool,
    /// the packed files are removed
    pub mv: bool,
    /// switches for 7-Zip itself, each one argument
    pub more: Vec<String>,
}

/// The path as the archive shows it: in the short form when `short` is set.
fn brief_path(p: &Path, short: bool) -> PathBuf {
    if short {
        crate::sys::short_path(p)
    } else {
        p.to_path_buf()
    }
}

/// The name of an entry: its path below `base` (`short_base` for the short form) with `paths`, else its file name.
fn entry_name(p: &Path, b: &Path, base: &Path, short_base: &Path, paths: bool) -> String {
    match (paths, b.strip_prefix(short_base)) {
        (true, Ok(rel)) => rel.text(),
        (true, Err(_)) => p.strip_prefix(base).unwrap_or(p).text(),
        (false, _) => b.file_name().unwrap_or_default().text(),
    }
}

/// The files and folders a packing run takes: (path, name in the archive, folder).
/// `short`: the names are the short (8.3) ones, where the system keeps such. A folder that cannot be listed is an error:
/// an archive without what it holds would pass for whole.
pub fn items(
    srcs: &[PathBuf],
    paths: bool,
    recurse: bool,
    nobase: bool,
    short: bool,
) -> io::Result<Vec<(PathBuf, String, bool)>> {
    let mut out = Vec::new();
    for src in srcs {
        let is_dir = fs::symlink_metadata(src).is_ok_and(|m| m.is_dir());
        // estimated: without "recursive" a chosen folder stays out altogether
        if is_dir && !recurse {
            continue;
        }
        let base =
            if is_dir && nobase && paths { src.clone() } else { src.parent().unwrap_or(Path::new("")).to_path_buf() };
        let short_base = brief_path(&base, short);
        crate::fsops::walk(src, &mut |p, d| {
            if p == base || (d && !paths) {
                return;
            }
            let name = entry_name(p, &brief_path(p, short), &base, &short_base, paths);
            out.push((p.to_path_buf(), name.replace('\\', "/"), d));
        })?;
    }
    Ok(out)
}

/// A file or folder with the time and size it had.
pub type Seen = (PathBuf, crate::watch::Stamp);

/// All that `srcs` hold now: whether they are still the same before they are deleted.
pub fn seen(srcs: &[PathBuf]) -> io::Result<Vec<Seen>> {
    let stamp = |p: &Path, dir| if dir { None } else { crate::watch::stamp(p) };
    let mut v: Vec<Seen> =
        items(srcs, true, true, false, false)?.into_iter().map(|(p, _, d)| (p.clone(), stamp(&p, d))).collect();
    v.sort();
    Ok(v)
}

/// Whether the own code does the packing; else a packer program.
pub fn own_way(req: &Req, conf: &Conf) -> bool {
    // what was added to the line of 7-Zip only the program understands
    let bare = req.kind != Kind::Seven || req.more.is_empty();
    own_kind(req.kind, req.volume == 0 && !req.sfx && bare, conf)
}

/// `plain`: one archive that does not unpack itself.
fn own_kind(kind: Kind, plain: bool, conf: &Conf) -> bool {
    match kind {
        Kind::Zip => conf.own_pack[0] && !conf.zip_7z && plain,
        // parts and self-extracting files are made by the program
        Kind::Seven => conf.own_pack[1] && plain,
        k => k.is_own(),
    }
}

/// Whether packing with a password shows it to the other programs of this computer (`plain` as above).
pub fn pack_shows(kind: Kind, volume: u64, sfx: bool, conf: &Conf) -> bool {
    let seven = kind == Kind::Seven || kind == Kind::Zip && !conf.zip_nt && (conf.zip_7z || volume > 0);
    match kind {
        k if own_kind(k, volume == 0 && !sfx, conf) => false,
        _ if seven => conf.prog(SEVEN).is_ok_and(|p| seven_console(&p).is_none()),
        Kind::Zip | Kind::Rar | Kind::Arj | Kind::Ace => true,
        _ => false,
    }
}

/// The same for unpacking the archive `arc`.
pub fn unpack_shows(arc: &Path, conf: &Conf) -> bool {
    let kind = match conf.kind_at(arc) {
        Some(Kind::Zip) if conf.own[3] => return false,
        // the own reader comes first, and it opens them
        Some(Kind::Seven) | None => return false,
        Some(k) => k,
    };
    unpack_line(kind, conf, arc, Path::new(""), Some("-")).is_ok_and(|l| l.shows_pass)
}

/// The names of a packing run as its program takes them, seen from the folder `cwd`.
fn line_names(req: &Req, cwd: &Path, short: bool) -> io::Result<Vec<String>> {
    let s = |p: &Path| p.text();
    if req.paths {
        let keep = |p: &&PathBuf| req.recurse || !fs::symlink_metadata(p).is_ok_and(|m| m.is_dir());
        let name = |p: &PathBuf| match short {
            true => crate::sys::short_path(p).file_name().map_or(s(p), |n| n.text()),
            false => s(p.strip_prefix(cwd).unwrap_or(p)),
        };
        // a name must not pass for a switch or a list of names
        let safe = |n: String| match n.starts_with(['-', '@', '/']) && !Path::new(&n).is_absolute() {
            true => format!(".{MAIN_SEPARATOR}{n}"),
            false => n,
        };
        Ok(req.srcs.iter().filter(keep).map(name).map(safe).collect())
    } else {
        // without folders in the names: every file by its whole path
        Ok(items(&req.srcs, false, req.recurse, false, false)?.iter().map(|i| s(&i.0)).collect())
    }
}

/// A switch that is only there sometimes.
fn on(c: bool, t: &str) -> Option<String> {
    c.then(|| t.to_string())
}

fn with(c: bool, t: String) -> Option<String> {
    c.then_some(t)
}

/// The switches of the 7-Zip program; with `talk` it asks for the password and gets it there.
fn seven_args(req: &Req, conf: &Conf, level: usize, talk: bool, zip: bool) -> Vec<Option<String>> {
    let (pw, vol) = (&req.how.pass, req.volume);
    let kind = if zip { "-tzip" } else { "-t7z" };
    let mut v = vec![on(true, "a"), on(true, kind), on(true, "-y"), Some(format!("-mx={level}"))];
    if !zip {
        // the run's own switch takes the place of the one from the settings; anything else would be a file name
        let more = || req.more.iter().filter(|m| m.starts_with('-'));
        let key = |s: &str| s.split('=').next().unwrap_or(s).to_lowercase();
        let kept = conf.seven_sw.iter().filter(|s| !more().any(|m| key(m) == key(s)));
        v.extend(kept.chain(more()).cloned().map(Some));
        v.extend([on(!pw.is_empty() && req.how.hide, "-mhe=on"), on(req.sfx, "-sfx")]);
    }
    v.extend(match talk {
        true => [on(true, "-p"), on(true, "-sccUTF-8")],
        false => [with(!pw.is_empty(), format!("-p{pw}")), None],
    });
    v.extend([with(vol > 0, format!("-v{vol}m")), on(req.mv, "-sdel")]);
    v
}

/// The 7-Zip program does this run: also for ZIP files in parts, or when the settings say so.
fn by_seven(req: &Req, conf: &Conf) -> bool {
    req.kind == Kind::Seven || req.kind == Kind::Zip && !conf.zip_nt && (conf.zip_7z || req.volume > 0)
}

/// The program and its arguments for a packing run, and the folder to start it in.
pub fn pack_line(req: &Req, conf: &Conf) -> io::Result<Line> {
    let cwd = req.srcs.first().and_then(|s| s.parent()).unwrap_or(Path::new(".")).to_path_buf();
    let short = match req.kind {
        Kind::Arj => !conf.long_arj,
        Kind::Zip => conf.short_zip,
        _ => false,
    };
    let s = |p: &Path| p.text();
    let names = line_names(req, &cwd, short)?;
    let (l, pw, vol) = (req.how.level.unwrap_or(6).clamp(0, 9) as usize, &req.how.pass, req.volume);
    let verb = |add: &str, mv: &str| Some(if req.mv { mv } else { add }.to_string());
    let has_pw = !pw.is_empty();
    let by_seven = by_seven(req, conf);
    let talk = if by_seven && has_pw { seven_console(&conf.prog(SEVEN)?) } else { None };
    let seven = |zip: bool| {
        let mut v = seven_args(req, conf, l, talk.is_some(), zip);
        // a "*" in a name is no wildcard
        v.push(on(names.iter().any(|n| n.contains(['*', '?'])), "-spd"));
        (SEVEN, v)
    };
    let (i, sw) = match req.kind {
        Kind::Arj => (
            ARJ,
            vec![
                verb("a", "m"),
                on(true, "-y"),
                on(req.recurse, "-r"),
                on(!req.paths, "-e"),
                Some(format!("-m{}", [0, 4, 3, 3, 2, 2, 1, 1, 1, 1][l])),
                with(has_pw, format!("-g{pw}")),
                with(vol > 0, format!("-v{}K", vol * 1024)),
                on(req.sfx, "-je"),
            ],
        ),
        Kind::Lha => (LHA, vec![verb("a", "m"), on(req.recurse, "-r2"), Some(format!("-x{}", req.paths as u8))]),
        Kind::Rar => (
            RAR,
            vec![
                on(true, "a"),
                on(true, "-y"),
                on(true, if req.recurse { "-r" } else { "-r-" }),
                on(!req.paths, "-ep"),
                Some(format!("-m{}", l.div_ceil(2))),
                with(has_pw, format!("-p{pw}")),
                with(vol > 0, format!("-v{vol}m")),
                on(req.sfx, "-sfx"),
                on(req.mv, "-df"),
            ],
        ),
        Kind::Uc2 => (UC2, vec![verb("a", "m"), on(req.recurse, "-s")]),
        Kind::Ace => (
            ACE,
            vec![
                verb("a", "m"),
                on(true, "-y"),
                on(req.recurse, "-r"),
                on(!req.paths, "-ep"),
                Some(format!("-m{}", l.div_ceil(2))),
                with(has_pw, format!("-p{pw}")),
                with(vol > 0, format!("-v{}", vol * 1024)),
                on(req.sfx, "-sfx"),
            ],
        ),
        Kind::Seven => seven(false),
        Kind::Zip if conf.zip_nt => (
            ZIP,
            vec![
                on(req.recurse, "-r"),
                Some(format!("-{l}")),
                on(!req.paths, "-j"),
                on(has_pw, "-P"),
                with(has_pw, pw.clone()),
                on(req.mv, "-m"),
                on(vol > 0, "-s"),
                with(vol > 0, format!("{vol}m")),
            ],
        ),
        // parts, and the 7-Zip tick box: the 7-Zip program writes the ZIP file
        Kind::Zip if by_seven => seven(true),
        Kind::Zip => (
            ZIP,
            vec![
                on(true, "-a"),
                on(req.recurse || req.paths, ["", "-P", "-r", "-rP"][req.recurse as usize * 2 + req.paths as usize]),
                on(true, ["-e0", "-es", "-es", "-ef", "-ef", "-en", "-en", "-en", "-ex", "-ex"][l]),
                with(has_pw, format!("-s{pw}")),
                on(req.mv, "-m"),
            ],
        ),
        Kind::Row(n) => {
            let row = conf
                .rows
                .get(n)
                .filter(|r| !r[3].trim().is_empty())
                .ok_or_else(|| cannot("no arguments to pack with"))?;
            let args = fill_args(&row[3], &[("%A", s(&req.arc))], ("%F", &names));
            return Ok(Line { prog: conf.find(&row[1])?, args, cwd: Some(cwd), ..Default::default() });
        }
        _ => return Err(cannot("this format can only be read")),
    };
    let mut args: Vec<String> = sw.into_iter().flatten().collect();
    args.push(s(&req.arc));
    let shows_pass = has_pw && talk.is_none() && !matches!(req.kind, Kind::Lha | Kind::Uc2);
    let input = if talk.is_some() { seven_pass(pw) } else { vec![] };
    let prog = talk.map_or_else(|| conf.prog(i), Ok)?;
    let mut line = Line { prog, args, cwd: Some(cwd), input, shows_pass, list: None };
    line.names(conf, req.kind, by_seven, names)?;
    Ok(line)
}

/// Packs, by the own code or a program. The packed files stay: a program that moves removes them
/// itself, and after the own way the caller does.
pub fn pack(req: &Req, conf: &Conf, stop: &AtomicBool, note: &Mutex<String>) -> io::Result<()> {
    crate::work::say(note, req.arc.display());
    if own_way(req, conf) {
        let mut add = items(&req.srcs, req.paths, req.recurse, req.nobase, conf.short_zip && req.kind == Kind::Zip)?;
        for a in &mut add {
            a.1.insert_str(0, &req.how.prefix);
        }
        let c = Change { add, clash: req.clash, ..Default::default() };
        return crate::arcedit::change((&req.arc, req.kind), conf, &c, &req.how, stop, note);
    }
    let newest = match req.how.newest {
        true => items(&req.srcs, false, true, false, false)?
            .iter()
            .filter_map(|i| fs::metadata(&i.0).ok()?.modified().ok())
            .max(),
        false => None,
    };
    let line = pack_line(req, conf)?;
    let _hold = crate::arcedit::hold(&req.arc, stop)?;
    run_line(&line, stop)?;
    forget(&req.arc);
    if let Some(t) = newest {
        // an archive in parts, or one that unpacks itself, got another name: it keeps its time
        let _ = crate::fsops::set_mtime(&req.arc, t);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder of its own in the temp folder; `TP_KEEP` leaves it there to look at.
    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("tp-pack-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn a_folder_becomes_a_zip_in_order_however_deep_it_is() {
        let t = tempfile::tempdir().unwrap();
        let (from, zip) = (t.path().join("from"), t.path().join("a.zip"));
        crate::fsops::deep_folder(&from);
        fs::create_dir(from.join("b")).unwrap();
        fs::write(from.join("b/in"), "x").unwrap();
        fs::write(from.join("e"), "y").unwrap();
        let stop = AtomicBool::new(false);
        let mut out = Out::new(&zip, &stop).unwrap();
        dir_to_zip(&from, "", &mut out).unwrap();
        out.finish().unwrap();
        let names = crate::fsops::zip_names(&zip).unwrap();
        let first: Vec<&str> = names.iter().take(5).map(|n| n.0.trim_end_matches('/')).collect();
        assert_eq!(first, ["a", "b", "b/in", "d", "d/d"]);
        assert_eq!((names.len() as u64, names.last().unwrap().0.as_str()), (crate::fsops::DEEP + 3, "e"));
    }

    fn done(d: &Path) {
        if std::env::var_os("TP_KEEP").is_none() {
            let _ = fs::remove_dir_all(d);
        }
    }

    fn conf(d: &Path) -> Conf {
        Conf { temp: Some(d.join("tmp")), rig: true, ..Default::default() }
    }

    /// What the copy of an archive holds, sorted: names (folders end in '/') and bytes.
    fn go(arc: &Path, c: &Conf) -> io::Result<Vec<(String, Vec<u8>)>> {
        let zip = prepare(arc, c, &AtomicBool::new(false), &Mutex::new(String::new()))?;
        let mut ar = zip::ZipArchive::new(fs::File::open(zip)?).map_err(oe)?;
        let mut all = Vec::new();
        for i in 0..ar.len() {
            let mut f = ar.by_index(i).map_err(oe)?;
            let mut v = Vec::new();
            f.read_to_end(&mut v)?;
            all.push((f.name().map_err(oe)?.to_string(), v));
        }
        all.sort();
        Ok(all)
    }

    fn names(got: &[(String, Vec<u8>)]) -> Vec<&str> {
        got.iter().map(|g| g.0.as_str()).collect()
    }

    fn req(kind: Kind, arc: PathBuf, srcs: Vec<PathBuf>) -> Req {
        Req {
            kind,
            arc,
            srcs,
            paths: true,
            recurse: true,
            nobase: false,
            how: ZipOpt { level: Some(6), ..Default::default() },
            clash: Clash::Ask,
            volume: 0,
            sfx: false,
            mv: false,
            more: vec![],
        }
    }

    // ----- packers for the tests: just enough of each format to feed the readers -----

    #[derive(Default)]
    struct Put {
        d: Vec<u8>,
        n: usize,
    }

    impl Put {
        fn bits(&mut self, v: u32, n: u32) {
            for i in (0..n).rev() {
                if self.n.is_multiple_of(8) {
                    self.d.push(0);
                }
                *self.d.last_mut().unwrap() |= ((v >> i & 1) as u8) << (7 - self.n % 8);
                self.n += 1;
            }
        }
    }

    enum Tok {
        Lit(u8),
        /// length, and how far back less one (8 to 15)
        Copy(usize, usize),
    }

    fn sample() -> (Vec<Tok>, Vec<u8>) {
        let mut toks: Vec<Tok> = b"abcdefghijkl".iter().map(|b| Tok::Lit(*b)).collect();
        toks.extend([Tok::Copy(20, 11), Tok::Lit(0), Tok::Lit(1)]);
        (toks, b"abcdefghijklabcdefghijklabcdefgh\0\x01".to_vec())
    }

    /// One block the -lh5- way; `pbit` is the width of the distance table's size.
    fn lzh_pack(toks: &[Tok], pbit: u32) -> Vec<u8> {
        let mut p = Put::default();
        p.bits(toks.len() as u32, 16);
        // the small table: its symbols 10 and 11 (lengths 8 and 9) get one bit each
        p.bits(12, 5);
        (0..3).for_each(|_| p.bits(0, 3));
        p.bits(3, 2);
        (0..4).for_each(|_| p.bits(0, 3));
        (0..2).for_each(|_| p.bits(1, 3));
        // the letters: 0 and 1 with eight bits, all others with nine
        p.bits(510, 9);
        (0..510).for_each(|s| p.bits((s >= 2) as u32, 1));
        // the distances: always slot 4
        p.bits(0, pbit);
        p.bits(4, pbit);
        let sym = |p: &mut Put, s: u32| if s < 2 { p.bits(s, 8) } else { p.bits(s + 2, 9) };
        for t in toks {
            match *t {
                Tok::Lit(b) => sym(&mut p, b as u32),
                Tok::Copy(len, pos) => {
                    sym(&mut p, len as u32 + 253);
                    p.bits(pos as u32 - 8, 3);
                }
            }
        }
        p.d
    }

    /// ARJ's method 4.
    fn arj4_pack(toks: &[Tok]) -> Vec<u8> {
        let mut p = Put::default();
        for t in toks {
            match *t {
                Tok::Lit(b) => p.bits(b as u32, 9),
                Tok::Copy(len, pos) => {
                    let v = len as u32 - 2;
                    let w = (v + 1).ilog2().min(7);
                    p.bits((1 << w) - 1, w);
                    if w < 7 {
                        p.bits(0, 1);
                    }
                    p.bits(v - ((1 << w) - 1), w);
                    p.bits(pos as u32, 10);
                }
            }
        }
        p.d
    }

    fn crc16(d: &[u8]) -> u16 {
        let mut s = io::sink();
        let mut c = Crc::new(&mut s);
        c.write_all(d).unwrap();
        c.sums().0
    }

    /// The extension fields of a test header as a chain: their bytes, and the length link in front of the first.
    fn lzh_chain(level: u8, dir: &str, name: &str) -> (Vec<u8>, u16) {
        let mut exts: Vec<Vec<u8>> = Vec::new();
        if level == 2 {
            exts.push([&[1u8][..], name.as_bytes()].concat());
        }
        if level > 0 && !dir.is_empty() {
            exts.push(std::iter::once(2).chain(dir.bytes().map(|c| if c == b'/' { 0xFF } else { c })).collect());
        }
        // each further header ends with the length of the next
        let (mut tail, mut next) = (Vec::new(), 0u16);
        for e in exts.iter().rev() {
            tail = [e.as_slice(), &next.to_le_bytes(), &tail].concat();
            next = e.len() as u16 + 2;
        }
        (tail, next)
    }

    /// One entry of an LZH file, with a header of the given level.
    fn lzh_entry(level: u8, method: &[u8; 5], dir: &str, name: &str, packed: &[u8], plain: &[u8]) -> Vec<u8> {
        let (tail, next) = lzh_chain(level, dir, name);
        let mut h = vec![0u8, 0];
        h.extend(method);
        h.extend((packed.len() as u32 + if level == 1 { tail.len() as u32 } else { 0 }).to_le_bytes());
        h.extend((plain.len() as u32).to_le_bytes());
        h.extend(if level == 2 { 1_000_000_000u32.to_le_bytes() } else { [0, 0, 0x21, 0x28] });
        h.extend([0x20, level]);
        if level < 2 {
            let n = if level == 0 { format!("{}{name}", dir.replace('/', "\\")) } else { name.to_string() };
            h.push(n.len() as u8);
            h.extend(n.bytes());
        }
        h.extend(crc16(plain).to_le_bytes());
        if level > 0 {
            h.push(b'M');
            h.extend(next.to_le_bytes());
        }
        if level == 2 {
            h.extend(&tail);
            let n = h.len() as u16;
            h[..2].copy_from_slice(&n.to_le_bytes());
        } else {
            h[0] = h.len() as u8 - 2;
            h[1] = h[2..].iter().fold(0u8, |a, b| a.wrapping_add(*b));
            h.extend(&tail);
        }
        h.extend(packed);
        h
    }

    /// A header of an ARJ file: the archive's own (kind 2), a file's (0) or a folder's (3).
    fn arj_head(flags: u8, kind: u8, method: u8, name: &str, packed: usize, plain: &[u8]) -> Vec<u8> {
        let mut h = vec![30u8, 11, 1, 0, flags | 0x10, method, kind, 0, 0, 0, 0x21, 0x28];
        h.extend((packed as u32).to_le_bytes());
        h.extend((plain.len() as u32).to_le_bytes());
        h.extend(crc32fast::hash(plain).to_le_bytes());
        h.extend([0u8; 6]);
        h.extend(name.bytes());
        h.extend([0, 0]);
        let mut out = vec![0x60, 0xEA];
        out.extend((h.len() as u16).to_le_bytes());
        out.extend(&h);
        out.extend(crc32fast::hash(&h).to_le_bytes());
        out.extend([0, 0]);
        out
    }

    #[test]
    fn old_names_that_are_not_utf8() {
        // both DOS pages spell these; the next only 850 as letters, the last only 437
        assert_eq!(dos_text(b"\x9abung a\x80\xe1.txt\0junk"), "Übung aÇß.txt");
        assert_eq!(dos_text(b"\xb5gua \x9b \xe0 \xe1"), "Água ø Ó ß");
        assert_eq!(dos_text(b"\x9b5 \x9e.txt"), "ø5 ×.txt");
        assert_eq!(dos_text(b"\xf4 \x84"), "⌠ ä");
        assert_eq!((dos_text("Übung".as_bytes()), text("Übung".as_bytes())), ("Übung".into(), "Übung".into()));
        // a TAR file comes from Unix
        assert_eq!(text(b"\xdcbung\0"), "Übung");
        // the same names out of a ZIP file, read by the ways the lists, the viewer and unpacking use
        let d = scratch("dosname");
        let mut w = zip::ZipWriter::new(io::Cursor::new(Vec::new()));
        w.start_file("AAbung.txt", SimpleFileOptions::default()).unwrap();
        w.write_all(b"x").unwrap();
        w.start_file("BBgua.txt", SimpleFileOptions::default()).unwrap();
        let mut raw = w.finish().unwrap().into_inner();
        for (from, to) in [(b"AA", b"\x9a\x9a"), (b"BB", b"\xb5\xb5")] {
            for i in 0..raw.len() - 1 {
                if raw[i..i + 2] == from[..] {
                    raw[i..i + 2].copy_from_slice(to);
                }
            }
        }
        fs::write(d.join("old.zip"), raw).unwrap();
        let mut names = crate::fsops::zip_names(&d.join("old.zip")).unwrap();
        names.sort();
        assert_eq!(names, [("ÁÁgua.txt".to_string(), false), ("ÜÜbung.txt".to_string(), false)]);
        // the page chosen in the window is read without help of the system
        assert_eq!(crate::tools::dos_dec(b"\xb5\x9b", 437), "╡¢");
        assert_eq!(crate::tools::dos_dec(b"\xb5\x9b", 850), "Áø");
        done(&d);
    }

    #[test]
    fn formats_by_name() {
        let k = |n: &str| kind(n);
        assert_eq!(
            [k("a.TAR.GZ"), k("a.tgz"), k("a.gz"), k("a.tar")],
            [Some(Kind::Tgz), Some(Kind::Tgz), Some(Kind::Gz), Some(Kind::Tar)]
        );
        assert_eq!(
            [k("a.7z"), k("a.JAR"), k("a.lzh"), k("a.tar.xz"), k("a.tbz2"), k("a.tzst")],
            [
                Some(Kind::Seven),
                Some(Kind::Zip),
                Some(Kind::Lha),
                Some(Kind::TarXz),
                Some(Kind::TarBz2),
                Some(Kind::TarZst)
            ]
        );
        assert_eq!([k("a.txt"), k("zip"), k("")], [None, None, None]);
        // the table of further packers comes first - for 7z only when the settings want that
        let row = |e: &str| [e, "p", "", ""].map(String::from);
        let mut c = Conf { rows: vec![row("*.xyz"), row("7z"), row("")], ..Default::default() };
        assert_eq!(
            [c.kind("a.XYZ"), c.kind("a.7z"), c.kind("a.zip")],
            [Some(Kind::Row(0)), Some(Kind::Row(1)), Some(Kind::Zip)]
        );
        c.row_7z = false;
        assert_eq!(c.kind("a.7z"), Some(Kind::Seven));
    }

    #[test]
    fn lzh_files_are_read() {
        let d = scratch("lzh");
        let (toks, plain) = sample();
        let mut a = Vec::new();
        a.extend(lzh_entry(0, b"-lh0-", "", "stored.txt", &plain, &plain));
        a.extend(lzh_entry(1, b"-lhd-", "sub/", "", &[], &[]));
        a.extend(lzh_entry(1, b"-lh5-", "sub/", "five.txt", &lzh_pack(&toks, 4), &plain));
        a.extend(lzh_entry(2, b"-lh7-", "sub/deep/", "seven.txt", &lzh_pack(&toks, 5), &plain));
        a.extend(lzh_entry(0, b"-lh6-", "old/", "six.txt", &lzh_pack(&toks, 5), &plain));
        a.push(0);
        let arc = d.join("a.lzh");
        fs::write(&arc, &a).unwrap();
        let c = conf(&d);
        let got = go(&arc, &c).unwrap();
        assert_eq!(names(&got), ["old/six.txt", "stored.txt", "sub/", "sub/deep/seven.txt", "sub/five.txt"]);
        assert!(got.iter().all(|g| g.0.ends_with('/') || g.1 == plain));
        // the copy is made once, as long as the archive stays what it is
        assert_eq!(cached(&arc), resolve(&arc).ok());
        assert!(ready(&arc, &c));
        // a wrong check sum is an error, and nothing half-done stays
        a[34] ^= 1;
        let arc = d.join("b.lzh");
        fs::write(&arc, &a).unwrap();
        let e = go(&arc, &c).unwrap_err();
        assert_eq!(e.to_string(), "stored.txt: CRC error");
        assert!(cached(&arc).is_none() && !ready(&arc, &c));
        // without the own reader the program is asked for - there is none here
        let e = go(&arc, &Conf { own: [false; 4], ..c }).unwrap_err();
        assert_eq!((e.kind(), e.to_string()), (io::ErrorKind::NotFound, "lha32.exe".to_string()));
        done(&d);
    }

    #[test]
    fn arj_files_are_read() {
        let d = scratch("arj");
        let (toks, plain) = sample();
        let (one, four) = (lzh_pack(&toks, 5), arj4_pack(&toks));
        let build = |flags: u8| {
            let mut a = arj_head(0, 2, 0, "a.arj", 0, &[]);
            a.extend(arj_head(flags, 0, 0, "zero.txt", plain.len(), &plain));
            a.extend(&plain);
            a.extend(arj_head(0, 3, 0, "sub", 0, &[]));
            a.extend(arj_head(0, 0, 1, "sub/one.txt", one.len(), &plain));
            a.extend(&one);
            a.extend(arj_head(0, 0, 4, "sub/four.txt", four.len(), &plain));
            a.extend(&four);
            a.extend([0x60, 0xEA, 0, 0]);
            a
        };
        let arc = d.join("a.arj");
        fs::write(&arc, build(0)).unwrap();
        let c = conf(&d);
        let got = go(&arc, &c).unwrap();
        assert_eq!(names(&got), ["sub/", "sub/four.txt", "sub/one.txt", "zero.txt"]);
        assert!(got.iter().all(|g| g.0.ends_with('/') || g.1 == plain));
        // scrambled with a password: asked for; with one at hand only the ARJ program could go on
        let arc = d.join("locked.arj");
        fs::write(&arc, build(1)).unwrap();
        assert!(wants_pass(&go(&arc, &c).unwrap_err()));
        pass_set(&arc, "secret");
        assert_eq!(go(&arc, &c).unwrap_err().kind(), io::ErrorKind::NotFound);
        assert_eq!(pass(&arc), None);
        done(&d);
    }

    #[test]
    fn tar_folder_with_data_leaves_the_file_before_alone() {
        let d = scratch("tardir");
        let mut t = Vec::new();
        // a folder of the file type with data, one of the folder type whose size stands for no data, then a file again
        let entries = [
            ("a.txt", b'0', 5, &b"hello"[..]),
            ("sub/", b'0', 3, &b"xyz"[..]),
            ("dir/", b'5', 4096, &b""[..]),
            ("b.txt", b'0', 1, &b"!"[..]),
        ];
        for (name, typ, size, body) in entries {
            let hd = Hd { typ, size, secs: 0, mode: 0o644, link: &[] };
            t.extend(tar_head(name.as_bytes(), b"", &hd, true));
            t.extend(body);
            t.resize(t.len().next_multiple_of(512), 0);
        }
        t.extend([0u8; 1024]);
        let arc = d.join("x.tar");
        fs::write(&arc, &t).unwrap();
        let got = go(&arc, &conf(&d)).unwrap();
        assert_eq!(names(&got), ["a.txt", "b.txt", "dir/", "sub/"]);
        assert_eq!((got[0].1.as_slice(), got[1].1.as_slice()), (&b"hello"[..], &b"!"[..]));
        done(&d);
    }

    /// Names that lead up or name a place of their own, and links out of the folder: all of it stays inside.
    #[test]
    fn nothing_of_an_archive_lands_outside() {
        let d = scratch("outside");
        let far = d.join("evil").text();
        let files = ["good.txt", "../evil", "a/../../evil", "..\\evil", "/evil", &far, "up/evil", "deep/up/evil"];
        let up = d.text();
        let links = [("up", ".."), ("deep/up", "../.."), ("there", up.as_str()), ("loop", "a/../../evil")];

        let mut zip = zip::ZipWriter::new(fs::File::create(d.join("x.zip")).unwrap());
        let mut tar = Vec::new();
        for (name, to) in links {
            zip.add_symlink(name, to, SimpleFileOptions::default()).unwrap();
            let hd = Hd { typ: b'2', size: 0, secs: 0, mode: 0o777, link: to.as_bytes() };
            tar.extend(tar_head(name.as_bytes(), b"", &hd, true));
        }
        let mut seven = sevenz_rust2::ArchiveWriter::create(d.join("x.7z")).unwrap();
        for name in files {
            zip.start_file(name, SimpleFileOptions::default()).unwrap();
            zip.write_all(b"!").unwrap();
            tar.extend(tar_head(
                name.as_bytes(),
                b"",
                &Hd { typ: b'0', size: 1, secs: 0, mode: 0o644, link: &[] },
                true,
            ));
            tar.push(b'!');
            tar.resize(tar.len().next_multiple_of(512), 0);
            seven.push_archive_entry(sevenz_rust2::ArchiveEntry::new_file(name), Some(&b"!"[..])).unwrap();
        }
        zip.finish().unwrap();
        seven.finish().unwrap();
        tar.extend([0u8; 1024]);
        fs::write(d.join("x.tar"), tar).unwrap();

        for arc in ["x.zip", "x.tar", "x.7z"] {
            let to = d.join(format!("{arc}-box/to"));
            fs::create_dir_all(&to).unwrap();
            let zip = prepare(&d.join(arc), &conf(&d), &AtomicBool::new(false), &Mutex::new(String::new())).unwrap();
            // the names are in there as they were written, or nothing is tested
            assert!(arc != "x.zip" || fs::read(&zip).unwrap().windows(7).any(|w| w == b"../evil"));
            let mut j = crate::fsops::Job::unpack("t", &zip, "", None, &to).unwrap();
            while !j.step(std::time::Duration::from_millis(50)) {
                assert!(j.ask.is_none(), "{arc}: {:?}", j.ask);
            }
            assert_eq!(fs::read(to.join("good.txt")).unwrap(), b"!", "{arc}");
            assert_eq!(fs::read_dir(to.parent().unwrap()).unwrap().count(), 1, "{arc}");
            assert!(!d.join("evil").exists() && !Path::new("/evil").exists(), "{arc}");
            crate::fsops::walk(&to, &mut |p, _| assert!(!p.is_symlink(), "{}", p.display())).unwrap();
        }
        done(&d);
    }

    #[test]
    fn tar_and_gz_go_both_ways() {
        let d = scratch("tar");
        let (dir60, file60) = ("d".repeat(60), "f".repeat(60));
        fs::create_dir_all(d.join("src").join(&dir60)).unwrap();
        fs::write(d.join("src/a.txt"), "alpha").unwrap();
        fs::write(d.join("src").join(&dir60).join(&file60), "long").unwrap();
        let c = conf(&d);
        let (stop, note) = (AtomicBool::new(false), Mutex::new(String::new()));
        let mut want = vec![
            ("src/".to_string(), vec![]),
            ("src/a.txt".into(), b"alpha".to_vec()),
            (format!("src/{dir60}/"), vec![]),
            (format!("src/{dir60}/{file60}"), b"long".to_vec()),
        ];
        want.sort();
        for (kind, name, gnu) in [
            (Kind::Tar, "gnu.tar", true),
            (Kind::Tar, "posix.tar", false),
            (Kind::Tgz, "x.tgz", true),
            (Kind::Tgz, "x.tar.gz", false),
        ] {
            let r = req(kind, d.join(name), vec![d.join("src")]);
            let c = Conf { gnu_tar: gnu, ..c.clone() };
            assert!(own_way(&r, &c));
            pack(&r, &c, &stop, &note).unwrap();
            assert_eq!(go(&r.arc, &c).unwrap(), want, "{name}");
            assert_eq!(pack(&r, &c, &stop, &note).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        }
        // plain POSIX has no room for a name of 120 letters; the half-written file goes again
        fs::write(d.join("src").join("n".repeat(120)), "x").unwrap();
        let r = req(Kind::Tar, d.join("long.tar"), vec![d.join("src")]);
        let e = pack(&r, &Conf { gnu_tar: false, ..c.clone() }, &stop, &note).unwrap_err();
        assert!(e.to_string().ends_with("the name is too long for this kind of TAR file") && !r.arc.exists(), "{e}");
        pack(&r, &c, &stop, &note).unwrap();
        assert_eq!(go(&r.arc, &c).unwrap().len(), 5);
        fs::remove_file(d.join("src").join("n".repeat(120))).unwrap();

        // what the tick boxes of the pack window make of the names
        let list = |paths, recurse, nobase| {
            let mut n: Vec<String> =
                items(&[d.join("src")], paths, recurse, nobase, false).unwrap().into_iter().map(|i| i.1).collect();
            n.sort();
            n
        };
        assert_eq!(list(true, true, true), ["a.txt".to_string(), dir60.clone(), format!("{dir60}/{file60}")]);
        assert_eq!(list(false, true, false), ["a.txt", file60.as_str()]);
        assert!(list(true, false, false).is_empty());

        // GZ holds one file; the archive can take the time of its newest file
        let r = req(Kind::Gz, d.join("a.txt.gz"), vec![d.join("src")]);
        assert_eq!(pack(&r, &c, &stop, &note).unwrap_err().to_string(), "this format holds exactly one file");
        let then = SystemTime::UNIX_EPOCH + Duration::from_secs(1_500_000_000);
        crate::fsops::set_mtime(&d.join("src/a.txt"), then).unwrap();
        let mut r = req(Kind::Gz, d.join("a.txt.gz"), vec![d.join("src/a.txt")]);
        r.how.newest = true;
        pack(&r, &c, &stop, &note).unwrap();
        assert_eq!(fs::metadata(&r.arc).unwrap().modified().unwrap(), then);
        assert_eq!(go(&r.arc, &c).unwrap(), [("a.txt".to_string(), b"alpha".to_vec())]);
        done(&d);
    }

    #[test]
    fn cut_zip_files_are_saved() {
        let d = scratch("cut");
        let text: Vec<u8> = (0..4000u32).flat_map(|i| format!("{} ", i * 7919 % 1000).into_bytes()).collect();
        let whole = d.join("whole.zip");
        let mut w = zip::ZipWriter::new(fs::File::create(&whole).unwrap());
        w.start_file("one.txt", SimpleFileOptions::default()).unwrap();
        w.write_all(b"first").unwrap();
        w.add_directory("dir", SimpleFileOptions::default()).unwrap();
        w.start_file("dir/two.txt", SimpleFileOptions::default()).unwrap();
        w.write_all(&text).unwrap();
        w.finish().unwrap();
        let bytes = fs::read(&whole).unwrap();
        let dir_at = bytes.windows(4).position(|w| w == b"PK\x01\x02").unwrap();
        let c = conf(&d);
        // whole: the file itself is read
        assert_eq!(prepare(&whole, &c, &AtomicBool::new(false), &Mutex::new(String::new())).unwrap(), whole);
        // the directory at the end is gone: an error, unless the settings allow such files
        let arc = d.join("nodir.zip");
        fs::write(&arc, &bytes[..dir_at]).unwrap();
        assert!(go(&arc, &c).is_err() && !ready(&arc, &c));
        let partial = Conf { partial: true, ..c.clone() };
        let got = go(&arc, &partial).unwrap();
        assert_eq!(names(&got), ["dir/", "dir/two.txt", "one.txt"]);
        assert!(got[1].1 == text && got[2].1 == b"first");
        // cut in the middle of a file: that one stays out - or in, as far as it goes
        let arc = d.join("cut.zip");
        fs::write(&arc, &bytes[..dir_at - 500]).unwrap();
        assert_eq!(names(&go(&arc, &partial).unwrap()), ["dir/", "one.txt"]);
        let arc = d.join("cut2.zip");
        fs::write(&arc, &bytes[..dir_at - 500]).unwrap();
        let got = go(&arc, &Conf { keep_broken: true, ..partial }).unwrap();
        assert_eq!(names(&got), ["dir/", "dir/two.txt", "one.txt"]);
        assert!(!got[1].1.is_empty() && text.starts_with(&got[1].1));
        done(&d);
    }

    #[test]
    fn packer_programs_get_their_lines() {
        // a whole path is taken as it is; a name alone is looked for on this computer
        let far = |n: &str| std::env::temp_dir().join(n).display().to_string();
        let progs = Conf::default().progs.map(|n| far(&n));
        let c = Conf { progs, seven_sw: vec!["-m0=LZMA2:d=64m".into()], ..Default::default() };
        let r = |kind, arc: &str| Req {
            how: ZipOpt { level: Some(9), pass: "pw".into(), hide: true, ..Default::default() },
            volume: 10,
            mv: true,
            ..req(kind, arc.into(), vec!["C:/data/a.txt".into()])
        };
        let line = |r: &Req, c: &Conf| {
            let mut l = pack_line(r, c).unwrap();
            assert_eq!(l.cwd.as_deref(), Some(Path::new("C:/data")));
            // the names of 7-Zip lie in a file, which goes with the line
            if let Some(f) = &l.list {
                assert_eq!(l.args.pop().unwrap(), format!("@{}", f.display()));
                l.args.push(format!("[{}]", fs::read_to_string(f).unwrap().trim_end()));
            }
            assert_eq!(l.shows_pass, l.args.iter().any(|a| a.contains("pw")), "{:?}", l.args);
            format!("{} {}", l.prog.file_name().unwrap().to_string_lossy(), l.args.join(" "))
        };
        assert_eq!(line(&r(Kind::Rar, "x.rar"), &c), "rar.exe a -y -r -m5 -ppw -v10m -df x.rar a.txt");
        assert_eq!(line(&r(Kind::Arj, "x.arj"), &c), "arj32.exe m -y -r -m1 -gpw -v10240K x.arj a.txt");
        assert_eq!(line(&r(Kind::Ace, "x.ace"), &c), "winace.exe m -y -r -m5 -ppw -v10240 x.ace a.txt");
        assert_eq!(line(&r(Kind::Lha, "x.lzh"), &c), "lha32.exe m -r2 -x1 x.lzh a.txt");
        assert_eq!(line(&r(Kind::Uc2, "x.uc2"), &c), "uc.exe m -s x.uc2 a.txt");
        assert_eq!(
            line(&r(Kind::Seven, "x.7z"), &c),
            "7zg.exe a -t7z -y -mx=9 -m0=LZMA2:d=64m -mhe=on -ppw -v10m -sdel x.7z -scsUTF-8 [\"a.txt\"]"
        );
        // a switch of the run itself stands for the one of the settings; what is none is left out
        let own = Req { more: vec!["-m0=PPMd".into(), "b.txt".into()], volume: 0, ..r(Kind::Seven, "x.7z") };
        assert_eq!(line(&own, &c), "7zg.exe a -t7z -y -mx=9 -m0=PPMd -mhe=on -ppw -sdel x.7z -scsUTF-8 [\"a.txt\"]");
        assert!(!own_way(&own, &c));
        // ZIP: in parts through the 7-Zip program; else the ZIP program, with one of two sets of switches
        assert_eq!(
            line(&r(Kind::Zip, "x.zip"), &c),
            "7zg.exe a -tzip -y -mx=9 -ppw -v10m -sdel x.zip -scsUTF-8 [\"a.txt\"]"
        );
        let plain = Req {
            volume: 0,
            paths: false,
            recurse: false,
            how: ZipOpt { level: Some(0), ..Default::default() },
            mv: false,
            sfx: true,
            ..r(Kind::Zip, "x.zip")
        };
        assert_eq!(line(&plain, &c), "pkzip.exe -a -e0 x.zip C:/data/a.txt");
        assert_eq!(line(&Req { volume: 0, ..r(Kind::Zip, "x.zip") }, &c), "pkzip.exe -a -rP -ex -spw -m x.zip a.txt");
        assert_eq!(
            line(&r(Kind::Zip, "x.zip"), &Conf { zip_nt: true, ..c.clone() }),
            "pkzip.exe -r -9 -P pw -m -s 10m x.zip a.txt"
        );
        assert_eq!(
            line(&Req { sfx: true, ..plain.clone() }, &Conf { zip_7z: true, ..c.clone() }),
            "7zg.exe a -tzip -y -mx=0 x.zip -scsUTF-8 [\"C:/data/a.txt\"]"
        );
        assert!(pack_line(&r(Kind::Tar, "x.tar"), &c).is_err());

        // who packs
        let easy = req(Kind::Zip, "x.zip".into(), vec![]);
        assert!(own_way(&easy, &c) && !own_way(&r(Kind::Zip, "x.zip"), &c));
        assert!(!own_way(&easy, &Conf { zip_7z: true, ..c.clone() }));
        assert!(!own_way(&easy, &Conf { own_pack: [false, true], ..c.clone() }));
        let seven = Req { kind: Kind::Seven, ..easy.clone() };
        assert!(own_way(&seven, &c) && !own_way(&Req { sfx: true, ..seven.clone() }, &c));
        assert!(!own_way(&seven, &Conf { own_pack: [true, false], ..c.clone() }));
        assert!(own_way(&Req { kind: Kind::Tgz, ..easy.clone() }, &c));
        assert!(!own_way(&Req { kind: Kind::Rar, ..easy }, &c));

        // unpacking: everything into one folder
        let un = |kind, c: &Conf, pw| {
            let l = unpack_line(kind, c, Path::new("x.arc"), Path::new("out"), pw).unwrap();
            assert_eq!(l.shows_pass, l.args.iter().any(|a| a.contains("pw")), "{:?}", l.args);
            format!("{} {}", l.prog.file_name().unwrap().to_string_lossy(), l.args.join(" "))
                .replace(MAIN_SEPARATOR, "/")
        };
        assert_eq!(un(Kind::Rar, &c, None), "rar.exe x -y -p- x.arc out/");
        assert_eq!(un(Kind::Rar, &c, Some("pw")), "rar.exe x -y -ppw x.arc out/");
        assert_eq!(un(Kind::Arj, &c, Some("pw")), "arj32.exe x -y -gpw x.arc out/");
        assert_eq!(un(Kind::Uc2, &c, None), "uc.exe x x.arc #out/");
        assert_eq!(un(Kind::Seven, &c, None), "7zg.exe x -y -oout x.arc");
        assert_eq!(un(Kind::Zip, &c, Some("pw")), "pkunzip.exe -d -o -spw x.arc out/");
        assert_eq!(un(Kind::Zip, &Conf { zip_nt: true, ..c.clone() }, Some("pw")), "pkunzip.exe -o -P pw x.arc -d out");

        // the table of further packers: %A the archive, %D the folder, %F the files
        let rows = vec![
            ["xyz", &far("xyz.exe"), "x \"%A\" -o%D", "a %A -- %F"].map(String::from),
            ["ro", &far("ro.exe"), " ", ""].map(String::from),
        ];
        let c = Conf { rows, ..c };
        assert_eq!(un(Kind::Row(0), &c, None), "xyz.exe x x.arc -oout");
        assert_eq!(line(&r(Kind::Row(0), "x.xyz"), &c), "xyz.exe a x.xyz -- a.txt");
        assert_eq!(pack_line(&r(Kind::Row(1), "x.ro"), &c).err().unwrap().kind(), io::ErrorKind::Unsupported);
        assert_eq!(
            unpack_line(Kind::Row(1), &c, Path::new("a"), Path::new("b"), None).err().unwrap().kind(),
            io::ErrorKind::NotFound
        );
        // the console program of 7-Zip is told the password; so many names go in a list where the line would burst
        let c7 = Conf { progs: Conf::default().progs.map(|n| far(&n.replace("7zg", "7zz"))), ..c.clone() };
        let l = pack_line(&r(Kind::Seven, "x.7z"), &c7).unwrap();
        assert!(!l.shows_pass && l.input == b"pw\npw\n" && l.args.contains(&"-p".into()), "{:?}", l.args);
        let l = unpack_line(Kind::Seven, &c7, Path::new("a"), Path::new("b"), Some("pw")).unwrap();
        assert!(!l.shows_pass && l.input == b"pw\npw\n" && !l.args.iter().any(|a| a.starts_with("-p")), "{:?}", l.args);
        assert!(pack_shows(Kind::Rar, 0, false, &c7) && pack_shows(Kind::Seven, 5, false, &c));
        assert!(!pack_shows(Kind::Seven, 5, false, &c7) && !pack_shows(Kind::Zip, 0, false, &c7));
        let many: Vec<PathBuf> = (0..60_000).map(|i| format!("C:/data/a long name {i}.txt").into()).collect();
        for (kind, sign) in [(Kind::Rar, "@"), (Kind::Arj, "!"), (Kind::Zip, "-@")] {
            let conf = Conf { zip_nt: true, ..c.clone() };
            let l = pack_line(&Req { srcs: many.clone(), ..r(kind, "x") }, &conf).unwrap();
            assert!(l.args.len() < 20 && l.args.last().unwrap().starts_with(sign), "{:?}", l.args);
            let all = l.list.as_ref().map_or(l.input.clone(), |f| fs::read(f).unwrap());
            assert!(all.len() > 60_000 * 20, "{}", all.len());
        }
        // the test rig starts nothing that is not named with its whole path
        assert_eq!(
            pack_line(&r(Kind::Rar, "x.rar"), &Conf { rig: true, ..Default::default() }).err().unwrap().kind(),
            io::ErrorKind::NotFound
        );
    }

    /// 7-Zip itself, where it is installed: it takes the names from a list and the password from its input.
    #[test]
    fn seven_zip_takes_names_and_password_unseen() {
        let near = Path::new("C:/Program Files/7-Zip/7zG.exe");
        let path = std::env::var_os("PATH").unwrap_or_default();
        let mut found = std::env::split_paths(&path).flat_map(|d| ["7zz", "7z"].map(|n| d.join(n)));
        let Some(prog) =
            (if cfg!(windows) { Some(near.into()) } else { found.next() }).filter(|p: &PathBuf| p.is_file())
        else {
            eprintln!("no 7-Zip here: skipped");
            return;
        };
        let d = scratch("7zip");
        let mut names = vec!["a b.txt", "-x.txt", "@l.txt", "\u{e4}\u{416}.txt"];
        names.extend(cfg!(unix).then_some(" *\"q\" "));
        for n in &names {
            fs::write(d.join(n), n).unwrap();
        }
        let mut c = conf(&d);
        c.progs[SEVEN] = prog.display().to_string();
        c.own_pack = [false; 2];
        (c.zip_7z, c.own[3]) = (true, false);
        let srcs: Vec<PathBuf> = names.iter().map(|n| d.join(n)).collect();
        // 7-Zip takes only plain letters for a ZIP file
        for (kind, name, pw) in [(Kind::Seven, "x.7z", "ge \"\u{fc}\u{416} "), (Kind::Zip, "x.zip", "ge \"heim ")] {
            let how = ZipOpt { pass: pw.into(), hide: true, ..Default::default() };
            let q = Req { how, ..req(kind, d.join(name), srcs.clone()) };
            assert!(!pack_shows(kind, 0, false, &c) && !own_way(&q, &c));
            pack(&q, &c, &AtomicBool::new(false), &Mutex::new(String::new())).unwrap();
            // the program unpacks it the same way
            let out = d.join(format!("{name}.out"));
            let get =
                |pw| run_line(&unpack_line(Kind::Seven, &c, &q.arc, &out, Some(pw)).unwrap(), &AtomicBool::new(false));
            assert!(get("wrong").is_err());
            let _ = fs::remove_dir_all(&out);
            get(pw).unwrap();
            for n in &names {
                assert_eq!(fs::read_to_string(out.join(n)).unwrap(), *n, "{name}");
            }
        }
        assert!(!fs::read_dir(d.join("tmp")).unwrap().any(|e| e
            .unwrap()
            .file_name()
            .to_string_lossy()
            .ends_with(".lst")));
        done(&d);
    }

    /// What only the system's own tool reads: further formats, and files with holes. Skipped where the tool
    /// that makes them is missing.
    #[test]
    fn the_systems_tool_reads_the_rest() {
        let d = scratch("sys");
        fs::write(d.join("a.txt"), "alpha").unwrap();
        let tool = if cfg!(windows) { "tar" } else { "bsdtar" };
        for (name, format) in [("x.iso", "iso9660"), ("x.cpio", "newc")] {
            let arg = format!("--format={format}");
            let made = Command::new(tool).current_dir(&d).args(["-cf", name, &arg, "a.txt"]).output();
            if !made.is_ok_and(|o| o.status.success()) {
                eprintln!("{tool} does not make {name}: skipped");
                continue;
            }
            let got = go(&d.join(name), &conf(&d)).unwrap();
            let file = got.iter().find(|g| g.0.eq_ignore_ascii_case("a.txt")).unwrap();
            assert_eq!(file.1, b"alpha", "{name}");
        }
        #[cfg(unix)]
        {
            let holes = fs::File::create(d.join("holes")).unwrap();
            std::os::unix::fs::FileExt::write_all_at(&holes, b"end", 1 << 20).unwrap();
            for format in ["gnu", "pax"] {
                let arc = format!("{format}.tar");
                let arg = format!("--format={format}");
                let made = Command::new("tar").current_dir(&d).args(["-Scf", &arc, &arg, "holes"]).status();
                assert!(made.unwrap().success());
                let got = go(&d.join(&arc), &conf(&d)).unwrap();
                assert!(names(&got) == ["holes"] && got[0].1.len() == (1 << 20) + 3 && got[0].1.ends_with(b"end"));
            }
        }
        done(&d);
    }

    /// Programs at work: stand-ins written as scripts, and the system's own archive tool.
    #[cfg(windows)]
    #[test]
    fn programs_are_run() {
        let d = scratch("prog");
        fs::create_dir_all(d.join("src/sub")).unwrap();
        fs::write(d.join("src/a.txt"), "alpha").unwrap();
        fs::write(d.join("src/sub/b.txt"), "beta").unwrap();
        let (stop, note) = (AtomicBool::new(false), Mutex::new(String::new()));
        // an "unpacker" that puts the archive itself into the folder, and one that gives up
        fs::write(d.join("un.cmd"), "@echo off\r\ncopy \"%~1\" \"%~2\\inside.txt\" >nul\r\n").unwrap();
        fs::write(d.join("no.cmd"), "@echo off\r\necho Wrong password for %1\r\nexit /b 3\r\n").unwrap();
        fs::write(d.join("pk.cmd"), "@echo off\r\necho %2 %3> \"%~1\"\r\n").unwrap();
        let s = |n: &str| d.join(n).display().to_string();
        let row = |e: &str, p: &str| [e.to_string(), s(p), "%A %D".to_string(), "%A %F".to_string()];
        let c = Conf { rows: vec![row("foo", "un.cmd"), row("bar", "no.cmd"), row("pk", "pk.cmd")], ..conf(&d) };
        fs::write(d.join("x.foo"), "the bytes").unwrap();
        fs::write(d.join("x.bar"), "the bytes").unwrap();
        assert_eq!(go(&d.join("x.foo"), &c).unwrap(), [("inside.txt".to_string(), b"the bytes".to_vec())]);
        assert!(wants_pass(&go(&d.join("x.bar"), &c).unwrap_err()));
        // with a password at hand the program's own words come back
        pass_set(&d.join("x.bar"), "pw");
        let e = go(&d.join("x.bar"), &c).unwrap_err().to_string();
        assert!(e.starts_with("no.cmd: ") && e.contains("Wrong password for"), "{e}");
        // packing: the program gets the archive and the names, and starts beside the files
        let r = req(Kind::Row(2), d.join("x.pk"), vec![d.join("src/a.txt"), d.join("src/sub")]);
        pack(&r, &c, &stop, &note).unwrap();
        assert_eq!(fs::read_to_string(&r.arc).unwrap().trim(), "a.txt sub");
        // a stopped run ends the program
        fs::write(d.join("wait.cmd"), "@echo off\r\nping -n 6 127.0.0.1 >nul\r\n").unwrap();
        let t = std::time::Instant::now();
        let e = run(&d.join("wait.cmd"), &[], None, &AtomicBool::new(true)).unwrap_err();
        assert!(e.kind() == io::ErrorKind::Interrupted && t.elapsed() < Duration::from_secs(10));

        // 7-Zip through the system's archive tool, there and back
        let mut want = vec![
            ("src/".to_string(), vec![]),
            ("src/a.txt".into(), b"alpha".to_vec()),
            ("src/sub/".into(), vec![]),
            ("src/sub/b.txt".into(), b"beta".to_vec()),
        ];
        for (how, level) in [(0, 6), (1, 1), (2, 9), (3, 5), (0, 0)] {
            let mut r = req(Kind::Seven, d.join(format!("{how}{level}.7z")), vec![d.join("src")]);
            r.how.level = Some(level);
            let c = Conf { seven_how: how, ..c.clone() };
            pack(&r, &c, &stop, &note).unwrap();
            assert_eq!(go(&r.arc, &c).unwrap(), want, "{how} {level}");
            assert_eq!(pack(&r, &c, &stop, &note).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        }
        // the folder's content without the folder; files without their folders
        let r = Req { nobase: true, ..req(Kind::Seven, d.join("nobase.7z"), vec![d.join("src")]) };
        pack(&r, &c, &stop, &note).unwrap();
        want.remove(0);
        want.iter_mut().for_each(|w| w.0 = w.0.replacen("src/", "", 1));
        assert_eq!(go(&r.arc, &c).unwrap(), want);
        let r = Req { paths: false, ..req(Kind::Seven, d.join("flat.7z"), vec![d.join("src")]) };
        pack(&r, &c, &stop, &note).unwrap();
        assert_eq!(names(&go(&r.arc, &c).unwrap()), ["a.txt", "b.txt"]);
        done(&d);
    }
}
