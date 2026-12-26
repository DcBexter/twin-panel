//! Everything that touches the disk: listings, drives, ZIP archives and the copy/move/delete worker.
use crate::mech;
use crate::pack::oe;
use crate::raw::{self, At, Raw};
use crate::sys;
#[cfg(windows)]
use crate::sys::{wide, wide_path};
use jiff::{civil::DateTime, tz::TimeZone, Timestamp, ZonedDateTime};
use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};
use std::{fs, process::Command};
use zip::write::SimpleFileOptions;

#[path = "filejob.rs"]
mod filejob;
pub(crate) use filejob::BARE;
pub use filejob::{case_only, same_data, say, Way, APPEND, RESUME};
use filejob::{Found, Made, Order, Ran, Said, Worker};

#[derive(Clone, Default)]
pub struct Entry {
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
    /// folder whose size was counted (Space / Ctrl+L)
    pub sized: bool,
    pub mtime: i64,
    pub date: String,
    pub attr: String,
    pub selected: bool,
    pub order: usize,
    /// hidden file (shown only with "show hidden files")
    pub hidden: bool,
    /// system file (shown only with "show system files" as well)
    pub sys: bool,
    /// what the list shows when that is not the name (8.3 forms); empty = the name itself
    pub short: String,
    /// which of the colours by type a saved search gives it
    pub tint: Option<usize>,
    /// where a symbolic link points; empty when the entry is no link
    pub link: String,
}

impl Entry {
    /// The name as the list draws it; every operation keeps using `name`.
    pub fn shown(&self) -> &str {
        if self.short.is_empty() {
            &self.name
        } else {
            &self.short
        }
    }
}

pub(crate) fn stamp(t: SystemTime) -> (i64, String) {
    // no time for years beyond 9999
    let Ok(d) = ZonedDateTime::try_from(t) else { return (0, String::new()) };
    // every file of a folder comes through here, and jiff reads its pattern anew each time
    let text = format!("{:02}.{:02}.{:04} {:02}:{:02}", d.day(), d.month(), d.year(), d.hour(), d.minute());
    (d.timestamp().as_second(), text)
}

/// A moment in the time zone of this computer.
pub fn local(secs: i64) -> Option<ZonedDateTime> {
    Some(Timestamp::from_second(secs).ok()?.to_zoned_datetime(TimeZone::system()))
}

/// Time stamp of a local date and time as archives and servers give it; 0 when there is no such date.
/// An hour that summer time skips counts from the time before the change.
pub fn local_stamp(y: i64, mo: i64, d: i64, h: i64, mi: i64, s: i64) -> i64 {
    let at = || {
        let n = |v: i64| i8::try_from(v).ok();
        let t = DateTime::new(y.try_into().ok()?, n(mo)?, n(d)?, n(h)?, n(mi)?, n(s)?, 0).ok()?;
        Some(t.to_zoned_datetime(TimeZone::system()).ok()?.timestamp().as_second())
    };
    at().unwrap_or(0)
}

/// (hidden, system, the attribute column)
#[cfg(windows)]
fn attrs(_name: &str, md: &fs::Metadata) -> (bool, bool, String) {
    use std::os::windows::fs::MetadataExt;
    let a = md.file_attributes();
    let f = |bit: u32, c: char| if a & bit != 0 { c } else { '-' };
    (a & 6 != 0, a & 4 != 0, [f(1, 'r'), f(0x20, 'a'), f(2, 'h'), f(4, 's')].iter().collect())
}

#[cfg(not(windows))]
fn attrs(name: &str, md: &fs::Metadata) -> (bool, bool, String) {
    use std::os::unix::fs::PermissionsExt;
    (name.starts_with('.'), false, mode_text(md.permissions().mode()))
}

/// Rights the way `ls` writes them: "rwxr-xr-x", with s and t for the special ones.
#[cfg(not(windows))]
pub fn mode_text(mode: u32) -> String {
    let mut s: Vec<char> =
        (0..9).map(|i| if mode >> (8 - i) & 1 == 1 { ['r', 'w', 'x'][i as usize % 3] } else { '-' }).collect();
    for (bit, at, c) in [(0o4000, 2, 's'), (0o2000, 5, 's'), (0o1000, 8, 't')] {
        if mode & bit != 0 {
            s[at] = if s[at] == 'x' { c } else { c.to_ascii_uppercase() };
        }
    }
    s.into_iter().collect()
}

/// A link shows the data of its target, and the target is marked in the list; "" = no link.
fn follow_link(de: &fs::DirEntry, name: &str, md: &mut fs::Metadata, attr: &mut String) -> String {
    let link = match de.file_type() {
        Ok(t) if t.is_symlink() => fs::read_link(de.path()).map(|p| p.text()).unwrap_or_default(),
        _ => String::new(),
    };
    if !link.is_empty() {
        if let Ok(m) = fs::metadata(de.path()) {
            *md = m;
            if cfg!(not(windows)) {
                // a link itself allows everything, which says nothing
                *attr = attrs(name, md).2;
            }
        }
    }
    link
}

/// The tests' slow folder on the network: "netz-600" takes 600 ms to list, wherever it lies.
/// While a file "netz-600.zu" lies beside it, it does not list at all.
#[cfg(test)]
pub fn slow_dir(dir: &Path) -> Option<Duration> {
    dir.file_name()?.to_str()?.strip_prefix("netz-")?.parse().ok().map(Duration::from_millis)
}

#[cfg(test)]
fn list_slowly(dir: &Path) {
    let Some(slow) = slow_dir(dir) else { return };
    std::thread::sleep(slow);
    // a window that waits for the list goes on after a while, and its test fails
    let start = std::time::Instant::now();
    while dir.with_extension("zu").exists() && start.elapsed() < Duration::from_secs(20) {
        std::thread::sleep(Duration::from_millis(5));
    }
}

pub fn list_dir(dir: &Path, show_hidden: bool) -> io::Result<Vec<Entry>> {
    #[cfg(test)]
    list_slowly(dir);
    let mut out = Vec::new();
    for de in fs::read_dir(dir)?.flatten() {
        let name = de.file_name().text();
        let Ok(mut md) = de.metadata() else { continue };
        let (hidden, sys, mut attr) = attrs(&name, &md);
        if hidden && !show_hidden {
            continue;
        }
        let link = follow_link(&de, &name, &mut md, &mut attr);
        let (mtime, date) = md.modified().map(stamp).unwrap_or_default();
        let size = if md.is_dir() { 0 } else { md.len() };
        out.push(Entry {
            name,
            is_dir: md.is_dir(),
            size,
            mtime,
            date,
            attr,
            order: out.len(),
            hidden,
            sys,
            link,
            ..Default::default()
        });
    }
    Ok(out)
}

/// The archive whose names are read in a code page the person chose, and that code page.
pub static ZIP_CP: std::sync::Mutex<Option<(PathBuf, u32)>> = std::sync::Mutex::new(None);

pub fn zip_cp(zip: &Path) -> Option<u32> {
    ZIP_CP.lock().unwrap().as_ref().filter(|z| z.0 == zip).map(|z| z.1)
}

/// The name of an entry: as the archive says, or its bytes read in the code page `cp`.
pub fn zname(f: &zip::read::ZipFileEntry<'_>, cp: Option<u32>) -> Option<String> {
    match cp {
        Some(cp) if !f.name_raw().is_ascii() => Some(
            crate::sys::decode(cp, f.name_raw()).unwrap_or_else(|| String::from_utf8_lossy(f.name_raw()).into_owned()),
        ),
        _ if std::str::from_utf8(f.name_raw()).is_err() => Some(crate::tools::dos_guess(f.name_raw())),
        _ => f.name().ok().map(|n| n.into_owned()),
    }
}

/// Where the entry `name` goes below the target; none = it is not among the chosen ones, or it stays behind.
/// Without the folder names every file lands in the target folder itself.
fn unpack_path(
    name: &str,
    prefix: &str,
    names: Option<&HashSet<&str>>,
    is_dir: bool,
    paths: bool,
    errors: &mut Vec<String>,
) -> Option<PathBuf> {
    let rest = name.strip_prefix(prefix)?;
    // a name taken along is that of the entry or of a folder above it
    let mut ups = rest.match_indices('/').map(|(i, _)| &rest[..i]).chain([rest]);
    if names.is_some_and(|n| !ups.any(|s| n.contains(s))) {
        return None;
    }
    let Some(rel) = safe_rel(rest) else {
        if !rest.is_empty() {
            errors.push(format!("{name}: the name leaves the target folder, left out"));
        }
        return None;
    };
    if paths {
        return Some(rel);
    }
    rel.file_name().filter(|_| !is_dir).map(PathBuf::from)
}

/// Whether the wildcard filter `only` holds back this file.
fn filtered(only: &str, rel: &Path, is_dir: bool) -> bool {
    !only.is_empty() && !is_dir && !rel.file_name().is_some_and(|n| mech::wild(only, &n.to_string_lossy()))
}

/// An open ZIP file. What its directory tells of an entry comes from `by_index_data`, which reads nothing;
/// `by_index_raw` goes to the entry itself, which takes minutes for a big archive on a network drive.
type Zip = zip::ZipArchive<io::BufReader<fs::File>>;

fn open_zip(zip: &Path) -> io::Result<Zip> {
    // other formats are read through their copy (see pack.rs)
    zip::ZipArchive::new(io::BufReader::new(fs::File::open(crate::pack::resolve(zip)?)?)).map_err(oe)
}

/// One entry for reading, with the password typed for the archive where it is locked.
fn entry<'a>(
    ar: &'a mut Zip,
    i: usize,
    pw: Option<&str>,
) -> io::Result<zip::read::ZipFile<'a, io::BufReader<fs::File>>> {
    use zip::result::ZipError as E;
    match pw {
        Some(p) => ar.by_index_decrypt(i, p.as_bytes()),
        None => ar.by_index(i),
    }
    .map_err(|e| match e {
        E::InvalidPassword => crate::pack::need_pass(),
        E::UnsupportedArchive(s) if s == E::PASSWORD_REQUIRED => crate::pack::need_pass(),
        e => oe(e),
    })
}

/// Whether a ZIP file holds locked entries and nobody typed a password for it yet.
pub fn zip_locked(zip: &Path) -> bool {
    crate::pack::pass(zip).is_none()
        && open_zip(zip).is_ok_and(|ar| (0..ar.len()).any(|i| ar.by_index_data(i).is_ok_and(|f| f.encrypted())))
}

/// Whether the password opens the archive: its first locked file is read to the end, which checks it.
// ponytail: that file is read whole; a huge first file makes the answer wait
pub fn zip_pass_ok(zip: &Path, pw: &str) -> bool {
    let Ok(mut ar) = open_zip(zip) else { return false };
    let Some(i) = (0..ar.len()).find(|i| ar.by_index_data(*i).is_ok_and(|f| f.encrypted() && !f.is_dir())) else {
        return true;
    };
    entry(&mut ar, i, Some(pw)).is_ok_and(|mut f| io::copy(&mut f, &mut io::sink()).is_ok())
}

/// The time an archive entry carries.
fn zip_time(d: zip::DateTime) -> Option<SystemTime> {
    let s = local_stamp(
        d.year() as i64,
        d.month() as i64,
        d.day() as i64,
        d.hour() as i64,
        d.minute() as i64,
        d.second() as i64,
    );
    (s > 0).then(|| SystemTime::UNIX_EPOCH + Duration::from_secs(s as u64))
}

/// The time of the newest entry in a ZIP file.
pub fn zip_newest(zip: &Path) -> Option<SystemTime> {
    let ar = zip::ZipArchive::new(io::BufReader::new(fs::File::open(zip).ok()?)).ok()?;
    (0..ar.len()).filter_map(|i| ar.by_index_data(i).ok()?.last_modified().and_then(zip_time)).max()
}

/// Whether a name can be written with the letters of the DOS code page of Western Europe alone.
// ponytail: one fixed page; asking the system for its own page would suit other regions better
pub fn dos_name(name: &str) -> bool {
    name.chars().all(|c| c.is_ascii() || crate::tools::DOS_850.contains(c))
}

/// The name an entry's header gets, and whether the real name goes into an extra field beside it (see `ZipOpt::names`).
fn zip_name(name: &str, mode: u8) -> (String, bool) {
    let plain = || name.chars().map(|c| if c.is_ascii() { c } else { '_' }).collect();
    match mode {
        1 if !dos_name(name) => (plain(), true),
        2 if !name.is_ascii() => (plain(), true),
        3 => (
            name.chars().map(|c| if c.is_ascii() || crate::tools::DOS_850.contains(c) { c } else { '?' }).collect(),
            false,
        ),
        _ => (name.to_string(), false),
    }
}

/// The options of a new entry and its header name, with the extra field for the real name where the two differ.
fn named(
    opt: SimpleFileOptions,
    name: &str,
    mode: u8,
) -> io::Result<(String, zip::write::FullFileOptions<'static, 'static>)> {
    let (head, real) = zip_name(name, mode);
    let mut opt = opt.into_full_options();
    if real {
        // Info-ZIP's field: a version, the check sum of the header name, the name as UTF-8
        let mut data = vec![1];
        data.extend(crc32fast::hash(head.as_bytes()).to_le_bytes());
        data.extend(name.as_bytes());
        opt.add_extra_field(0x7075, data, false).map_err(oe)?;
    }
    Ok((head, opt))
}

/// Every name in an archive, and whether it is a folder.
pub fn zip_names(zip: &Path) -> io::Result<Vec<(String, bool)>> {
    let ar = open_zip(zip)?;
    let cp = zip_cp(zip);
    let one = |i| {
        let f = ar.by_index_data(i).ok()?;
        Some((zname(&f, cp)?, f.is_dir()))
    };
    Ok((0..ar.len()).filter_map(one).collect())
}

/// Where the bytes of each file lie in a ZIP file that only stores them, and how many there are.
pub fn zip_places(zip: &Path) -> io::Result<std::collections::HashMap<String, (u64, u64)>> {
    let mut ar = zip::ZipArchive::new(fs::File::open(zip)?).map_err(oe)?;
    let mut all = std::collections::HashMap::new();
    for i in 0..ar.len() {
        let f = ar.by_index_raw(i).map_err(oe)?;
        if let (Some(at), Ok(name)) = (f.data_start(), f.name()) {
            all.insert(name.into_owned(), (at, f.size()));
        }
    }
    Ok(all)
}

/// The entry of a folder in a ZIP file, with the time and the rights of `from`.
pub fn zip_dir<W: Write + io::Seek>(
    w: &mut zip::ZipWriter<W>,
    name: &str,
    from: Option<&Path>,
    how: &ZipOpt,
) -> io::Result<()> {
    let md = from.and_then(|p| fs::metadata(p).ok());
    let mut opt = SimpleFileOptions::default();
    let when = md.as_ref().map_or(Some(SystemTime::now()), |m| m.modified().ok());
    if let Some(m) = &md {
        opt = opt.unix_permissions(crate::pack::mode_of(m));
    }
    if let Some(t) = when.and_then(zip_stamp) {
        opt = opt.last_modified_time(t);
    }
    let (head, opt) = named(opt, &format!("{}/", name.trim_end_matches('/')), how.names)?;
    w.add_directory(head.as_str(), opt).map_err(oe)
}

fn zip_stamp(t: SystemTime) -> Option<zip::DateTime> {
    ZonedDateTime::try_from(t).ok()?.datetime().try_into().ok()
}

/// Packs one file or link into a ZIP file.
pub fn zip_put<W: Write + io::Seek>(
    w: &mut zip::ZipWriter<W>,
    src: &Path,
    name: &str,
    how: &ZipOpt,
    stop: &AtomicBool,
) -> io::Result<()> {
    if fs::symlink_metadata(src)?.is_symlink() {
        let (head, opt) = named(SimpleFileOptions::default(), name, how.names)?;
        return w.add_symlink(head.as_str(), crate::pack::link_target(src)?, opt).map_err(oe);
    }
    let file = fs::File::open(src)?;
    let md = file.metadata()?;
    let level = how.level.unwrap_or(6);
    let mut opt =
        SimpleFileOptions::default().large_file(md.len() > u32::MAX as u64).unix_permissions(crate::pack::mode_of(&md));
    opt = if level == 0 {
        opt.compression_method(zip::CompressionMethod::Stored)
    } else {
        opt.compression_level(Some(level))
    };
    if let Some(d) = md.modified().ok().and_then(zip_stamp) {
        opt = opt.last_modified_time(d);
    }
    let (head, opt) = named(opt, name, how.names)?;
    let pass = how.pass.as_str();
    if pass.is_empty() {
        w.start_file(head.as_str(), opt).map_err(oe)?;
    } else if how.old_crypt {
        use zip::unstable::write::FileOptionsExt;
        let opt = opt.with_deprecated_encryption(pass.as_bytes()).map_err(oe)?;
        w.start_file(head.as_str(), opt).map_err(oe)?;
    } else {
        w.start_file(head.as_str(), opt.with_aes_encryption(zip::AesMode::Aes256, pass)).map_err(oe)?;
    }
    io::copy(&mut crate::pack::Halt(file, stop), w).map(drop).inspect_err(|_| {
        // half an entry would stay in the archive as a broken file
        let _ = w.abort_file();
    })
}

/// Entries directly below `prefix` ("" or "folder/sub/") inside a ZIP file.
pub fn list_zip(zip: &Path, prefix: &str) -> io::Result<Vec<Entry>> {
    list_packed(zip, prefix, false)
}

/// The time of a file in a ZIP file, as a number and as text.
fn entry_time(d: zip::DateTime) -> (i64, String) {
    let [y, mo, day, h, mi, s] =
        [d.year() as i64, d.month() as i64, d.day() as i64, d.hour() as i64, d.minute() as i64, d.second() as i64];
    (local_stamp(y, mo, day, h, mi, s), format!("{day:02}.{mo:02}.{y:04} {h:02}:{mi:02}"))
}

/// The same, or with `branch` every file below `prefix`, named by its path from there with `/`, as in the archive.
pub fn list_packed(zip: &Path, prefix: &str, branch: bool) -> io::Result<Vec<Entry>> {
    let ar = open_zip(zip)?;
    let mut out: Vec<Entry> = Vec::new();
    let mut dirs = HashSet::new();
    let cp = zip_cp(zip);
    for i in 0..ar.len() {
        let Ok(f) = ar.by_index_data(i) else { continue };
        let Some(name) = zname(&f, cp) else { continue };
        let name = name.replace('\\', "/");
        let Some(rest) = name.strip_prefix(prefix) else {
            continue;
        };
        // no folders, and nothing with a path that would lead out
        if branch && rest.split('/').any(|c| matches!(c, "" | "." | "..")) {
            continue;
        }
        let (first, deeper) = match rest.split_once('/').filter(|_| !branch) {
            Some((a, _)) => (a, true),
            None => (rest, false),
        };
        if first.is_empty() || (deeper && !dirs.insert(first.to_string())) {
            continue;
        }
        out.push(packed_entry(&f, first, deeper, out.len()));
    }
    Ok(out)
}

/// The row `name` that the archive's entry `f` makes in a list; `deeper`: `f` is that folder or lies below it.
fn packed_entry(f: &zip::read::ZipFileEntry<'_>, name: &str, deeper: bool, order: usize) -> Entry {
    // a folder that only its files tell of has no time
    let (mtime, date) = f.last_modified().filter(|_| !deeper || f.is_dir()).map(entry_time).unwrap_or_default();
    let size = if deeper { 0 } else { f.size() };
    Entry { name: name.into(), is_dir: deeper, size, mtime, date, attr: "----".into(), order, ..Default::default() }
}

/// All folders of a ZIP file, read from it in one go, for those who go through more than one. The first is its root.
pub struct ZipTree(Vec<ZipDir>);

/// What lies directly in a folder, and where in the tree its folders are.
#[derive(Default)]
struct ZipDir {
    list: Vec<Entry>,
    subs: HashMap<String, usize>,
}

impl ZipTree {
    pub fn read(zip: &Path) -> io::Result<ZipTree> {
        let (ar, cp) = (open_zip(zip)?, zip_cp(zip));
        let mut all = vec![ZipDir::default()];
        for i in 0..ar.len() {
            let Ok(f) = ar.by_index_data(i) else { continue };
            let Some(name) = zname(&f, cp) else { continue };
            let name = name.replace('\\', "/");
            let (mut at, mut rest) = (0, name.as_str());
            while let Some((dir, more)) = rest.split_once('/').filter(|(dir, _)| !dir.is_empty()) {
                at = all[at].subs.get(dir).copied().unwrap_or_else(|| {
                    let new = all.len();
                    let up = &mut all[at];
                    up.list.push(packed_entry(&f, dir, true, up.list.len()));
                    up.subs.insert(dir.into(), new);
                    all.push(ZipDir::default());
                    new
                });
                rest = more;
            }
            // left: the name of a file, nothing after a folder's "/", or a part without a name, which no list shows
            if !rest.is_empty() && !rest.starts_with('/') {
                let list = &mut all[at].list;
                list.push(packed_entry(&f, rest, false, list.len()));
            }
        }
        Ok(ZipTree(all))
    }

    /// What `list_zip` gives for the folder `prefix` ("" or "folder/sub/").
    pub fn list(&self, prefix: &str) -> &[Entry] {
        let mut dirs = prefix.split_terminator('/');
        dirs.try_fold(0, |at, dir| self.0[at].subs.get(dir).copied()).map_or(&[], |at| &self.0[at].list)
    }
}

/// Relative path from an archive that cannot leave the target folder; None for one that tries to.
pub fn safe_rel(rest: &str) -> Option<PathBuf> {
    let mut p = PathBuf::new();
    for c in rest.split('/').filter(|c| !c.is_empty() && *c != ".") {
        if c == ".." {
            return None;
        }
        p.push(if cfg!(windows) { windows_name(c).into() } else { raw::path(c) });
    }
    (!p.as_os_str().is_empty()).then_some(p)
}

/// A name as Windows can keep it: letters it forbids, names of devices and a dot at the end change to "_".
fn windows_name(c: &str) -> String {
    let odd = |c: char| c < ' ' || "<>:\"|?*\\".contains(c);
    let mut n: String = c.chars().map(|c| if odd(c) { '_' } else { c }).collect();
    if n.ends_with(['.', ' ']) {
        n.pop();
        n.push('_');
    }
    let stem = n.split('.').next().unwrap_or_default().trim_end().to_uppercase();
    let port = |p: &str| stem.strip_prefix(p).is_some_and(|d| d.chars().count() == 1 && !d.starts_with('0'));
    if ["CON", "PRN", "AUX", "NUL"].contains(&stem.as_str())
        || (port("COM") || port("LPT")) && stem.ends_with(|c: char| c.is_ascii_digit() || "¹²³".contains(c))
    {
        n.insert(0, '_');
    }
    n
}

/// First bytes of a file (on disk, or inside a ZIP when `inner` is given) for the viewer.
pub fn read_head(path: &Path, inner: Option<&str>, max: u64) -> io::Result<Vec<u8>> {
    let mut buf = Vec::new();
    match inner {
        Some(name) => {
            let mut ar = open_zip(path)?;
            let idx = place_of(&ar, zip_cp(path), name).ok_or_else(|| oe("not found in archive"))?;
            entry(&mut ar, idx, crate::pack::pass(path).as_deref())?.take(max).read_to_end(&mut buf)?;
        }
        None => {
            fs::File::open(path)?.take(max).read_to_end(&mut buf)?;
        }
    }
    Ok(buf)
}

/// What a file in an archive is known by: its check sum and size.
pub fn entry_mark(arc: &Path, name: &str) -> Option<(u32, u64)> {
    let ar = open_zip(arc).ok()?;
    let f = ar.by_index_data(place_of(&ar, zip_cp(arc), name)?).ok()?;
    Some((f.crc32(), f.size()))
}

/// Unpacks the file `name` of an archive into the folder `dir`, without its folders; the new file comes back.
pub fn take_out(arc: &Path, name: &str, dir: &Path, stop: &AtomicBool) -> io::Result<PathBuf> {
    let mut ar = open_zip(arc)?;
    let i = place_of(&ar, zip_cp(arc), name).ok_or_else(|| oe("not found in archive"))?;
    let leaf = safe_rel(name.rsplit('/').next().unwrap_or(name)).ok_or_else(|| oe(name))?;
    let to = dir.join(leaf);
    unpack_entry(&mut ar, i, crate::pack::pass(arc).as_deref(), &to, false, stop).map(|()| to)
}

/// The place of an entry in a ZIP file by the name the list shows.
fn place_of(ar: &Zip, cp: Option<u32>, name: &str) -> Option<usize> {
    (0..ar.len())
        .find(|i| ar.by_index_data(*i).ok().and_then(|f| zname(&f, cp)).is_some_and(|n| n.replace('\\', "/") == name))
}

/// Calls `f` for `p` and all below it. A folder that cannot be listed does not stop the others; the first one is the
/// error.
pub fn walk(p: &Path, f: &mut dyn FnMut(&Path, bool)) -> io::Result<()> {
    // ponytail: links are not followed; a linked folder is treated as one file
    let is_dir = fs::symlink_metadata(p).map(|m| m.is_dir()).unwrap_or(false);
    // a list instead of a call per level: very deep folders would overflow the stack
    let (mut res, mut todo) = (Ok(()), vec![(p.to_path_buf(), is_dir)]);
    while let Some((p, is_dir)) = todo.pop() {
        f(&p, is_dir);
        if is_dir {
            let at = todo.len();
            let read = entries_into(&p, &mut todo);
            res = res.and(read.map_err(|e| io::Error::new(e.kind(), format!("{}: {e}", p.display()))));
            todo[at..].reverse();
        }
    }
    res
}

/// The entries of a listing already say whether they are folders; asking for each one again
/// opens every file on Windows.
fn entries_into(dir: &Path, out: &mut Vec<(PathBuf, bool)>) -> io::Result<()> {
    for e in fs::read_dir(dir)? {
        let e = e?;
        out.push((e.path(), e.file_type().is_ok_and(|t| t.is_dir())));
    }
    Ok(())
}

/// (files, folders, bytes) below a path. Links are not followed.
pub fn count(p: &Path) -> (u64, u64, u64) {
    count_until(p, &AtomicBool::new(false)).unwrap_or_default()
}

/// Like `count`; None once `stop` is set. The metadata of each entry comes with its listing: one system call per file,
/// not two.
pub fn count_until(p: &Path, stop: &AtomicBool) -> Option<(u64, u64, u64)> {
    let go_on = || (!stop.load(Ordering::Relaxed)).then_some(());
    let (mut c, mut todo) = ((0, 0, 0), vec![]);
    let mut add = |md: Option<fs::Metadata>| {
        let is_dir = md.as_ref().is_some_and(fs::Metadata::is_dir);
        match is_dir {
            true => c.1 += 1,
            false => (c.0, c.2) = (c.0 + 1, c.2 + md.map_or(0, |m| m.len())),
        }
        is_dir
    };
    go_on()?;
    if add(fs::symlink_metadata(p).ok()) {
        todo.push(p.to_path_buf());
    }
    // a list instead of a call per level: very deep folders would overflow the stack
    while let Some(dir) = todo.pop() {
        for e in fs::read_dir(dir).into_iter().flatten().flatten() {
            go_on()?;
            if add(e.metadata().ok()) {
                todo.push(e.path());
            }
        }
    }
    Some(c)
}

pub fn home() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).map(PathBuf::from)
}

#[cfg(windows)]
#[link(name = "kernel32")]
extern "system" {
    fn GetLogicalDrives() -> u32;
    fn GetVolumeInformationW(
        root: *const u16,
        name: *mut u16,
        name_len: u32,
        serial: *mut u32,
        max_comp: *mut u32,
        flags: *mut u32,
        fs_name: *mut u16,
        fs_len: u32,
    ) -> i32;
    fn SetFileAttributesW(path: *const u16, attrs: u32) -> i32;
    fn SetVolumeLabelW(root: *const u16, name: *const u16) -> i32;
}

#[cfg(windows)]
#[link(name = "mpr")]
extern "system" {
    fn WNetConnectionDialog(hwnd: isize, kind: u32) -> u32;
    fn WNetDisconnectDialog(hwnd: isize, kind: u32) -> u32;
}

#[cfg(windows)]
pub fn drives() -> Vec<PathBuf> {
    // SAFETY: the call takes nothing
    let mask = unsafe { GetLogicalDrives() };
    (0..26u8).filter(|i| mask >> i & 1 == 1).map(|i| PathBuf::from(format!("{}:\\", (b'A' + i) as char))).collect()
}

#[cfg(all(unix, not(target_os = "macos")))]
pub fn drives() -> Vec<PathBuf> {
    crate::disks::drives()
}

#[cfg(target_os = "macos")]
pub fn drives() -> Vec<PathBuf> {
    let mut v = vec![PathBuf::from("/")];
    v.extend(home());
    let kids = |p: &Path| {
        fs::read_dir(p)
            .map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect::<Vec<_>>())
            .unwrap_or_default()
    };
    for base in ["/Volumes", "/mnt"] {
        v.extend(kids(Path::new(base)));
    }
    for base in ["/media", "/run/media"] {
        for user in kids(Path::new(base)) {
            v.extend(kids(&user));
        }
    }
    v
}

/// How long the window waits for a folder on the network before it goes on without it.
pub const NET_WAIT: Duration = Duration::from_millis(200);

/// What the network says about a folder.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Net {
    /// the share is there, whether the folder is or not
    Answers,
    /// the computer answers, but it has no such share, or lets nobody in without a login
    Refused,
    Away,
}

/// Errors of Windows that come from a computer which was reached: no access, no such share, wrong or missing login.
const REFUSALS: [i32; 15] = [5, 65, 67, 86, 1219, 1240, 1244, 1272, 1326, 1327, 1330, 1331, 1385, 1907, 1909];

#[cfg(test)]
thread_local! {
    /// The tests' slow network: every answer takes this long.
    pub static NET_SLOW: std::cell::Cell<Duration> = const { std::cell::Cell::new(Duration::ZERO) };
}

/// Asks for a folder on the network in a thread of its own: one that is switched off takes 20 seconds to fail.
/// While it is away it is asked again and again, until it answers or nobody listens any more.
pub fn ask_net(dir: &Path) -> std::sync::mpsc::Receiver<Net> {
    let (tx, rx) = std::sync::mpsc::channel();
    let dir = dir.to_path_buf();
    #[cfg(test)]
    let slow = NET_SLOW.get();
    std::thread::spawn(move || loop {
        #[cfg(test)]
        std::thread::sleep(slow);
        let root = || dir.ancestors().last().unwrap_or(&dir);
        let is = match fs::metadata(&dir).or_else(|_| fs::metadata(root())) {
            Ok(_) => Net::Answers,
            Err(e) if cfg!(windows) && e.raw_os_error().is_some_and(|n| REFUSALS.contains(&n)) => Net::Refused,
            Err(_) => Net::Away,
        };
        // a refused login is not tried over and over: that can lock the account
        if tx.send(is).is_err() || is != Net::Away {
            return;
        }
        std::thread::sleep(Duration::from_secs(15));
    });
    rx
}

/// What a folder holds, or why it cannot be read, and when the reading began.
pub type Listed = (std::time::SystemTime, io::Result<Vec<Entry>>);

/// Lists a folder in a thread of its own: a big one on a slow network takes seconds.
pub fn list_apart(dir: &Path, hidden: bool) -> std::sync::mpsc::Receiver<Listed> {
    let (tx, rx) = std::sync::mpsc::channel();
    let dir = dir.to_path_buf();
    std::thread::spawn(move || {
        let _ = tx.send((std::time::SystemTime::now(), list_dir(&dir, hidden)));
    });
    rx
}

/// Whether the folder is there; one on the network that does not answer at once counts as missing.
pub fn there(dir: &Path) -> bool {
    (!crate::fsops::on_net(dir) || ask_net(dir).recv_timeout(NET_WAIT) == Ok(Net::Answers)) && dir.is_dir()
}

/// Whether a folder of the last start is taken over: one on the network is asked only when it is shown.
pub fn worth_a_try(dir: &Path) -> bool {
    crate::fsops::on_net(dir) || dir.is_dir()
}

#[cfg(windows)]
fn label(p: &Path) -> String {
    let Some(root) = p.ancestors().last() else {
        return String::new();
    };
    let w = wide(root);
    let mut buf = [0u16; 261];
    let null = std::ptr::null_mut();
    // SAFETY: the name ends with a zero, the buffer has the 261 places given, and the pointers left null are optional
    let ok =
        unsafe { GetVolumeInformationW(w.as_ptr(), buf.as_mut_ptr(), 261, null, null, null, std::ptr::null_mut(), 0) };
    if ok == 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buf[..buf.iter().position(|c| *c == 0).unwrap_or(0)])
}

#[cfg(all(unix, not(target_os = "macos")))]
fn label(p: &Path) -> String {
    crate::disks::volume_label(p)
}

#[cfg(target_os = "macos")]
fn label(_p: &Path) -> String {
    String::new()
}

/// (volume label, free bytes, total bytes)
pub fn vol_info(p: &Path) -> (String, u64, u64) {
    let (free, all) = fs4::statvfs(p).map_or((0, 0), |s| (s.available_space(), s.total_space()));
    (label(p), free, all)
}

/// F4: the text editor; `editor` names another program than the system's.
#[cfg(all(unix, not(target_os = "macos")))]
pub fn edit(path: &Path, editor: &str) -> io::Result<()> {
    crate::apps::edit(path, editor)
}

/// F4: the text editor; `editor` names another program than the system's.
#[cfg(any(windows, target_os = "macos"))]
pub fn edit(path: &Path, editor: &str) -> io::Result<()> {
    let mut c = if !editor.trim().is_empty() {
        Command::new(editor.trim())
    } else if cfg!(windows) {
        Command::new("notepad.exe")
    } else {
        let mut c = Command::new("open");
        c.arg("-t");
        c
    };
    c.arg(path).spawn().map(|_| ())
}

/// Runs a command line in `dir`.
pub fn run_cmd(dir: &Path, line: &str) -> io::Result<()> {
    #[cfg(windows)]
    let mut c = {
        use std::os::windows::process::CommandExt;
        let mut c = Command::new("cmd");
        // `start` opens programs on their own and gives console commands a window that stays open
        c.raw_arg(format!("/C start \"\" {line}")).creation_flags(0x0800_0000);
        c
    };
    #[cfg(target_os = "macos")]
    let mut c = {
        // ponytail: no terminal window; console programs run unseen
        let mut c = Command::new("sh");
        c.arg("-c").arg(line);
        c
    };
    #[cfg(all(unix, not(target_os = "macos")))]
    return crate::lnx::run_line(dir, line);
    #[cfg(any(windows, target_os = "macos"))]
    c.current_dir(dir).spawn().map(|_| ())
}

pub fn terminal(dir: &Path) -> io::Result<()> {
    #[cfg(windows)]
    return run_cmd(dir, "cmd");
    #[cfg(target_os = "macos")]
    return Command::new("open").args(["-a", "Terminal", "."]).current_dir(dir).spawn().map(|_| ());
    #[cfg(all(unix, not(target_os = "macos")))]
    return crate::lnx::terminal_in(dir);
}

/// The files and folders named in `names` (below `dir`, or with their whole path) as one list; what is gone drops out.
pub fn list_paths(dir: &Path, names: &[String]) -> Vec<Entry> {
    let mut out: Vec<Entry> = Vec::new();
    for name in names {
        let Ok(md) = fs::metadata(dir.at(name)) else { continue };
        let (hidden, sys, attr) = attrs(crate::names::leaf(name), &md);
        let (mtime, date) = md.modified().map(stamp).unwrap_or_default();
        let size = if md.is_dir() { 0 } else { md.len() };
        out.push(Entry {
            name: name.clone(),
            is_dir: md.is_dir(),
            size,
            mtime,
            date,
            attr,
            order: out.len(),
            hidden,
            sys,
            ..Default::default()
        });
    }
    out
}

/// A linked folder that leads back to one it lies in: following it would never end.
fn leads_up(link: &Path) -> bool {
    let is_link = fs::symlink_metadata(link).is_ok_and(|m| m.file_type().is_symlink());
    is_link
        && match (link.canonicalize(), link.parent().map(Path::canonicalize)) {
            (Ok(to), Some(Ok(from))) => from.starts_with(to),
            _ => true,
        }
}

/// How many files of a branch view are read on the spot; the rest is read beside the window's work.
pub const BRANCH_FIRST: usize = if cfg!(test) { 50 } else { 20_000 };
/// ponytail: a list ends at two million files, about half a gigabyte of memory
pub const BRANCH_MOST: usize = 2_000_000;

/// The files below `dir`, named by their path relative to it (branch view), up to about `most` of them.
/// `seen` hears how many there are so far; false ends the search.
pub fn list_branch(dir: &Path, show_hidden: bool, most: usize, seen: impl Fn(usize) -> bool) -> io::Result<Vec<Entry>> {
    let sep = std::path::MAIN_SEPARATOR;
    let mut out: Vec<Entry> = Vec::new();
    let mut stack = vec![String::new()];
    while let Some(rel) = stack.pop() {
        if out.len() >= most {
            break;
        }
        if !seen(out.len()) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let v = match list_dir(&dir.at(&rel), show_hidden) {
            Ok(v) => v,
            Err(e) if rel.is_empty() => return Err(e),
            Err(_) => continue,
        };
        for mut e in v {
            e.name = format!("{rel}{}", e.name);
            if !e.is_dir {
                e.order = out.len();
                out.push(e);
            } else if rel.matches(sep).count() < 128 && !leads_up(&dir.at(&e.name)) {
                stack.push(format!("{}{sep}", e.name));
            }
        }
    }
    Ok(out)
}

/// Reads every file of a ZIP to its end, which checks each one's CRC. (files read, problems)
pub fn test_zip(zip: &Path, stop: &AtomicBool) -> io::Result<(usize, Vec<String>)> {
    let mut ar = open_zip(zip)?;
    let pw = crate::pack::pass(zip);
    let (mut n, mut bad) = (0, Vec::new());
    for i in 0..ar.len() {
        if stop.load(Ordering::Relaxed) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        match entry(&mut ar, i, pw.as_deref()) {
            Ok(f) if f.is_dir() => {}
            Ok(mut f) => {
                n += 1;
                let name = zname(&f.entry(), zip_cp(zip)).unwrap_or_default();
                let got = io::copy(&mut crate::pack::Halt(&mut f, stop), &mut io::sink());
                if let Err(e) = crate::pack::or_stopped(stop, got) {
                    bad.push(format!("{name}: {e}"));
                }
            }
            Err(e) if crate::pack::wants_pass(&e) => return Err(e),
            Err(e) => bad.push(format!("#{i}: {e}")),
        }
    }
    Ok((n, bad))
}

/// The attributes of a file as flags (r, a, h, s); outside Windows only the first exists.
#[cfg(not(windows))]
pub fn get_attrs(path: &Path) -> [bool; 4] {
    [fs::symlink_metadata(path).is_ok_and(|md| md.permissions().readonly()), false, false, false]
}

/// The four attribute letters of a file as flags (r, a, h, s).
#[cfg(windows)]
pub fn get_attrs(path: &Path) -> [bool; 4] {
    let attr = fs::symlink_metadata(path)
        .map(|md| attrs(&path.file_name().unwrap_or_default().to_string_lossy(), &md).2)
        .unwrap_or_default();
    let mut out = [false; 4];
    for (o, c) in out.iter_mut().zip(attr.chars()) {
        *o = c != '-';
    }
    out
}

/// Sets or clears r, a, h, s (None = leave as it is). Outside Windows only "read-only" exists.
pub fn set_attrs(path: &Path, flags: [Option<bool>; 4]) -> io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        let was = fs::symlink_metadata(path)?.file_attributes() & 0x3127;
        let mut a = was;
        for (f, bit) in flags.iter().zip([1u32, 0x20, 2, 4]) {
            match f {
                Some(true) => a |= bit,
                Some(false) => a &= !bit,
                None => {}
            }
        }
        // writing them takes as long as making a small file, and most files of a copy have the right ones already
        // SAFETY: the name ends with a zero and lives until the call is over
        if a != was && unsafe { SetFileAttributesW(wide_path(path).as_ptr(), if a == 0 { 0x80 } else { a }) } == 0 {
            return Err(io::Error::last_os_error());
        }
    }
    #[cfg(unix)]
    if let Some(ro) = flags[0] {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(path)?.permissions().mode();
        let mode = if ro { mode & !0o222 } else { mode | 0o200 };
        fs::set_permissions(path, fs::Permissions::from_mode(mode))?;
    }
    Ok(())
}

/// "dd.mm.yyyy hh:mm" or "dd.mm.yyyy hh:mm:ss" in local time.
pub fn parse_stamp(s: &str) -> Option<SystemTime> {
    let s = s.trim();
    let t = DateTime::strptime("%d.%m.%Y %H:%M:%S", s).or_else(|_| DateTime::strptime("%d.%m.%Y %H:%M", s)).ok()?;
    t.to_zoned_datetime(TimeZone::system()).ok()?.try_into().ok()
}

/// A file or folder, opened to change its times.
pub fn open_for_times(path: &Path) -> io::Result<fs::File> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // only the right to change attributes, and folders too
        fs::File::options().access_mode(0x100).custom_flags(0x0200_0000).open(path)
    }
    #[cfg(not(windows))]
    fs::File::options().read(path.is_dir()).write(!path.is_dir()).open(path)
}

pub fn set_mtime(path: &Path, t: SystemTime) -> io::Result<()> {
    open_for_times(path)?.set_modified(t)
}

/// Names the drive `p` lies on. Only Windows has one call for this.
pub fn set_label(p: &Path, name: &str) -> io::Result<()> {
    #[cfg(windows)]
    {
        let root = p.ancestors().last().unwrap_or(p);
        // SAFETY: both texts end with a zero and live until the call is over
        if unsafe { SetVolumeLabelW(wide(root).as_ptr(), wide(name).as_ptr()) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    return crate::disks::set_label(p, name);
    #[cfg(target_os = "macos")]
    {
        let _ = (p, name);
        Err(io::ErrorKind::Unsupported.into())
    }
}

/// Sends a file to the printer the system's way.
pub fn print(path: &Path) -> io::Result<()> {
    #[cfg(windows)]
    return crate::sys::shell("print", path, 0);
    #[cfg(not(windows))]
    Command::new("lp").arg(path).spawn().map(|_| ())
}

/// "Open with": the system's window for choosing the program of a file type (Windows only).
#[cfg(any(windows, target_os = "macos"))]
pub fn associate(path: &Path) -> io::Result<()> {
    #[cfg(windows)]
    return Command::new("rundll32.exe").arg("shell32.dll,OpenAs_RunDLL").arg(path).spawn().map(|_| ());
    #[cfg(not(windows))]
    {
        let _ = path;
        Err(io::ErrorKind::Unsupported.into())
    }
}

/// Network drives. Windows shows its own windows; on macOS `arg` is the share's address (connect) or mount point.
#[cfg(any(windows, target_os = "macos"))]
pub fn net_drive(connect: bool, arg: &str) -> io::Result<()> {
    #[cfg(windows)]
    {
        let _ = arg;
        // the system window blocks its caller until it is closed
        // SAFETY: plain numbers; no owner window (0), and 1 = drives
        std::thread::spawn(move || unsafe {
            if connect {
                WNetConnectionDialog(0, 1)
            } else {
                WNetDisconnectDialog(0, 1)
            }
        });
        Ok(())
    }
    #[cfg(target_os = "macos")]
    {
        let mut c = if connect {
            Command::new("open")
        } else {
            let mut c = Command::new("diskutil");
            c.arg("unmount");
            c
        };
        c.arg(arg).spawn().map(|_| ())
    }
}

/// Sharing a folder on the network: Windows and macOS open the system's own page, Linux uses Samba's user shares.
pub fn share(on: bool, path: &Path, de: bool) -> io::Result<()> {
    #[cfg(windows)]
    {
        let _ = on;
        crate::sys::props(path, Some(if de { "Freigabe" } else { "Sharing" }))
    }
    #[cfg(target_os = "macos")]
    {
        let _ = (on, path, de);
        Command::new("open").arg("x-apple.systempreferences:com.apple.preferences.sharing").spawn().map(|_| ())
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = de;
        let name = path.file_name().unwrap_or_default();
        let mut c = Command::new("net");
        c.arg("usershare");
        if on {
            c.arg("add").arg(name).arg(path);
        } else {
            c.arg("delete").arg(name);
        }
        let out = c.output()?;
        if !out.status.success() {
            return Err(oe(String::from_utf8_lossy(&out.stderr).trim()));
        }
        Ok(())
    }
}

pub enum Task {
    MkDir(PathBuf),
    Copy {
        src: PathBuf,
        dst: PathBuf,
        mv: bool,
    },
    RmDir(PathBuf),
    Delete {
        path: PathBuf,
        trash: bool,
    },
    Extract {
        index: usize,
        dst: PathBuf,
    },
    /// a symbolic link of the archive, made at `dst` once its target is checked
    Link {
        index: usize,
        dst: PathBuf,
    },
    /// a folder of the archive, and its time and rights once its files are in it
    Folder {
        index: usize,
        dst: PathBuf,
    },
    FolderEnd {
        index: usize,
        dst: PathBuf,
    },
    /// a copied folder gets the time of the one it was copied from
    DirTime {
        src: PathBuf,
        dst: PathBuf,
        /// the copy made the folder, so it gets the rights as well
        new: bool,
        time: Option<SystemTime>,
    },
    /// a new folder like the one it is copied from
    DirLike {
        src: PathBuf,
        dst: PathBuf,
    },
    /// asks before a copy for which the drive of this folder has too little room
    Space(PathBuf),
    /// what these (source, target) hold becomes the tasks that copy, move or delete it
    List {
        items: Vec<(PathBuf, PathBuf)>,
        way: Way,
    },
    /// stands for the many tasks the thread works off in one go
    Run,
}

/// The first run of a job takes so many tasks, the next ones more and more.
const RUN: usize = 64;

fn copy_line(src: &Path, dst: &Path, mv: bool) -> String {
    format!("{}: {} -> {}", if mv { "Move" } else { "Copy" }, src.display(), dst.display())
}

impl Task {
    /// (kind for the log, its line); no line = nothing to log
    fn line(&self) -> (usize, String) {
        let d = |p: &Path| p.display().to_string();
        match self {
            Task::MkDir(p) | Task::DirLike { dst: p, .. } | Task::Folder { dst: p, .. } => {
                (2, format!("NewDir: {}", d(p)))
            }
            Task::Copy { src, dst, mv } => (0, copy_line(src, dst, *mv)),
            Task::RmDir(p) => (2, format!("RemoveDir: {}", d(p))),
            Task::Delete { path, .. } => (1, format!("Delete: {}", d(path))),
            Task::Extract { dst, .. } | Task::Link { dst, .. } => (3, format!("Unpack: {}", d(dst))),
            Task::DirTime { .. } | Task::Space(..) | Task::FolderEnd { .. } | Task::List { .. } | Task::Run => {
                (2, String::new())
            }
        }
    }
}

impl Task {
    /// The file or folder the window names while this task runs.
    fn place(&self) -> Option<&Path> {
        match self {
            Task::Copy { src: p, .. }
            | Task::MkDir(p)
            | Task::DirLike { dst: p, .. }
            | Task::DirTime { dst: p, .. }
            | Task::Delete { path: p, .. }
            | Task::Extract { dst: p, .. }
            | Task::Folder { dst: p, .. }
            | Task::FolderEnd { dst: p, .. }
            | Task::RmDir(p) => Some(p),
            _ => None,
        }
    }

    /// Whether this task needs the folder `d` at the target.
    fn below(&self, d: &Path) -> bool {
        match self {
            Task::Copy { dst, .. }
            | Task::MkDir(dst)
            | Task::Folder { dst, .. }
            | Task::FolderEnd { dst, .. }
            | Task::Link { dst, .. }
            | Task::DirLike { dst, .. }
            | Task::DirTime { dst, .. }
            | Task::Extract { dst, .. } => dst.starts_with(d),
            Task::List { items, .. } => items.iter().all(|i| i.1.starts_with(d)) && !items.is_empty(),
            _ => false,
        }
    }
}

/// What the settings say about a running job.
#[derive(Clone, Copy)]
pub struct JobConf {
    /// compare every copy with its original
    pub verify: bool,
    pub dir_dates: bool,
    pub ask_overwrite: bool,
    pub ask_readonly: bool,
    pub ask_hidden: bool,
    pub ask_nonempty: bool,
    /// a failure is asked about: again, or without it. Without a window to ask in it only goes into the report
    pub ask_errors: bool,
    /// 0 (stored) to 9
    /// add everything up before the work begins: progress by bytes, and a question when the room is short
    pub precount: bool,
    /// 0 the usual way, 1 with big blocks for big files, 2 the system's file manager copies
    pub method: u8,
    /// blocks in kBytes: small files on the same disk and on another one, then big files likewise
    pub blocks: [u32; 4],
    /// Per-letter disk group. Zero means no group.
    pub same: [u8; 26],
    /// the drive letters whose files the system's own routine copies in one go; all bits = every drive
    pub compat: u32,
    /// removable drives are copied like that too
    pub compat_usb: bool,
    /// the system's file manager deletes
    pub shell_del: bool,
    /// a file that could not be unpacked whole stays as far as it came
    pub keep_broken: bool,
    /// the copy speed in kB/s; 0 = no limit
    pub rate: u32,
}

/// What a packing run into a ZIP file was told beyond the settings.
#[derive(Clone, Default)]
pub struct ZipOpt {
    /// the folder inside the archive the names go below: "" or "folder/"
    pub prefix: String,
    /// packing: not empty = the files are locked with it; unpacking: the password typed for the archive
    pub pass: String,
    /// names with letters beyond ASCII: 0 as they are (UTF-8); 1 those the DOS letters cannot spell get a
    /// plain header name and the real one in an extra field; 2 all of them do; 3 such letters become "?"
    pub names: u8,
    /// 0 (stored) to 9; none = what the settings say
    pub level: Option<i64>,
    /// the archive gets the time of its newest entry
    pub newest: bool,
    /// packing with a password: the old ZipCrypto (weak) instead of AES-256
    pub old_crypt: bool,
    /// 7z with a password: the names are locked too
    pub hide: bool,
}

/// What a copy or unpack window asked for beyond the settings; one job carries its own.
#[derive(Clone, Default)]
pub struct Plan {
    /// a target that exists: 0 the person is asked, 1 overwrite, 2 skip, 3 overwrite only older ones,
    /// 4 the copy gets a new name, 5 the old target gets a new name, 6 copy larger files (over smaller),
    /// 7 copy smaller files (over larger), 8 older targets get a new name, newer ones are skipped
    pub over: u8,
    /// only files whose name matches (wildcards); "" = all. Folders are walked anyway.
    pub only: String,
    /// hidden, read-only and system files are replaced (or deleted) without asking
    pub hidsys: bool,
    /// a file that cannot be opened for reading is skipped without a message
    pub skip_unread: bool,
    /// the security descriptor (ACL) of each file travels along with the copy (Windows)
    pub ntfs: bool,
    /// compare every copy with its source, on top of the settings
    pub verify: bool,
    /// encrypted files may lie unencrypted at a target that cannot do better
    pub bare: bool,
    /// unpacking: the folder names of the entries are kept; without, the files land in the target folder
    pub paths: bool,
    /// unpacking: the code page of the entry names; none = as the archive has them
    pub cp: Option<u32>,
}

/// What becomes of a target that exists.
enum Over {
    Ask,
    Write,
    Leave,
    /// the copy gets this name
    Name(PathBuf),
    /// the target gets another name
    Aside,
}

/// What the rule `rule` (see `Plan::over`) says about a target that exists, for a source of this size and time.
fn over(rule: u8, src: (u64, Option<SystemTime>), dst: &Path) -> Over {
    let Ok(dm) = fs::symlink_metadata(dst) else {
        return Over::Ask;
    };
    let older = matches!((dm.modified(), src.1), (Ok(d), Some(s)) if d < s);
    let write = match rule {
        3 | 8 => older,
        6 => src.0 > dm.len(),
        7 => src.0 < dm.len(),
        2 => false,
        _ => true,
    };
    match rule {
        0 => Over::Ask,
        _ if !write => Over::Leave,
        4 => Over::Name(free_name(dst)),
        5 | 8 => Over::Aside,
        _ => Over::Write,
    }
}

/// The question a file calls for (its number for `Job::why`), and whether it is put. `over`: it is about
/// overwriting, where nothing else is the matter.
fn question(c: &JobConf, path: &Path, is_dir: bool, del: bool, [ro, hid, sys]: [bool; 3], over: bool) -> (u8, bool) {
    if del && is_dir {
        // what lies in it is asked about on its own where it is protected
        (3, c.ask_nonempty && fs::read_dir(path).is_ok_and(|mut d| d.next().is_some()))
    } else if ro && c.ask_readonly {
        (1 + 3 * del as u8, true)
    } else if (hid || sys) && c.ask_hidden {
        (2 + 3 * del as u8, true)
    } else {
        (0, over)
    }
}

/// The first name next to `p` that is free: "a.txt" -> "a (2).txt".
pub fn free_name(p: &Path) -> PathBuf {
    let stem = p.file_stem().map(|s| s.text()).unwrap_or_default();
    let ext = p.extension().map(|s| format!(".{}", s.text())).unwrap_or_default();
    (2..)
        .map(|n| p.with_file_name(raw::path(&format!("{stem} ({n}){ext}"))))
        .find(|q| fs::symlink_metadata(q).is_err())
        .unwrap_or_default()
}

/// "D,E,F" as a set of drive letters (bit 0 = A); a "*" stands for every drive.
pub fn letters(s: &str) -> u32 {
    s.chars().fold(0, |m, c| match c {
        '*' => u32::MAX,
        c if c.is_ascii_alphabetic() => m | 1 << (c.to_ascii_uppercase() as u8 - b'A'),
        _ => m,
    })
}

/// Adjacent letters name one physical disk. Punctuation separates disks.
pub fn drive_groups(spec: &str) -> [u8; 26] {
    let mut groups = [0; 26];
    let mut group = 0;
    for c in spec.bytes().map(|b| b.to_ascii_uppercase()) {
        if c.is_ascii_uppercase() {
            if group == 0 {
                group = c - b'A' + 1;
            }
            let slot = &mut groups[(c - b'A') as usize];
            if *slot == 0 {
                *slot = group;
            }
        } else {
            group = 0;
        }
    }
    groups
}

/// The drive letter of a path, counted from 0 (A); none for network paths and where there are no letters.
pub fn letter(p: &Path) -> Option<u32> {
    use std::path::{Component, Prefix};
    match p.components().next()? {
        Component::Prefix(x) => match x.kind() {
            Prefix::Disk(b) | Prefix::VerbatimDisk(b) => {
                Some(b.to_ascii_uppercase().wrapping_sub(b'A') as u32).filter(|n| *n < 26)
            }
            _ => None,
        },
        _ => None,
    }
}

/// Without drive letters: whether both paths lie on one file system.
fn same_dev(a: &Path, b: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let dev = |p: &Path| p.ancestors().find_map(|x| fs::metadata(x).ok()).map(|m| m.dev());
        dev(a) == dev(b)
    }
    #[cfg(not(unix))]
    {
        a.components().next() == b.components().next()
    }
}

impl JobConf {
    /// The block a copy is made with, and whether its data is pushed to the disk at the end.
    pub(crate) fn block(&self, len: u64, src: &Path, dst: &Path) -> (usize, bool) {
        let same = match (letter(src), letter(dst)) {
            (Some(a), Some(b)) => {
                let group = self.same[a as usize];
                a == b || (group != 0 && group == self.same[b as usize])
            }
            _ => !cfg!(windows) && same_dev(src, dst),
        };
        self.copy_buffer(len, same)
    }

    pub(crate) fn copy_buffer(&self, len: u64, same: bool) -> (usize, bool) {
        const STEP: u64 = 32 * 1024;
        let i = usize::from(!same);
        let normal = u64::from(self.blocks[i].clamp(32, 1 << 20)) * 1024;
        let large = u64::from(self.blocks[i + 2].min(1 << 20) / 64) * 65536;
        if self.method == 1 && large >= normal && len >= large {
            // Portable stand-in for writing past the cache.
            return (large as usize, len > large && large >= mech::DIRECT_MIN[i]);
        }
        let bytes = len.clamp(1, normal).div_ceil(STEP) * STEP;
        (bytes.min(normal) as usize, false)
    }

    /// Whether the system's own routine copies this file in one go (the compatibility mode).
    fn whole(&self, src: &Path, dst: &Path) -> bool {
        let listed = |p: &Path| {
            letter(p).is_some_and(|l| self.compat >> l & 1 == 1) || (self.compat_usb && crate::sys::removable(p))
        };
        self.compat == u32::MAX || ((self.compat != 0 || self.compat_usb) && (listed(src) || listed(dst)))
    }
}

impl Default for JobConf {
    fn default() -> Self {
        JobConf {
            verify: false,
            dir_dates: false,
            ask_overwrite: true,
            ask_readonly: true,
            ask_hidden: true,
            ask_nonempty: true,
            ask_errors: false,
            precount: false,
            method: 0,
            blocks: mech::COPY_BLOCKS,
            same: [0; 26],
            compat: 0,
            compat_usb: false,
            shell_del: false,
            keep_broken: false,
            rate: 0,
        }
    }
}

/// Whether two files hold the same bytes.
pub fn same_bytes(a: &Path, b: &Path) -> io::Result<bool> {
    same_bytes_until(a, b, &AtomicBool::new(false))
}

/// Like `same_bytes`; an error once `stop` is set.
pub fn same_bytes_until(a: &Path, b: &Path, stop: &AtomicBool) -> io::Result<bool> {
    let mut go = || if stop.load(Ordering::Relaxed) { Err(oe("cancelled")) } else { Ok(()) };
    same_data(fs::File::open(a)?, fs::File::open(b)?, &mut go)
}

/// `tempfile` hands its paths to Windows as they are, so long ones need their long form.
#[cfg(windows)]
fn long_stage(mut stage: tempfile::TempPath) -> io::Result<tempfile::TempPath> {
    let same = tempfile::TempPath::try_from_path(sys::long(&stage))?;
    stage.disable_cleanup(true);
    Ok(same)
}

/// Gives a finished file its name; what has that name is replaced. The way of `tempfile` fails under Windows while
/// anything reads the old file; this one only when the reader does not let others delete it. Virus scanners and the
/// small picture of the overwrite question do let them.
pub fn persist(stage: tempfile::TempPath, dst: &Path) -> io::Result<()> {
    #[cfg(windows)]
    let stage = long_stage(stage)?;
    let from = stage.keep().map_err(|e| e.error)?;
    fs::rename(&from, dst).inspect_err(|_| _ = fs::remove_file(&from))
}

/// Gives a finished file its name, where nothing has that name yet.
pub fn persist_new(stage: tempfile::TempPath, dst: &Path) -> io::Result<()> {
    #[cfg(windows)]
    let (stage, dst) = (long_stage(stage)?, &*sys::long(dst));
    let Err(e) = stage.persist_noclobber(dst) else { return Ok(()) };
    // some drives know no way to do both in one step: look first, then rename
    if fs::symlink_metadata(dst).is_ok() {
        return Err(io::Error::from(io::ErrorKind::AlreadyExists));
    }
    persist(e.path, dst)
}

/// The longest target a link of an archive may have.
const LINK_MAX: u64 = 4096;

/// Makes the symbolic link `dst` with the target `to`, which counts from the folder of `dst`.
fn make_link(to: &str, dst: &Path) -> io::Result<()> {
    #[cfg(unix)]
    return std::os::unix::fs::symlink(raw::path(to), dst);
    #[cfg(windows)]
    {
        let to = to.replace('/', "\\");
        let real = dst.with_file_name("").join(&to);
        let made = match real.is_dir() {
            true => std::os::windows::fs::symlink_dir(&to, dst),
            false => std::os::windows::fs::symlink_file(&to, dst),
        };
        match made {
            // making links is a right most users of Windows lack: the file itself takes the place of the link
            Err(e) if e.raw_os_error() == Some(1314) && real.is_file() => fs::copy(real, dst).map(drop),
            made => made,
        }
    }
}

/// Whether a folder between `root` and `p` (not the root, nor `p` itself) is a link.
fn through_link(root: &Path, p: &Path) -> bool {
    let Ok(rest) = p.strip_prefix(root) else { return true };
    let mut at = root.to_path_buf();
    let parts: Vec<_> = rest.components().collect();
    parts[..parts.len().saturating_sub(1)].iter().any(|c| {
        at.push(c);
        fs::symlink_metadata(&at).is_ok_and(|m| m.is_symlink())
    })
}

/// A link from an archive may point only inside the folder it is unpacked to: its way up ends at that
/// folder at the latest, and goes no other way than down after that.
fn link_inside(root: &Path, dst: &Path, target: &str) -> bool {
    let Some(deep) = dst.parent().and_then(|d| d.strip_prefix(root).ok()).map(|d| d.components().count()) else {
        return false;
    };
    let seps: &[char] = if cfg!(windows) { &['/', '\\'] } else { &['/'] };
    if target.is_empty() || target.starts_with(seps) || (cfg!(windows) && target.contains(':')) {
        return false;
    }
    let parts: Vec<&str> = target.split(seps).filter(|c| !c.is_empty() && *c != ".").collect();
    let ups = parts.iter().take_while(|c| **c == "..").count();
    ups <= deep && !parts[ups..].contains(&"..")
}

/// Gives an unpacked file or folder the rights its archive entry had, as far as the user's own
/// setting for new files (umask) lets them through; `p` was just made with that setting.
fn set_unix_mode(p: &Path, mode: Option<u32>) {
    #[cfg(unix)]
    if let (Some(m @ 1..), Ok(md)) = (mode.map(|m| m & 0o777), fs::metadata(p)) {
        use std::os::unix::fs::PermissionsExt;
        let base = md.permissions().mode() & 0o777;
        let _ = fs::set_permissions(p, fs::Permissions::from_mode(m & (base | (base & 0o444) >> 2)));
    }
    #[cfg(not(unix))]
    let _ = (p, mode);
}

/// The archive a job unpacks. While the thread works, the thread has it.
struct Unpack {
    /// the ZIP file (for another format its copy)
    zip: Zip,
    pass: Option<String>,
    /// the folder it is unpacked into: nothing below it may be reached through a link
    root: PathBuf,
    /// what is left to do for the new folders once their files are in them
    ends: Vec<Task>,
}

impl Unpack {
    /// Unpacks the entry `i` to `dst`, where nothing is or what is there may be replaced.
    fn file(&mut self, i: usize, dst: &Path, broken: bool, ctl: &filejob::Ctl) -> io::Result<()> {
        let size = self.zip.by_index_data(i).map_err(oe)?.size();
        ctl.bytes.fetch_add(size, Ordering::Relaxed);
        unpack_entry(&mut self.zip, i, self.pass.as_deref(), dst, broken, &ctl.stop)
    }

    /// A folder of the archive; one that is new gets its time and rights once its files are in it.
    fn folder(&mut self, index: usize, dst: &Path) -> io::Result<()> {
        if through_link(&self.root, dst) {
            return Err(oe(LINKED));
        }
        let new = !dst.exists();
        fs::create_dir_all(dst)?;
        if new {
            self.ends.push(Task::FolderEnd { index, dst: dst.to_path_buf() });
        }
        Ok(())
    }

    fn folder_end(&self, index: usize, dst: &Path) -> io::Result<()> {
        let f = self.zip.by_index_data(index).map_err(oe)?;
        if let Some(t) = f.last_modified().and_then(zip_time) {
            let _ = set_mtime(dst, t);
        }
        set_unix_mode(dst, f.unix_mode());
        Ok(())
    }

    /// Size and time of an entry.
    fn info(&self, index: usize) -> Option<(u64, Option<SystemTime>)> {
        let f = self.zip.by_index_data(index).ok()?;
        Some((f.size(), f.last_modified().and_then(zip_time)))
    }
}

const LINKED: &str = "a link of the archive is in the way";
const NOT_OPEN: &str = "archive not open";

/// Unpacks one entry: into a new file beside `dst`, which takes its name once it is whole.
/// `broken`: a file whose data is damaged stays as far as it came.
fn unpack_entry(
    ar: &mut Zip,
    i: usize,
    pass: Option<&str>,
    dst: &Path,
    broken: bool,
    stop: &AtomicBool,
) -> io::Result<()> {
    let raw = ar.by_index_data(i).map_err(oe)?;
    let (mode, size) = (raw.unix_mode(), raw.size());
    let f = entry(ar, i, pass)?;
    let when = f.last_modified().and_then(zip_time);
    let dir = dst.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
    fs::create_dir_all(dir)?;
    let mut b = tempfile::Builder::new();
    b.prefix(".twin-");
    #[cfg(unix)]
    b.permissions(std::os::unix::fs::PermissionsExt::from_mode(0o666));
    let (file, stage) = b.tempfile_in(dir)?.into_parts();
    let got = io::copy(&mut crate::pack::Halt(f, stop).take(size.saturating_add(1)), &mut &file).and_then(|n| {
        if n == size {
            Ok(())
        } else {
            Err(oe("the size is not the one the archive says"))
        }
    });
    if let Err(e) = got {
        if broken && !stop.load(Ordering::Relaxed) {
            drop(file);
            persist(stage, dst)?;
        }
        return Err(e);
    }
    if let Some(t) = when {
        let _ = file.set_modified(t);
    }
    drop(file);
    set_unix_mode(&stage, mode);
    persist(stage, dst)
}

/// Makes `dst` a link that points where the link `src` points. An existing `dst` is replaced only once the new one is made.
fn copy_link(src: &Path, dst: &Path) -> io::Result<()> {
    let to = fs::read_link(src)?;
    let dir = dst.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
    fs::create_dir_all(dir)?;
    let made = tempfile::Builder::new().prefix(".twin-").make_in(dir, |p| {
        #[cfg(unix)]
        return std::os::unix::fs::symlink(&to, p);
        #[cfg(windows)]
        return if fs::metadata(src).is_ok_and(|m| m.is_dir()) {
            std::os::windows::fs::symlink_dir(&to, p)
        } else {
            std::os::windows::fs::symlink_file(&to, p)
        };
    })?;
    persist(made.into_temp_path(), dst)
}

/// Pipes, sockets and devices: opening one can wait for ever, and it has no content to copy.
pub fn special(md: &fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileTypeExt;
        let t = md.file_type();
        t.is_fifo() || t.is_socket() || t.is_block_device() || t.is_char_device()
    }
    #[cfg(windows)]
    {
        let _ = md;
        false
    }
}

/// The rights of the folder `src` for the new folder `dst`; `all` = while files still go into it, its owner may write.
fn dir_mode(src: &Path, dst: &Path, all: bool) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(m) = fs::metadata(src) {
            let mode = m.permissions().mode() & 0o7777 | if all { 0o700 } else { 0 };
            let _ = fs::set_permissions(dst, fs::Permissions::from_mode(mode));
        }
    }
    #[cfg(windows)]
    let _ = (src, dst, all);
}

/// A queue of file operations: the window works it off a little every frame, what takes time runs in a thread.
#[derive(Default)]
pub struct Job {
    pub title: String,
    pub tasks: VecDeque<Task>,
    pub total: usize,
    pub current: String,
    /// set while waiting for the person's answer about this file or folder
    pub ask: Option<PathBuf>,
    /// what is asked: 0 the file exists, 1 it is read-only, 2 hidden or a system file (overwriting);
    /// 3 the folder is not empty, 4 read-only, 5 hidden or system (deleting); 6 not enough room; 7 a failure;
    /// 8 the target cannot keep an encrypted file encrypted
    pub why: u8,
    pub conf: JobConf,
    /// "all" answers, one for each kind of question
    all: [Option<bool>; 9],
    /// the encrypted file that may lie unencrypted at the target
    bare: Option<PathBuf>,
    once: Option<bool>,
    skipped: bool,
    pub errors: Vec<String>,
    work: Worker,
    /// the part of the errors that only lacked the rights, as work for the administrator
    pub denied: Vec<crate::admin::Op>,
    /// the target of the running task the person agreed to, and whether something was there
    cleared: Option<(PathBuf, bool)>,
    /// what the administrator could do about the failure that is asked about
    refused: Option<crate::admin::Op>,
    pack: Option<Unpack>,
    /// how many files were left out so far
    pub left_out: usize,
    /// the kind of work: 0 copy, 1 move, 2 delete, 3 pack, 4 unpack
    pub what: u8,
    pub t0: Option<Instant>,
    counted: bool,
    /// copying: bytes written and bytes in all, when they were added up first
    pub size: Option<(u64, u64)>,
    /// deleting: files, folders and bytes found, when they were counted first
    pub found: Option<(u64, u64, u64)>,
    /// whose comments travel along: the source and where it goes (nowhere when it is deleted)
    notes: Vec<(PathBuf, Option<PathBuf>)>,
    /// the store of small pictures and their size, when they follow their files
    /// ponytail: file by file; the pictures of a folder that is moved in one piece stay behind for the clean-up
    pub thumbs: Option<(PathBuf, u32)>,
    /// what the window asked for this job (the settings are applied on top of it every frame)
    pub plan: Plan,
    /// stands still until it is switched off again
    pub paused: bool,
    /// in the background: runs beside the queue, not in it
    pub beside: bool,
    /// in the background: what follows it
    pub chain: Option<Box<crate::work::Chain>>,
    /// the failure question 7 is about
    pub err_text: String,
    /// the two files an overwrite question is about
    pub pair: Option<Box<crate::overask::Pair>>,
    /// the answer to the open question adds to the target: `APPEND` or `RESUME`
    add: u8,
    /// something was left out, so folders that cannot go for that are no surprise
    kept: bool,
    /// targets that two of the sources go to, and whether the first one is there: the second is always asked about
    twice: HashMap<OsString, bool>,
    /// the bytes to copy, once they are listed
    sum: u64,
    /// how many tasks the next run takes, and how many of the one under way are not done yet
    run_len: usize,
    ahead: usize,
    /// the next task is one that a run gave back: the window looks at it
    alone: bool,
    /// a synchronisation run: (ask before overwriting, verify); None for the other jobs
    pub sync: Option<(bool, bool)>,
}

impl Job {
    fn start(mut self, title: &str) -> Job {
        self.t0 = Some(Instant::now());
        self.title = title.into();
        self.total = self.tasks.len();
        self
    }

    /// A single task, for the administrator's helper.
    pub fn one(task: Task) -> Job {
        Job { tasks: [task].into(), ..Default::default() }.start("")
    }

    /// `items`: (source, full destination path).
    pub fn copy(title: &str, items: Vec<(PathBuf, PathBuf)>, mv: bool) -> Job {
        Job::copy_plan(title, items, mv, Plan::default())
    }

    /// Copy or move as the copy window asked: only the files that match `plan.only`, a whole folder is never renamed then.
    pub fn copy_plan(title: &str, items: Vec<(PathBuf, PathBuf)>, mv: bool, plan: Plan) -> Job {
        let mut job = Job { what: mv as u8, plan, ..Default::default() };
        if crate::tools::note_conf().carry {
            job.notes = items.iter().map(|(src, dst)| (src.clone(), Some(dst.clone()))).collect();
        }
        if !items.is_empty() {
            job.tasks.push_back(Task::List { items, way: if mv { Way::Move } else { Way::Copy } });
        }
        job.start(title)
    }

    pub fn delete(title: &str, paths: Vec<PathBuf>, trash: bool) -> Job {
        let mut job = Job { what: 2, ..Default::default() };
        if crate::tools::note_conf().carry {
            job.notes = paths.iter().map(|p| (p.clone(), None)).collect();
        }
        job.tasks.extend(paths.into_iter().map(|path| Task::Delete { path, trash }));
        job.start(title)
    }

    /// Unpacks what lies below `prefix`; `names` limits it to those entries directly below the prefix.
    pub fn unpack(title: &str, zip: &Path, prefix: &str, names: Option<&[String]>, dst: &Path) -> io::Result<Job> {
        Job::unpack_plan(title, zip, prefix, names, dst, Plan { paths: true, ..Plan::default() })
    }

    /// Unpacking as the unpack window asked: the names in `plan.cp`, the folders kept or not, the wildcard filter.
    pub fn unpack_plan(
        title: &str,
        zip: &Path,
        prefix: &str,
        names: Option<&[String]>,
        dst: &Path,
        plan: Plan,
    ) -> io::Result<Job> {
        let (only, paths, cp) = (plan.only.clone(), plan.paths, plan.cp.or_else(|| zip_cp(zip)));
        let mut job = Job { what: 4, plan, ..Default::default() };
        let ar = open_zip(zip)?;
        let (pass, root) = (crate::pack::pass(zip).filter(|p| !p.is_empty()), dst.to_path_buf());
        let mut bytes = 0;
        // links come last: no file of the archive can be written through one
        let mut links = Vec::new();
        // who empties the archive afterwards must know that something stayed behind
        let mut left = 0;
        let mut seen = HashSet::new();
        let names: Option<HashSet<&str>> = names.map(|n| n.iter().map(String::as_str).collect());
        for i in 0..ar.len() {
            let Some((f, name)) = ar.by_index_data(i).ok().and_then(|f| zname(&f, cp).map(|n| (f, n))) else {
                left += 1;
                continue;
            };
            let name = name.replace('\\', "/");
            let Some(rel) = unpack_path(&name, prefix, names.as_ref(), f.is_dir(), paths, &mut job.errors) else {
                continue;
            };
            if filtered(&only, &rel, f.is_dir()) {
                left += 1;
                continue;
            }
            let dst = dst.join(rel);
            // two names that are one file here: only one of them can stay
            if !f.is_dir() && !seen.insert(crate::arcedit::fold(&dst.text())) {
                left += 1;
            }
            match (f.is_dir(), f.is_symlink()) {
                (true, _) => job.tasks.push_back(Task::Folder { index: i, dst }),
                (false, true) => links.push(Task::Link { index: i, dst }),
                (false, false) => {
                    bytes += f.size();
                    job.tasks.push_back(Task::Extract { index: i, dst });
                }
            }
        }
        job.tasks.extend(links);
        job.left_out = left;
        job.size = Some((0, bytes));
        job.pack = Some(Unpack { zip: ar, pass, root, ends: vec![] });
        Ok(job.start(title))
    }

    pub fn done(&self) -> usize {
        self.total.saturating_sub(self.tasks.len() + self.ahead)
    }

    /// 0 to 1: by bytes when they are known, else by the number of steps.
    pub fn progress(&self) -> f32 {
        match self.sum {
            0 => self.done() as f32 / self.total.max(1) as f32,
            all => (self.work.ctl.bytes.load(Ordering::Relaxed) as f32 / all as f32).min(1.0),
        }
    }

    /// At the end: the comments of what was copied, moved or deleted follow their files.
    /// ponytail: the comment file is read once for every name carried; thousands of marked files take their time
    fn carry_notes(&mut self) {
        for (src, dst) in std::mem::take(&mut self.notes) {
            let (Some(dir), Some(name)) = (src.parent(), src.file_name().and_then(|n| n.to_str())) else {
                continue;
            };
            let Some(text) = crate::tools::notes(dir).remove(name) else {
                continue;
            };
            let to = dst.as_deref().filter(|d| d.exists());
            let mut res = Ok(());
            if let Some((d, n)) = to.and_then(|d| Some((d.parent()?, d.file_name()?.to_str()?))) {
                res = crate::tools::set_note(d, n, &text);
            }
            // a comment that did not arrive stays where it was
            if res.is_ok() && fs::symlink_metadata(&src).is_err() {
                res = crate::tools::set_note(dir, name, "");
            }
            if let Err(e) = res {
                self.errors.push(format!("{}: {e}", src.display()));
            }
        }
    }

    /// The answer to a question: yes or no, for this one or for all of its kind. After a failure yes tries again.
    pub fn answer(&mut self, yes: bool, all: bool) {
        self.ask = None;
        self.pair = None;
        if self.why == 7 && !yes {
            let msg = std::mem::take(&mut self.err_text);
            if all {
                self.all[7] = Some(false);
            }
            if let Some(task) = self.tasks.pop_front() {
                self.leave(task, &msg);
            }
        } else if self.why == 8 {
            self.answer_bare(yes, all);
        } else if self.why != 7 {
            self.once = Some(yes);
            if all {
                self.all[self.why as usize] = Some(yes);
            }
        }
    }

    /// The answer for an encrypted file the target can only store unencrypted: it is copied so, or left out.
    fn answer_bare(&mut self, yes: bool, all: bool) {
        self.plan.bare |= yes && all;
        self.all[8] = all.then_some(yes);
        match self.tasks.front() {
            // a run of many knows nothing of this answer
            Some(Task::Copy { src, .. }) if yes => (self.bare, self.alone) = (Some(src.clone()), true),
            Some(Task::Copy { .. }) => {
                let task = self.tasks.pop_front();
                task.into_iter().for_each(|t| self.leave_bare(t));
            }
            _ => {}
        }
    }

    /// An encrypted file stays where it is.
    fn leave_bare(&mut self, task: Task) {
        if let Task::Copy { src, .. } = &task {
            let len = fs::metadata(src).map_or(0, |m| m.len());
            self.work.ctl.bytes.fetch_add(len, Ordering::Relaxed);
        }
        self.settle(task, Ok(true), true);
    }

    /// The target can store this file only unencrypted. That is never done unasked.
    fn ask_bare(&mut self, task: Task) {
        if self.all[8] == Some(false) {
            return self.leave_bare(task);
        }
        self.ask = Some(PathBuf::from(&self.current));
        self.why = 8;
        self.tasks.push_front(task);
    }

    /// The answer to "file exists" that holds from this file on: `over` as in `Plan::over`.
    pub fn answer_rule(&mut self, over: u8) {
        self.ask = None;
        self.pair = None;
        self.plan.over = over;
    }

    /// The file asked about goes to another name in the same folder. A name that is taken is asked about again.
    pub fn answer_name(&mut self, name: &str) {
        self.ask = None;
        self.pair = None;
        if let Some(Task::Copy { dst, .. } | Task::Extract { dst, .. }) = self.tasks.front_mut() {
            dst.set_file_name(raw::path(name));
        }
    }

    /// The file asked about is added to the existing one (`APPEND`), or only what that one lacks (`RESUME`).
    pub fn answer_add(&mut self, add: u8) {
        self.answer(true, false);
        self.add = add;
    }

    /// What the job has been told so far.
    fn said(&self) -> Said {
        Said { conf: self.conf, plan: self.plan.clone(), all: self.all }
    }

    /// Whether `path` may be replaced, or with `del` deleted for good; `None` = the person is asked first.
    /// `set` as in `Said::may`.
    fn asked(&mut self, path: &Path, del: bool, set: Option<bool>) -> Option<bool> {
        let once = self.once.take();
        let again = !del && !self.twice.is_empty() && self.twice.get(&filejob::key(path)) == Some(&true);
        let yes = self.said().may(path, del, set, once, again);
        self.or_ask(path, yes)
    }

    /// Puts the question where there is no answer yet.
    fn or_ask<T>(&mut self, path: &Path, answer: Result<T, u8>) -> Option<T> {
        answer.map_err(|why| (self.why, self.ask) = (why, Some(path.to_path_buf()))).ok()
    }

    /// Works for about `budget`; true when everything is finished.
    pub fn step(&mut self, budget: Duration) -> bool {
        let start = Instant::now();
        self.work.ctl.hold.store(self.paused, Ordering::Relaxed);
        self.work.ctl.rate.store(self.conf.rate, Ordering::Relaxed);
        if self.paused {
            return false;
        }
        // only at the very start: later it would take the place of the work under way, and what that says is lost
        if !std::mem::replace(&mut self.counted, true) && self.conf.precount && self.what == 2 {
            self.count_first();
        }
        loop {
            self.tally();
            let left = budget.saturating_sub(start.elapsed());
            if self.ask.is_some() || (left.is_zero() && !self.work.busy()) {
                return false;
            }
            if self.work.busy() {
                let Some((task, res)) = self.work.poll(left) else { return false };
                self.landed(task, res);
                continue;
            }
            if self.start_run() {
                continue;
            }
            let Some(task) = self.tasks.pop_front() else {
                self.carry_notes();
                return true;
            };
            self.take_on(task);
        }
    }

    /// Does one task here, or gives it to the thread.
    fn take_on(&mut self, task: Task) {
        (self.cleared, self.refused) = (None, None);
        let res = self.run(&task);
        let skipped = std::mem::take(&mut self.skipped);
        // an answer holds for the file it was given for, never for the next one
        (self.once, self.add) = (None, 0);
        // what the thread has taken over is settled when it is done
        if !self.work.busy() {
            self.settle(task, res, skipped);
        }
    }

    /// Hands the next tasks to the thread in one go, as far as no question can come up before the first is done:
    /// whatever has a target already, or is protected from being deleted, is looked at here, one by one.
    fn start_run(&mut self) -> bool {
        let quiet = self.what > 1 || (self.twice.is_empty() && !matches!(self.plan.over, 4..));
        let said = self.said();
        let free = |t: &Task| match t {
            Task::Copy { dst, .. } => fs::symlink_metadata(dst).is_err(),
            Task::Delete { path, trash } => *trash || said.deletes(path).is_some(),
            Task::Extract { .. } | Task::Folder { .. } | Task::FolderEnd { .. } => self.pack.is_some(),
            t => t.place().is_some(),
        };
        // an answer is for the task in front alone
        let alone = std::mem::take(&mut self.alone) || self.once.is_some();
        if alone || !quiet || !self.tasks.front().is_some_and(free) {
            return false;
        }
        (self.cleared, self.refused) = (None, None);
        let n = self.tasks.iter().take(self.run_len.max(RUN)).take_while(|t| t.place().is_some()).count();
        let tasks: Vec<Task> = self.tasks.drain(..n).collect();
        self.ahead = n;
        let pack = self.pack.take();
        self.work.start(Task::Run, move |ctl| filejob::run(tasks, &said, pack, ctl));
        true
    }

    /// A run of tasks ended: the rest waits again, and the last one is looked at like one that ran alone.
    fn ran(&mut self, r: Ran) {
        self.count_done();
        self.ahead = 0;
        self.pack = r.pack;
        if let Some(p) = &mut self.pack {
            self.total += p.ends.len();
            self.tasks.extend(p.ends.drain(..));
        }
        // short after a stop: what is there already in a big folder must not send all the rest to and fro each time
        self.alone = r.last.is_none() && !r.rest.is_empty();
        self.run_len = if r.rest.is_empty() { (self.run_len.max(RUN) * 4).min(RUN << 8) } else { RUN };
        for t in r.rest.into_iter().rev() {
            self.tasks.push_front(t);
        }
        if let Some((task, res)) = r.last {
            self.current = task.place().map(|p| p.display().to_string()).unwrap_or_default();
            if let Task::Copy { dst, .. } = &task {
                self.cleared = Some((dst.clone(), false));
            }
            self.landed(task, res);
        }
    }

    /// Settles the tasks of a run that are done by now.
    fn count_done(&mut self) {
        let did = std::mem::take(&mut *self.work.ctl.did.lock().unwrap_or_else(|e| e.into_inner()));
        self.ahead = self.ahead.saturating_sub(did.len());
        for (task, skipped) in did {
            self.settle(task, Ok(true), skipped);
        }
    }

    /// Whether the thread takes its time: the window need not look again at once.
    pub fn slow(&self) -> bool {
        self.work.slow()
    }

    /// The bytes copied so far, for the window that shows them.
    fn tally(&mut self) {
        if self.ahead > 0 {
            self.count_done();
            self.current = self.work.ctl.at.lock().map(|p| p.display().to_string()).unwrap_or_default();
        }
        if let (4, Some(s)) = (self.what, &mut self.size) {
            s.0 = self.work.ctl.bytes.load(Ordering::Relaxed);
        }
        if self.conf.precount && self.sum > 0 {
            self.size = Some((self.work.ctl.bytes.load(Ordering::Relaxed).min(self.sum), self.sum));
        }
    }

    /// Before a job deletes: how much there is.
    fn count_first(&mut self) {
        let paths: Vec<PathBuf> = self
            .tasks
            .iter()
            .filter_map(|t| match t {
                Task::Delete { path, .. } => Some(path.clone()),
                _ => None,
            })
            .collect();
        self.work.start(Task::List { items: vec![], way: Way::Delete }, move |ctl| filejob::sum(&paths, ctl));
    }

    /// The thread is done with a task.
    fn landed(&mut self, task: Task, res: io::Result<Made>) {
        match res {
            Ok(Made::Done) => {
                if let Task::Copy { dst, .. } = &task {
                    self.twice.entry(filejob::key(dst)).and_modify(|there| *there = true);
                }
                self.settle(task, Ok(true), false)
            }
            Ok(Made::Skipped) => self.settle(task, Ok(true), true),
            Ok(Made::Note(text)) => {
                self.errors.push(format!("{}: {text}", self.current));
                self.kept = true;
                self.settle(task, Ok(true), false);
            }
            Ok(Made::Left(e)) => {
                let src = match &task {
                    Task::Copy { src, .. } => src.clone(),
                    _ => PathBuf::new(),
                };
                self.settle(task, Ok(true), false);
                // only what is left to do is tried again
                self.fail(Task::Delete { path: src, trash: false }, e);
            }
            Ok(Made::Found(f)) => self.unfold(*f),
            Ok(Made::Ran(r)) => self.ran(*r),
            Err(e) if e.to_string() == filejob::BARE => self.ask_bare(task),
            Err(e) => self.settle(task, Err(e), false),
        }
    }

    /// Takes in what a listing found.
    fn unfold(&mut self, f: Found) {
        if f.counts.is_some() {
            self.found = f.counts;
            return;
        }
        for (src, dst) in f.moved {
            crate::oplog::log(0, 0, &copy_line(&src, &dst, true));
            if let Some(t) = &self.thumbs {
                crate::thumbs::follow(t, &src, Some(&dst), true);
            }
        }
        self.kept |= !f.errors.is_empty();
        self.errors.extend(f.errors);
        self.twice.extend(f.twice.into_iter().map(|t| (t, false)));
        self.sum += f.bytes;
        self.total += f.tasks.len();
        for t in f.tasks.into_iter().rev() {
            self.tasks.push_front(t);
        }
    }

    /// What a task that ran leaves behind: tried again later, logged, or its error asked about.
    fn settle(&mut self, task: Task, res: io::Result<bool>, skipped: bool) {
        match res {
            Ok(false) => {
                self.pair = if self.why < 3 { self.pair_of(&task) } else { None };
                self.tasks.push_front(task);
            }
            Ok(true) => {
                self.left_out += skipped as usize;
                if let (false, Some(t)) = (skipped, &self.thumbs) {
                    match &task {
                        Task::Copy { src, dst, mv } => crate::thumbs::follow(t, src, Some(dst), *mv),
                        Task::Delete { path, .. } => crate::thumbs::follow(t, path, None, true),
                        _ => {}
                    }
                }
                self.kept |= skipped;
                let (kind, line) = task.line();
                if !line.is_empty() {
                    crate::oplog::log(kind, 2 * skipped as usize, &line);
                }
            }
            Err(e) => self.fail(task, e),
        }
    }

    /// A task that failed waits in front of the queue until the person says "again" or "skip".
    /// What only an archive can say about itself is no better the second time: that is just listed.
    fn fail(&mut self, task: Task, e: io::Error) {
        let archive = self.what > 2;
        if crate::admin::denied(&task, &e) {
            self.refused = crate::admin::op_for(&task, self.cleared.take());
        }
        // what only lacks the rights is offered to the administrator at the end, all of it in one question
        let later = self.refused.is_some() && crate::admin::possible();
        if later || !self.conf.ask_errors || self.all[7] == Some(false) || (archive && e.raw_os_error().is_none()) {
            return self.leave(task, &e.to_string());
        }
        self.ask = Some(raw::path(&self.current));
        self.why = 7;
        self.err_text = e.to_string();
        self.tasks.push_front(task);
    }

    /// Gives up a task: its error is kept for the report, and what needs its folder is given up with it.
    fn leave(&mut self, task: Task, msg: &str) {
        self.errors.push(format!("{}: {msg}", self.current));
        self.kept = true;
        let refused = self.refused.take();
        let again = refused.is_some();
        self.denied.extend(refused);
        let (kind, line) = task.line();
        if !line.is_empty() {
            crate::oplog::log(kind, 1, &line);
        }
        if let Task::MkDir(d) | Task::DirLike { dst: d, .. } | Task::Folder { dst: d, .. } = &task {
            let (gone, rest) = std::mem::take(&mut self.tasks).into_iter().partition(|t: &Task| t.below(d));
            self.tasks = rest;
            // the administrator makes the folder, and fills it too
            if again {
                let gone: VecDeque<Task> = gone;
                self.denied.extend(gone.iter().filter_map(|t| crate::admin::op_for(t, None)));
            }
        }
    }

    /// Both files of an overwrite question.
    fn pair_of(&mut self, task: &Task) -> Option<Box<crate::overask::Pair>> {
        let (src, dst, info) = match task {
            Task::Copy { src, dst, .. } => {
                let md = fs::metadata(src).ok()?;
                (Some(src.clone()), dst, (md.len(), md.modified().ok()))
            }
            Task::Extract { index, dst } => (None, dst, self.pack.as_ref()?.info(*index)?),
            _ => return None,
        };
        Some(Box::new(crate::overask::Pair::new(src, dst.clone(), info)))
    }

    /// false = waiting for an answer, run the task again later.
    fn run(&mut self, task: &Task) -> io::Result<bool> {
        match task {
            Task::MkDir(p) => self.run_mkdir(p),
            Task::Copy { src, dst, mv } => self.run_copy(src, dst, *mv),
            Task::Space(dir) => self.run_space(dir),
            Task::RmDir(p) => self.run_rmdir(p),
            Task::List { items, way } => {
                self.current = items.first().map(|i| i.0.text()).unwrap_or_default();
                let (items, way, only) = (items.clone(), *way, self.plan.only.clone());
                self.work.start(Task::List { items: items.clone(), way }, move |ctl| {
                    filejob::list(&items, way, &only, ctl).map(|f| Made::Found(Box::new(f)))
                });
                Ok(true)
            }
            Task::DirLike { src, dst } => {
                self.current = dst.display().to_string();
                filejob::new_dir(src, dst).map(|()| true)
            }
            Task::DirTime { src, dst, new, time } => {
                self.current = dst.text();
                filejob::end_dir((src, dst), *new, *time, &self.conf, &self.plan).map(|()| true)
            }
            Task::Run => Ok(true),
            Task::Delete { path, trash } => self.run_delete(path, *trash),
            Task::Extract { index, dst } => self.run_extract(*index, dst),
            Task::Link { index, dst } => self.run_link(*index, dst),
            // only the thread makes these, as long as it has an archive
            Task::Folder { .. } | Task::FolderEnd { .. } => Err(oe(NOT_OPEN)),
        }
    }

    fn run_mkdir(&mut self, p: &Path) -> io::Result<bool> {
        self.current = p.text();
        fs::create_dir_all(p)?;
        Ok(true)
    }

    /// Copies or moves one file: what has to be asked is asked here, the rest is done by the thread.
    fn run_copy(&mut self, src: &Path, dst: &Path, mv: bool) -> io::Result<bool> {
        self.current = src.text();
        let md = fs::symlink_metadata(src)?;
        if self.plan.skip_unread && md.is_file() && fs::File::open(src).is_err() {
            self.skipped = true;
            return Ok(true);
        }
        let info = self.source_info(src, dst, &md, mv)?;
        let (to, aside, set) = match over(self.plan.over, info, dst) {
            Over::Leave => (dst.to_path_buf(), false, Some(false)),
            Over::Name(p) => (p, false, None),
            Over::Aside => (dst.to_path_buf(), true, None),
            Over::Write => (dst.to_path_buf(), false, Some(true)),
            Over::Ask => (dst.to_path_buf(), false, None),
        };
        match if aside { Some(true) } else { self.asked(&to, false, set) } {
            None => return Ok(false),
            Some(false) => {
                self.work.ctl.bytes.fetch_add(md.len(), Ordering::Relaxed);
                self.skipped = true;
                return Ok(true);
            }
            Some(true) => {}
        }
        let order = self.order(src, &to, mv, aside, md.len());
        self.cleared = Some((to.clone(), order.replace));
        self.work.start(Task::Copy { src: src.to_path_buf(), dst: to, mv }, move |ctl| filejob::make(&order, ctl));
        Ok(true)
    }

    /// Size and time of the source. An error where source and target are one and no copy can go beside it.
    fn source_info(
        &self,
        src: &Path,
        dst: &Path,
        md: &fs::Metadata,
        mv: bool,
    ) -> io::Result<(u64, Option<SystemTime>)> {
        // a link that leads nowhere is no other file's twin
        let lost = md.is_symlink() && fs::metadata(src).is_err();
        let same = src == dst || (!lost && dst.try_exists()? && filejob::same_id(src, dst)?);
        // a second one of itself, under another name, is all a file can become in its own place
        if same && (mv || self.plan.over != 4) {
            return Err(oe(filejob::SAME));
        }
        if lost {
            return Ok((0, None));
        }
        fs::metadata(src).map(|m| (m.len(), m.modified().ok()))
    }

    /// What the thread is to do with the file of `len` bytes, now that all questions are answered.
    fn order(&mut self, src: &Path, to: &Path, mv: bool, aside: bool, len: u64) -> Order {
        Order {
            replace: !aside && fs::symlink_metadata(to).is_ok(),
            aside,
            add: std::mem::take(&mut self.add),
            bare: self.plan.bare || self.bare.as_deref() == Some(src),
            ..Order::new((src, to), mv, len, &self.conf, &self.plan)
        }
    }

    /// Removes a folder a move or a deletion has emptied. One that still holds what was left out stays.
    fn run_rmdir(&mut self, p: &Path) -> io::Result<bool> {
        self.current = p.text();
        match filejob::rmdir(p) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) if e.kind() == io::ErrorKind::DirectoryNotEmpty && (self.kept || !self.plan.only.is_empty()) => {
                self.skipped = true;
                // it can go once the administrator has emptied it
                if !self.denied.is_empty() {
                    self.denied.push(crate::admin::Op::RmDir(p.to_path_buf()));
                }
            }
            res => res?,
        }
        Ok(true)
    }

    fn run_space(&mut self, dir: &Path) -> io::Result<bool> {
        self.current = dir.text();
        match self.once.take().or(self.all[6]) {
            None => {
                self.why = 6;
                self.ask = Some(dir.to_path_buf());
                Ok(false)
            }
            Some(true) => Ok(true),
            // nothing is copied then
            Some(false) => {
                self.left_out += self.tasks.len();
                self.tasks.clear();
                Ok(true)
            }
        }
    }

    fn run_delete(&mut self, path: &Path, trash: bool) -> io::Result<bool> {
        self.current = path.text();
        let p = path.to_path_buf();
        let task = |trash| Task::Delete { path: path.to_path_buf(), trash };
        if trash {
            // the recycle bin takes everything without further questions
            self.work.start(task(true), move |_| filejob::bin(&p).map(|()| Made::Done));
            return Ok(true);
        }
        let dir = fs::symlink_metadata(path)?.is_dir();
        match self.asked(path, true, None) {
            None => return Ok(false),
            Some(false) => self.skipped = true,
            Some(true) if self.conf.shell_del && cfg!(windows) => {
                self.work.start(task(false), move |_| crate::sys::shell_delete(&p).map(|()| Made::Done))
            }
            // file by file: that can be stopped, and what is protected in it is asked about
            Some(true) if dir => self.tasks.push_front(Task::List { items: vec![(p.clone(), p)], way: Way::Delete }),
            Some(true) => filejob::unlink(path)?,
        }
        Ok(true)
    }

    /// As `Said::unpacks`, with the answer to an open question; None = the person is asked first.
    fn may_unpack(&mut self, index: usize, dst: &Path) -> io::Result<Option<Option<PathBuf>>> {
        let (said, once) = (self.said(), self.once.take());
        let pack = self.pack.as_ref().ok_or_else(|| oe(NOT_OPEN))?;
        let to = said.unpacks(pack, index, dst, once)?;
        Ok(self.or_ask(dst, to))
    }

    /// Unpacks one file: what has to be asked is asked here, the rest is done by the thread.
    fn run_extract(&mut self, index: usize, dst: &Path) -> io::Result<bool> {
        self.current = dst.text();
        let dst = match self.may_unpack(index, dst)? {
            None => return Ok(false),
            Some(None) => {
                self.skipped = true;
                return Ok(true);
            }
            Some(Some(p)) => p,
        };
        let broken = self.conf.keep_broken;
        let mut pack = self.pack.take().ok_or_else(|| oe(NOT_OPEN))?;
        self.work.start(Task::Run, move |ctl| {
            let res = pack.file(index, &dst, broken, ctl).map(|()| Made::Done);
            let last = Some((Task::Extract { index, dst }, res));
            Ok(Made::Ran(Box::new(Ran { last, rest: vec![], pack: Some(pack) })))
        });
        Ok(true)
    }

    /// Makes the symbolic link of an archive entry, once its target is checked to stay inside the folder.
    fn run_link(&mut self, index: usize, dst: &Path) -> io::Result<bool> {
        self.current = dst.text();
        let ar = self.pack.as_mut().ok_or_else(|| oe(NOT_OPEN))?;
        let mut target = String::new();
        entry(&mut ar.zip, index, ar.pass.as_deref())?.take(LINK_MAX + 1).read_to_string(&mut target)?;
        if target.len() as u64 > LINK_MAX || !link_inside(&ar.root, dst, &target) {
            return Err(oe(format!("{target}: the link points outside the folder it is unpacked to, left out")));
        }
        let dst = match self.may_unpack(index, dst)? {
            None => return Ok(false),
            Some(None) => {
                self.skipped = true;
                return Ok(true);
            }
            Some(Some(p)) => p,
        };
        if let Some(p) = dst.parent() {
            fs::create_dir_all(p)?;
        }
        // the new link is made first: what is there now goes only when that worked
        let dir = dst.parent().unwrap_or(Path::new("."));
        let made = tempfile::Builder::new().prefix(".twin-").make_in(dir, |p| make_link(&target, p))?;
        persist(made.into_temp_path(), &dst)?;
        Ok(true)
    }
}

/// A new ZIP file with the sources and all they hold, for the tests.
#[cfg(test)]
pub fn zip_up(srcs: &[PathBuf], zip: &Path, level: i64) {
    use crate::{arcedit, pack};
    let c = arcedit::Change { add: pack::items(srcs, true, true, false, false).unwrap(), ..Default::default() };
    let how = ZipOpt { level: Some(level), ..Default::default() };
    let (stop, note) = (AtomicBool::new(false), Default::default());
    arcedit::change((zip, pack::Kind::Zip), &pack::Conf::default(), &c, &how, &stop, &note).unwrap();
}

pub fn read_small(path: &str) -> Option<String> {
    // a file the settings name: read whole, so never a big one
    std::fs::metadata(path).ok().filter(|m| m.is_file() && m.len() < 1 << 20)?;
    Some(String::from_utf8_lossy(&std::fs::read(path).ok()?).into_owned())
}

/// Whether the folder lies on another computer.
pub fn on_net(dir: &Path) -> bool {
    #[cfg(test)]
    if slow_dir(dir).is_some() {
        return true;
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    if crate::disks::is_share(dir) {
        return true;
    }
    let s = sys::net_name(dir);
    s.starts_with("\\\\") || s.starts_with("//")
}

/// So many folders are in one another in `deep_folder`: with more, Linux takes no path to the last one.
#[cfg(test)]
pub const DEEP: u64 = 1000;

/// Makes `top` with `DEEP - 1` folders in one another, and a file of three bytes beside the first of them.
#[cfg(test)]
pub fn deep_folder(top: &Path) {
    let mut p = top.to_path_buf();
    fs::create_dir(&p).unwrap();
    fs::write(p.join("a"), "abc").unwrap();
    for _ in 1..DEEP {
        p.push("d");
        fs::create_dir(&p).unwrap();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Threads have a stack of 2 MB: with a call per level it was full after fewer than 495 folders.
    #[test]
    fn very_deep_folders_do_not_overflow_the_stack() {
        let t = tempfile::tempdir().unwrap();
        let (a, b) = (t.path().join("a"), t.path().join("b"));
        deep_folder(&a);
        let stop = AtomicBool::new(false);
        assert_eq!(count_until(&a, &stop), Some((1, DEEP, 3)));
        let mut seen = vec![];
        walk(&a, &mut |p, is_dir| seen.push((p.to_path_buf(), is_dir))).unwrap();
        assert_eq!(seen.len() as u64, DEEP + 1);
        let mut above = std::collections::HashSet::from([t.path()]);
        for (p, _) in &seen {
            assert!(above.contains(p.parent().unwrap()), "a folder comes before what is in it");
            above.insert(p);
        }
        let run = |mut j: Job| {
            j.conf.ask_nonempty = false;
            while !j.step(Duration::from_millis(50)) {
                assert!(j.ask.is_none(), "{}", j.err_text);
            }
            assert!(j.errors.is_empty(), "{:?}", j.errors);
        };
        run(Job::copy("copy", vec![(a.clone(), b.clone())], false));
        assert_eq!(count(&b), (1, DEEP, 3));
        run(Job::delete("delete", vec![a.clone(), b.clone()], false));
        assert!(!a.exists() && !b.exists());
        stop.store(true, Ordering::Relaxed);
        assert_eq!(count_until(t.path(), &stop), None);
    }

    #[cfg(unix)]
    #[test]
    fn links_pipes_and_rights_survive_a_copy() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let t = tempfile::tempdir().unwrap();
        let (a, b) = (t.path().join("a"), t.path().join("b"));
        fs::create_dir_all(a.join("closed")).unwrap();
        fs::write(a.join("run.sh"), "x").unwrap();
        fs::write(a.join("closed/in"), "y").unwrap();
        let mode = |p: &Path, m| fs::set_permissions(p, fs::Permissions::from_mode(m)).unwrap();
        mode(&a.join("run.sh"), 0o755);
        mode(&a.join("closed"), 0o500);
        symlink("run.sh", a.join("file")).unwrap();
        symlink("closed", a.join("dir")).unwrap();
        symlink("gone", a.join("broken")).unwrap();
        assert!(Command::new("mkfifo").arg(a.join("pipe")).status().unwrap().success());
        let mut job = Job::copy("t", vec![(a.clone(), b.clone())], false);
        while !job.step(Duration::from_millis(50)) {}
        assert_eq!(job.errors.len(), 1, "{:?}", job.errors); // the pipe, and nothing hangs on it
        for (l, to) in [("file", "run.sh"), ("dir", "closed"), ("broken", "gone")] {
            assert_eq!(fs::read_link(b.join(l)).unwrap(), Path::new(to));
        }
        let got = |p: &str| fs::metadata(b.join(p)).unwrap().permissions().mode() & 0o777;
        assert_eq!(
            (got("run.sh"), got("closed"), fs::read(b.join("closed/in")).unwrap()),
            (0o755, 0o500, b"y".to_vec())
        );
        mode(&a.join("closed"), 0o700);
        mode(&b.join("closed"), 0o700);
        // the link itself is replaced, never the file it points to
        fs::write(t.path().join("new"), "z").unwrap();
        persist_new(tempfile::NamedTempFile::new_in(t.path()).unwrap().into_temp_path(), &b.join("broken"))
            .unwrap_err();
    }

    /// A network drive has no recycle bin: the file has to stay instead of going for good.
    #[cfg(windows)]
    #[test]
    fn the_bin_never_deletes_for_good() {
        let t = tempfile::tempdir().unwrap();
        fs::write(t.path().join("a.txt"), "x").unwrap();
        let local = t.path().display().to_string();
        let share = PathBuf::from(format!("\\\\localhost\\{}", local.replacen(':', "$", 1))).join("a.txt");
        if !share.exists() {
            return; // only administrators see the drives this way
        }
        let mut job = Job::delete("t", vec![share.clone()], true);
        while !job.step(Duration::from_millis(50)) {}
        assert!(share.exists());
        assert!(job.errors.len() == 1 && job.errors[0].ends_with(filejob::NO_BIN), "{:?}", job.errors);
    }

    #[test]
    fn copy_move_pack_unpack_roundtrip() {
        // a step ends early, as soon as something is asked: a busy machine gets its time
        const LONG: Duration = Duration::from_secs(20);
        let base = std::env::temp_dir().join(format!("twin-panel-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("src/sub")).unwrap();
        fs::write(base.join("src/a.txt"), b"hello").unwrap();
        fs::write(base.join("src/sub/b.bin"), vec![7u8; 100_000]).unwrap();
        let run = |mut j: Job| {
            while !j.step(Duration::from_millis(50)) {
                assert!(j.ask.is_none());
            }
            assert!(j.errors.is_empty(), "{:?}", j.errors);
        };

        run(Job::copy("c", vec![(base.join("src"), base.join("copy"))], false));
        assert_eq!(fs::read(base.join("copy/sub/b.bin")).unwrap().len(), 100_000);
        assert_eq!(count(&base.join("copy")), (2, 2, 100_005));

        zip_up(&[base.join("copy")], &base.join("x.zip"), 6);
        let top = list_zip(&base.join("x.zip"), "").unwrap();
        assert_eq!(top.len(), 1);
        assert!(top[0].is_dir && top[0].name == "copy");
        assert_eq!(list_zip(&base.join("x.zip"), "copy/").unwrap().len(), 2);
        assert_eq!(read_head(&base.join("x.zip"), Some("copy/a.txt"), 100).unwrap(), b"hello");

        run(Job::unpack("u", &base.join("x.zip"), "copy/", Some(&["sub".to_string()]), &base.join("out")).unwrap());
        assert_eq!(fs::read(base.join("out/sub/b.bin")).unwrap().len(), 100_000);
        assert!(!base.join("out/a.txt").exists());

        // overwrite question: copying again must ask, "skip" leaves the file alone
        fs::write(base.join("copy/a.txt"), b"changed").unwrap();
        let mut j = Job::copy("c", vec![(base.join("src"), base.join("copy"))], false);
        while !j.step(Duration::from_millis(50)) {
            if j.ask.is_some() {
                j.answer(false, true);
            }
        }
        assert_eq!(fs::read(base.join("copy/a.txt")).unwrap(), b"changed");

        run(Job::copy("m", vec![(base.join("copy"), base.join("moved"))], true));
        assert!(!base.join("copy").exists() && base.join("moved/a.txt").exists());

        // deleting for good asks about a folder that is not empty; without the question it just goes
        let mut j = Job::delete("d", vec![base.join("moved")], false);
        assert!(!j.step(LONG) && j.why == 3 && j.ask.is_some());
        j.answer(false, false);
        assert!(j.step(LONG) && base.join("moved").exists());
        let mut j = Job::delete("d", vec![base.join("moved")], false);
        j.conf.ask_nonempty = false;
        run(j);
        assert!(!base.join("moved").exists());

        // a read-only file: its own question (and its own "all"), then it is replaced; the copy is compared
        fs::write(base.join("ro.txt"), b"old").unwrap();
        set_attrs(&base.join("ro.txt"), [Some(true), None, None, None]).unwrap();
        let mut j = Job::copy("c", vec![(base.join("src/a.txt"), base.join("ro.txt"))], false);
        j.conf.verify = true;
        assert!(!j.step(LONG) && j.why == 1);
        j.answer(true, true);
        run(j);
        assert_eq!(fs::read(base.join("ro.txt")).unwrap(), b"hello");
        assert!(same_bytes(&base.join("src/a.txt"), &base.join("ro.txt")).unwrap());
        assert!(!same_bytes(&base.join("src/a.txt"), &base.join("src/sub/b.bin")).unwrap());

        // folder times travel with the copy when that is switched on; level 0 stores without packing
        let old = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
        set_mtime(&base.join("src/sub"), old).unwrap();
        let mut j = Job::copy("c", vec![(base.join("src"), base.join("dated"))], false);
        j.conf.dir_dates = true;
        run(j);
        assert_eq!(fs::metadata(base.join("dated/sub")).unwrap().modified().unwrap(), old);
        zip_up(&[base.join("src/sub")], &base.join("stored.zip"), 0);
        assert!(fs::metadata(base.join("stored.zip")).unwrap().len() > 100_000);
        assert!(fs::metadata(base.join("x.zip")).unwrap().len() < 10_000);

        assert!(safe_rel("../evil").is_none() && safe_rel("a/../../evil").is_none());
        // a colon is a letter on Linux; on Windows it must not name a drive or a stream
        let odd = safe_rel("c:/x").unwrap();
        assert!(odd.is_relative() && (cfg!(unix) || !odd.to_string_lossy().contains(':')));
        assert!(!cfg!(windows) || safe_rel("a/con.txt") != Some(PathBuf::from("a/con.txt")));
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn zip_passwords_and_names() {
        let base = std::env::temp_dir().join(format!("twin-panel-zipt-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        for (rel, text) in [("a.txt", "one"), ("ü.txt", "u"), ("日本.txt", "j")] {
            fs::write(base.join(rel), text).unwrap();
        }
        let pack = |rels: &[&str], zip: &Path, how: ZipOpt| {
            let srcs: Vec<PathBuf> = rels.iter().map(|r| base.join(r)).collect();
            let add = crate::pack::items(&srcs, true, true, false, false).unwrap();
            let c = crate::arcedit::Change { add, ..Default::default() };
            let conf = crate::pack::Conf { temp: Some(base.clone()), rig: true, ..Default::default() };
            let (stop, note) = (AtomicBool::new(false), Default::default());
            crate::arcedit::change((zip, crate::pack::Kind::Zip), &conf, &c, &how, &stop, &note).unwrap();
        };
        let head =
            |zip: &Path, name: &str| read_head(zip, Some(name), 100).map(|b| String::from_utf8_lossy(&b).into_owned());

        // a password locks the files and the right one opens them; times travel into the archive and out again
        let old = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
        set_mtime(&base.join("a.txt"), old).unwrap();
        for old_crypt in [false, true] {
            let locked = base.join(format!("locked{old_crypt}.zip"));
            pack(&["a.txt"], &locked, ZipOpt { pass: "geheim".into(), old_crypt, ..Default::default() });
            // the mark of AES in the method field
            assert_eq!(fs::read(&locked).unwrap()[8] == 99, !old_crypt);
            assert!(zip_locked(&locked));
            assert!(crate::pack::wants_pass(&head(&locked, "a.txt").unwrap_err()));
            assert!(zip_pass_ok(&locked, "geheim") && !zip_pass_ok(&locked, "falsch"));
            crate::pack::pass_set(&locked, "geheim");
            assert!(!zip_locked(&locked));
            assert_eq!(head(&locked, "a.txt").unwrap(), "one");
            assert_eq!(test_zip(&locked, &AtomicBool::new(false)).unwrap(), (1, vec![]));
            let out = base.join(format!("out{old_crypt}"));
            let mut j = Job::unpack("u", &locked, "", None, &out).unwrap();
            while !j.step(Duration::from_millis(50)) {}
            assert!(j.errors.is_empty(), "{:?}", j.errors);
            assert_eq!(fs::read(out.join("a.txt")).unwrap(), b"one");
            assert_eq!(fs::metadata(out.join("a.txt")).unwrap().modified().unwrap(), old);
            crate::pack::pass_set(&locked, "");
        }

        // names beyond ASCII: as they are, with the real name in the extra field, or "?" for what DOS cannot spell
        assert_eq!(zip_name("ü.txt", 1), ("ü.txt".to_string(), false));
        assert_eq!(zip_name("ü.txt", 2), ("_.txt".to_string(), true));
        for (mode, want) in [
            (0, ["ü.txt", "日本.txt"]),
            (1, ["ü.txt", "日本.txt"]),
            (2, ["ü.txt", "日本.txt"]),
            (3, ["??.txt", "ü.txt"]),
        ] {
            let z = base.join(format!("n{mode}.zip"));
            pack(&["ü.txt", "日本.txt"], &z, ZipOpt { names: mode, ..Default::default() });
            let mut names: Vec<String> = list_zip(&z, "").unwrap().into_iter().map(|e| e.name).collect();
            names.sort();
            assert_eq!(names, want, "mode {mode}");
            let raw = fs::read(&z).unwrap();
            assert_eq!(raw.windows(6).any(|w| w == b"__.txt"), mode == 1 || mode == 2, "mode {mode}");
        }
        fs::remove_dir_all(&base).unwrap();
    }

    /// The ways to answer for files that exist, when an archive is unpacked over them.
    #[test]
    fn unpacking_asks_like_copying() {
        let t = tempfile::tempdir().unwrap();
        let (zip, to) = (t.path().join("x.zip"), t.path().join("to"));
        fs::create_dir_all(t.path().join("src")).unwrap();
        fs::create_dir_all(&to).unwrap();
        fs::write(t.path().join("src/a.txt"), "from the archive").unwrap();
        zip_up(&[t.path().join("src/a.txt")], &zip, 6);
        let a = to.join("a.txt");
        let put = |secs: u64| {
            fs::write(&a, "mine").unwrap();
            set_mtime(&a, SystemTime::now() - Duration::from_secs(1000) + Duration::from_secs(secs)).unwrap();
        };
        let run = |over: u8| {
            let j = Job::unpack_plan("u", &zip, "", None, &to, Plan { over, paths: true, ..Default::default() });
            let mut j = j.unwrap();
            while !j.step(Duration::from_millis(50)) {
                // on a busy computer a step can end without a question
                if j.ask.is_some() {
                    j.answer(false, false);
                    j.left_out += 100;
                }
            }
            assert!(j.errors.is_empty(), "{:?}", j.errors);
            (fs::read_to_string(&a).unwrap() == "mine", j.left_out)
        };
        put(0);
        // asked and refused; replaced; left out
        assert!(run(0).0 && run(0).1 > 100);
        assert!(!run(1).0);
        put(0);
        assert!(run(2).0 && run(2).1 > 0);
        // by age: a newer one stays, an older one goes
        put(5000);
        assert!(run(3).0);
        put(0);
        assert!(!run(3).0);
        // other names: both are there afterwards
        put(0);
        assert!(run(4).0);
        assert_eq!(fs::read_dir(&to).unwrap().count(), 2);
    }
}

#[cfg(test)]
mod count_tests {
    use super::*;

    #[test]
    fn counting_first_and_comments_that_follow() {
        let base = std::env::temp_dir().join(format!("tp-count-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("src/sub")).unwrap();
        fs::create_dir_all(base.join("to")).unwrap();
        fs::write(base.join("src/a.txt"), vec![1u8; 3000]).unwrap();
        fs::write(base.join("src/sub/b.txt"), vec![2u8; 5000]).unwrap();
        fs::write(base.join("one.txt"), "1").unwrap();
        fn run(mut j: Job) -> Job {
            while !j.step(Duration::from_millis(50)) {
                assert!(j.ask.is_none(), "{:?}", j.ask);
            }
            j
        }
        // without counting the progress goes by steps, with it by bytes
        let j = run(Job::copy("c", vec![(base.join("src"), base.join("to/plain"))], false));
        assert!(j.size.is_none() && j.progress() == 1.0);
        let mut j = Job::copy("c", vec![(base.join("src"), base.join("to/counted"))], false);
        j.conf.precount = true;
        let j = run(j);
        assert_eq!(j.size, Some((8000, 8000)));
        let mut j = Job::delete("d", vec![base.join("to/counted")], false);
        (j.conf.precount, j.conf.ask_nonempty) = (true, false);
        let j = run(j);
        // deleting moves no bytes: it goes by steps, and the window names what was counted
        assert_eq!((j.found, j.size, j.progress()), (Some((2, 2, 8000)), None, 1.0));
        // room that is short is asked about; "skip" copies nothing
        let mut j = Job::copy("c", vec![(base.join("one.txt"), base.join("to/one.txt"))], false);
        j.tasks.push_front(Task::Space(base.join("to")));
        j.total += 1;
        assert!(!j.step(Duration::from_secs(20)));
        assert_eq!((j.why, j.ask.clone()), (6, Some(base.join("to"))));
        j.answer(false, false);
        run(j);
        assert!(!base.join("to/one.txt").exists());

        // comments go along with a copy, leave with a move and die with their file
        let conf =
            |carry| crate::tools::note_conf_set(crate::tools::NoteConf { kind: 5, dos: false, both: true, carry });
        conf(false);
        crate::tools::set_note(&base, "one.txt", "the one").unwrap();
        run(Job::copy("c", vec![(base.join("one.txt"), base.join("to/1.txt"))], false));
        assert!(crate::tools::notes(&base.join("to")).is_empty());
        conf(true);
        run(Job::copy("c", vec![(base.join("one.txt"), base.join("to/copy.txt"))], false));
        assert_eq!(crate::tools::notes(&base.join("to"))["copy.txt"], "the one");
        run(Job::copy("m", vec![(base.join("one.txt"), base.join("to/moved.txt"))], true));
        assert_eq!(crate::tools::notes(&base.join("to"))["moved.txt"], "the one");
        assert!(crate::tools::notes(&base).is_empty() && !base.join("descript.ion").exists());
        // a comment that cannot be written at the target is told of and stays with the source
        fs::create_dir_all(base.join("no/descript.ion")).unwrap();
        fs::write(base.join("n.txt"), "n").unwrap();
        crate::tools::set_note(&base, "n.txt", "kept").unwrap();
        let mut j = Job::copy("m", vec![(base.join("n.txt"), base.join("no/n.txt"))], true);
        while !j.step(Duration::from_secs(20)) {}
        assert!(j.errors.len() == 1 && base.join("no/n.txt").exists(), "{:?}", j.errors);
        assert_eq!(crate::tools::notes(&base)["n.txt"], "kept");
        crate::tools::set_note(&base, "n.txt", "").unwrap();
        run(Job::delete("d", vec![base.join("to/copy.txt")], false));
        assert_eq!(crate::tools::notes(&base.join("to")).len(), 1);
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn copy_methods() {
        assert_eq!((letters("D,E, c"), letters(""), letters("a*")), (0b11100, 0, u32::MAX));
        let d = JobConf::default();
        let c = JobConf { method: 1, blocks: [32, 96, 10240, 319], same: drive_groups("cd,EF"), ..d };
        assert_eq!(c.copy_buffer(0, true), (32768, false));
        assert_eq!(c.copy_buffer(32769, false), (65536, false));
        assert_eq!(c.copy_buffer(262143, false), (96 * 1024, false));
        assert_eq!(c.copy_buffer(262144, false), (262144, false));
        assert_eq!(c.copy_buffer(262145, false), (262144, true));
        assert_eq!(c.copy_buffer(10 << 20, true), (10 << 20, false));
        assert_eq!(c.copy_buffer((10 << 20) + 1, true), (10 << 20, true));
        assert_eq!(JobConf { method: 0, ..c }.copy_buffer(11 << 20, true), (32768, false));
        assert_eq!(d.copy_buffer(5000, true), (32768, false));
        assert_eq!(d.copy_buffer(11 << 20, false), (1 << 20, false));
        assert_eq!(JobConf { blocks: [1; 4], ..c }.copy_buffer(1 << 20, true), (32768, false));
        if cfg!(windows) {
            let p = Path::new;
            assert_eq!(c.block(100000, p("C:\\a"), p("D:\\a")), (32768, false));
            assert_eq!(c.block(100000, p("C:\\a"), p("E:\\a")), (96 * 1024, false));
            assert_eq!(c.block(11 << 20, p("c:\\a"), p("C:\\b")), (10 << 20, true));
            assert_eq!(c.block(11 << 20, p("C:\\a"), p("\\\\pc\\share\\b")), (262144, true));
            assert!(
                JobConf { compat: letters("x"), ..d }.whole(p("C:\\a"), p("X:\\a")) && !d.whole(p("C:\\a"), p("X:\\a"))
            );
        }
        // every way of copying leaves the same bytes; every way of deleting takes them away
        let base = std::env::temp_dir().join(format!("twin-panel-test-methods-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        let data: Vec<u8> = (0..mech::DIRECT_MIN[0] + 5000).map(|i| (i % 251) as u8).collect();
        fs::write(base.join("big.bin"), &data).unwrap();
        let run = |mut j: Job, conf: JobConf| {
            j.conf = conf;
            while !j.step(Duration::from_millis(50)) {
                assert!(j.ask.is_none(), "{:?}", j.ask);
            }
            assert!(j.errors.is_empty(), "{:?}", j.errors);
            j
        };
        let ways = [c, JobConf { compat: u32::MAX, ..d }, JobConf { method: 2, shell_del: true, ..d }];
        for (n, conf) in ways.into_iter().enumerate() {
            let conf = JobConf { verify: true, precount: true, ask_nonempty: false, ..conf };
            let to = base.join(format!("{n}/copy.bin"));
            let j = run(Job::copy("c", vec![(base.join("big.bin"), to.clone())], false), conf);
            assert!(fs::read(&to).unwrap() == data, "way {n}");
            assert_eq!(j.size, Some((data.len() as u64, data.len() as u64)), "way {n}");
            run(Job::copy("m", vec![(to.clone(), base.join(format!("{n}/sub/moved.bin")))], true), conf);
            assert!(!to.exists() && base.join(format!("{n}/sub/moved.bin")).exists(), "way {n}");
            run(Job::delete("d", vec![base.join(n.to_string())], false), conf);
            assert!(!base.join(n.to_string()).exists(), "way {n}");
        }
        fs::remove_dir_all(&base).unwrap();
    }
}
