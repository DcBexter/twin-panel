//! Everything that touches the disk: listings, drives, ZIP archives and the copy/move/delete worker.
use crate::mech;
use std::collections::{HashSet, VecDeque};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};
use std::{fs, process::Command};
use zip::write::SimpleFileOptions;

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

fn oe<E: ToString>(e: E) -> io::Error {
    io::Error::other(e.to_string())
}

fn stamp(t: SystemTime) -> (i64, String) {
    let d: chrono::DateTime<chrono::Local> = t.into();
    (d.timestamp(), d.format("%d.%m.%Y %H:%M").to_string())
}

/// Time stamp of a local date and time as archives and servers give it; 0 when there is no such moment.
pub fn local_stamp(y: i64, mo: i64, d: i64, h: i64, mi: i64, s: i64) -> i64 {
    chrono::NaiveDate::from_ymd_opt(y as i32, mo as u32, d as u32)
        .and_then(|x| x.and_hms_opt(h as u32, mi as u32, s as u32))
        .and_then(|x| x.and_local_timezone(chrono::Local).earliest())
        .map_or(0, |x| x.timestamp())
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
    (name.starts_with('.'), false, if md.permissions().readonly() { "r---" } else { "----" }.into())
}

pub fn list_dir(dir: &Path, show_hidden: bool) -> io::Result<Vec<Entry>> {
    let mut out = Vec::new();
    for de in fs::read_dir(dir)?.flatten() {
        let name = de.file_name().to_string_lossy().into_owned();
        let Ok(mut md) = de.metadata() else { continue };
        let (hidden, sys, attr) = attrs(&name, &md);
        if hidden && !show_hidden {
            continue;
        }
        if md.file_type().is_symlink() {
            if let Ok(m) = fs::metadata(de.path()) {
                md = m;
            }
        }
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
            ..Default::default()
        });
    }
    Ok(out)
}

/// The archive whose names are read in a code page the person chose, and that code page.
pub static ZIP_CP: std::sync::Mutex<Option<(PathBuf, u32)>> = std::sync::Mutex::new(None);

fn zip_cp(zip: &Path) -> Option<u32> {
    ZIP_CP.lock().unwrap().as_ref().filter(|z| z.0 == zip).map(|z| z.1)
}

/// The name of an entry: as the archive says, or its bytes read in the code page `cp`.
fn zname(f: &zip::read::ZipFile<'_, fs::File>, cp: Option<u32>) -> Option<String> {
    match cp {
        Some(cp) if !f.name_raw().is_ascii() => Some(
            crate::sys::decode(cp, f.name_raw()).unwrap_or_else(|| String::from_utf8_lossy(f.name_raw()).into_owned()),
        ),
        _ => f.name().ok().map(|n| n.into_owned()),
    }
}

fn open_zip(zip: &Path) -> io::Result<zip::ZipArchive<fs::File>> {
    // other formats are read through their copy (see pack.rs)
    zip::ZipArchive::new(fs::File::open(crate::pack::resolve(zip)?)?).map_err(oe)
}

/// One entry for reading, with the password typed for the archive where it is locked.
fn entry<'a>(
    ar: &'a mut zip::ZipArchive<fs::File>,
    i: usize,
    pw: Option<&str>,
) -> io::Result<zip::read::ZipFile<'a, fs::File>> {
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
        && open_zip(zip).is_ok_and(|mut ar| (0..ar.len()).any(|i| ar.by_index_raw(i).is_ok_and(|f| f.encrypted())))
}

/// Whether the password opens the archive: its first locked file is read to the end, which checks it.
// ponytail: that file is read whole; a huge first file makes the answer wait
pub fn zip_pass_ok(zip: &Path, pw: &str) -> bool {
    let Ok(mut ar) = open_zip(zip) else { return false };
    let Some(i) = (0..ar.len()).find(|i| ar.by_index_raw(*i).is_ok_and(|f| f.encrypted() && !f.is_dir())) else {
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
fn zip_newest(zip: &Path) -> Option<SystemTime> {
    let mut ar = zip::ZipArchive::new(fs::File::open(zip).ok()?).ok()?;
    (0..ar.len()).filter_map(|i| ar.by_index_raw(i).ok()?.last_modified().and_then(zip_time)).max()
}

/// The letters beyond ASCII that the DOS code page of Western Europe (850) spells.
// ponytail: one fixed page; asking the system for its own page would suit other regions better
const DOS: &str = "ÇüéâäàåçêëèïîìÄÅÉæÆôöòûùÿÖÜø£Ø×ƒáíóúñÑªº¿®¬½¼¡«»ÁÂÀ©¢¥ãÃ¤ðÐÊËÈıÍÎÏ¦ÌÓßÔÒõÕµþÞÚÛÙýÝ¯´±¾¶§÷¸°¨·¹³²";

/// Whether a name can be written with the DOS letters alone.
pub fn dos_name(name: &str) -> bool {
    name.chars().all(|c| c.is_ascii() || DOS.contains(c))
}

/// The name an entry's header gets, and whether the real name goes into an extra field beside it (see `ZipOpt::names`).
fn zip_name(name: &str, mode: u8) -> (String, bool) {
    let plain = || name.chars().map(|c| if c.is_ascii() { c } else { '_' }).collect();
    match mode {
        1 if !dos_name(name) => (plain(), true),
        2 if !name.is_ascii() => (plain(), true),
        3 => (name.chars().map(|c| if c.is_ascii() || DOS.contains(c) { c } else { '?' }).collect(), false),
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

/// Puts the rebuilt file in the archive's place. Across drives it lands beside the archive first,
/// so that the old one is never gone without a whole successor.
// ponytail: that copy is made in one go; a very big archive pauses the window meanwhile
fn replace(tmp: &Path, zip: &Path) -> io::Result<()> {
    if fs::rename(tmp, zip).is_ok() {
        return Ok(());
    }
    let mut part = zip.as_os_str().to_owned();
    part.push(".part");
    let part = PathBuf::from(part);
    fs::copy(tmp, &part).and_then(|_| fs::rename(&part, zip)).inspect_err(|_| {
        let _ = fs::remove_file(&part);
    })
}

/// Entries directly below `prefix` ("" or "folder/sub/") inside a ZIP file.
pub fn list_zip(zip: &Path, prefix: &str) -> io::Result<Vec<Entry>> {
    let mut ar = open_zip(zip)?;
    let mut out: Vec<Entry> = Vec::new();
    let mut dirs = HashSet::new();
    let cp = zip_cp(zip);
    for i in 0..ar.len() {
        let Ok(f) = ar.by_index_raw(i) else { continue };
        let Some(name) = zname(&f, cp) else { continue };
        let name = name.replace('\\', "/");
        let Some(rest) = name.strip_prefix(prefix) else {
            continue;
        };
        let (first, deeper) = match rest.split_once('/') {
            Some((a, _)) => (a, true),
            None => (rest, false),
        };
        if first.is_empty() || (deeper && !dirs.insert(first.to_string())) {
            continue;
        }
        let (mtime, date) = match f.last_modified() {
            Some(d) if !deeper || f.is_dir() => (
                local_stamp(
                    d.year() as i64,
                    d.month() as i64,
                    d.day() as i64,
                    d.hour() as i64,
                    d.minute() as i64,
                    d.second() as i64,
                ),
                format!("{:02}.{:02}.{:04} {:02}:{:02}", d.day(), d.month(), d.year(), d.hour(), d.minute()),
            ),
            _ => (0, String::new()),
        };
        let size = if deeper { 0 } else { f.size() };
        out.push(Entry {
            name: first.into(),
            is_dir: deeper,
            size,
            mtime,
            date,
            attr: "----".into(),
            order: out.len(),
            ..Default::default()
        });
    }
    Ok(out)
}

/// Relative path from an archive that cannot leave the target folder.
fn safe_rel(rest: &str) -> Option<PathBuf> {
    let mut p = PathBuf::new();
    for c in rest.split('/').filter(|c| !c.is_empty() && *c != ".") {
        if c == ".." || c.contains([':', '\\']) {
            return None;
        }
        p.push(c);
    }
    (!p.as_os_str().is_empty()).then_some(p)
}

/// First bytes of a file (on disk, or inside a ZIP when `inner` is given) for the viewer.
pub fn read_head(path: &Path, inner: Option<&str>, max: u64) -> io::Result<Vec<u8>> {
    let mut buf = Vec::new();
    match inner {
        Some(name) => {
            let mut ar = open_zip(path)?;
            let cp = zip_cp(path);
            let idx = (0..ar.len())
                .find(|i| {
                    ar.by_index_raw(*i).ok().and_then(|f| zname(&f, cp)).is_some_and(|n| n.replace('\\', "/") == name)
                })
                .ok_or_else(|| oe("not found in archive"))?;
            entry(&mut ar, idx, crate::pack::pass(path).as_deref())?.take(max).read_to_end(&mut buf)?;
        }
        None => {
            fs::File::open(path)?.take(max).read_to_end(&mut buf)?;
        }
    }
    Ok(buf)
}

pub fn walk(p: &Path, f: &mut dyn FnMut(&Path, bool)) {
    // ponytail: links are not followed; a linked folder is treated as one file
    let is_dir = fs::symlink_metadata(p).map(|m| m.is_dir()).unwrap_or(false);
    walk_from(p, is_dir, f);
}

/// The entries of a listing already say whether they are folders; asking for each one again
/// opens every file on Windows.
fn walk_from(p: &Path, is_dir: bool, f: &mut dyn FnMut(&Path, bool)) {
    f(p, is_dir);
    if is_dir {
        if let Ok(rd) = fs::read_dir(p) {
            for e in rd.flatten() {
                let sub = e.file_type().is_ok_and(|t| t.is_dir());
                walk_from(&e.path(), sub, f);
            }
        }
    }
}

/// (files, folders, bytes) below a path. Links are not followed.
pub fn count(p: &Path) -> (u64, u64, u64) {
    let mut c = (0, 0, 0);
    count_into(p, fs::symlink_metadata(p).ok(), &mut c);
    c
}

/// The metadata of each entry comes with its listing: one system call per file, not two.
fn count_into(p: &Path, md: Option<fs::Metadata>, c: &mut (u64, u64, u64)) {
    if md.as_ref().is_some_and(fs::Metadata::is_dir) {
        c.1 += 1;
        if let Ok(rd) = fs::read_dir(p) {
            for e in rd.flatten() {
                count_into(&e.path(), e.metadata().ok(), c);
            }
        }
    } else {
        c.0 += 1;
        c.2 += md.map_or(0, |m| m.len());
    }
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
#[link(name = "shell32")]
extern "system" {
    fn ShellExecuteW(
        hwnd: isize,
        verb: *const u16,
        file: *const u16,
        params: *const u16,
        dir: *const u16,
        show: i32,
    ) -> isize;
    fn SHObjectProperties(hwnd: isize, kind: u32, name: *const u16, page: *const u16) -> i32;
}

#[cfg(windows)]
#[link(name = "mpr")]
extern "system" {
    fn WNetConnectionDialog(hwnd: isize, kind: u32) -> u32;
    fn WNetDisconnectDialog(hwnd: isize, kind: u32) -> u32;
}

#[cfg(windows)]
fn wide(s: impl AsRef<std::ffi::OsStr>) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    s.as_ref().encode_wide().chain([0]).collect()
}

#[cfg(windows)]
pub fn drives() -> Vec<PathBuf> {
    let mask = unsafe { GetLogicalDrives() };
    (0..26u8).filter(|i| mask >> i & 1 == 1).map(|i| PathBuf::from(format!("{}:\\", (b'A' + i) as char))).collect()
}

#[cfg(not(windows))]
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

#[cfg(windows)]
fn label(p: &Path) -> String {
    use std::os::windows::ffi::OsStrExt;
    let Some(root) = p.ancestors().last() else {
        return String::new();
    };
    let w: Vec<u16> = root.as_os_str().encode_wide().chain([0]).collect();
    let mut buf = [0u16; 261];
    let null = std::ptr::null_mut();
    let ok =
        unsafe { GetVolumeInformationW(w.as_ptr(), buf.as_mut_ptr(), 261, null, null, null, std::ptr::null_mut(), 0) };
    if ok == 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buf[..buf.iter().position(|c| *c == 0).unwrap_or(0)])
}

#[cfg(not(windows))]
fn label(_p: &Path) -> String {
    String::new()
}

/// (volume label, free bytes, total bytes)
pub fn vol_info(p: &Path) -> (String, u64, u64) {
    (label(p), fs4::available_space(p).unwrap_or(0), fs4::total_space(p).unwrap_or(0))
}

/// F4: the text editor; `editor` names another program than the system's.
pub fn edit(path: &Path, editor: &str) -> io::Result<()> {
    editor_command(path, editor).spawn().map(|_| ())
}

pub(crate) fn editor_command(path: &Path, editor: &str) -> Command {
    if !editor.trim().is_empty() {
        let mut c = Command::new(editor.trim());
        c.arg(path);
        return c;
    }
    #[cfg(windows)]
    let mut c = Command::new("notepad.exe");
    #[cfg(target_os = "macos")]
    let mut c = {
        let mut c = Command::new("open");
        c.arg("-t");
        c
    };
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut c = Command::new("xdg-open");
    c.arg(path);
    c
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
    #[cfg(not(windows))]
    let mut c = {
        // ponytail: no terminal window; console programs run unseen
        let mut c = Command::new("sh");
        c.arg("-c").arg(line);
        c
    };
    c.current_dir(dir).spawn().map(|_| ())
}

pub fn terminal(dir: &Path) -> io::Result<()> {
    #[cfg(windows)]
    return run_cmd(dir, "cmd");
    #[cfg(target_os = "macos")]
    return Command::new("open").args(["-a", "Terminal", "."]).current_dir(dir).spawn().map(|_| ());
    #[cfg(all(unix, not(target_os = "macos")))]
    return Command::new("x-terminal-emulator").current_dir(dir).spawn().map(|_| ());
}

/// The files and folders named in `names` (below `dir`, or with their whole path) as one list; what is gone drops out.
pub fn list_paths(dir: &Path, names: &[String]) -> Vec<Entry> {
    let mut out: Vec<Entry> = Vec::new();
    for name in names {
        let Ok(md) = fs::metadata(dir.join(name)) else { continue };
        let (hidden, sys, attr) = attrs(name.rsplit(['/', '\\']).next().unwrap_or(name), &md);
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

/// All files below `dir`, named by their path relative to it (branch view).
pub fn list_branch(dir: &Path, show_hidden: bool) -> io::Result<Vec<Entry>> {
    let sep = std::path::MAIN_SEPARATOR;
    let mut out: Vec<Entry> = Vec::new();
    let mut stack = vec![String::new()];
    while let Some(rel) = stack.pop() {
        // ponytail: cut off at 50,000 files and 32 levels (a link may point back up)
        if out.len() >= 50_000 {
            break;
        }
        let v = match list_dir(&dir.join(&rel), show_hidden) {
            Ok(v) => v,
            Err(e) if rel.is_empty() => return Err(e),
            Err(_) => continue,
        };
        for mut e in v {
            e.name = format!("{rel}{}", e.name);
            if !e.is_dir {
                e.order = out.len();
                out.push(e);
            } else if rel.matches(sep).count() < 32 {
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
                let name = f.name().map(|s| s.to_string()).unwrap_or_default();
                if let Err(e) = io::copy(&mut f, &mut io::sink()) {
                    bad.push(format!("{name}: {e}"));
                }
            }
            Err(e) if crate::pack::wants_pass(&e) => return Err(e),
            Err(e) => bad.push(format!("#{i}: {e}")),
        }
    }
    Ok((n, bad))
}

/// The four attribute letters of a file as flags (r, a, h, s).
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
        let mut a = fs::symlink_metadata(path)?.file_attributes() & 0x3127;
        for (f, bit) in flags.iter().zip([1u32, 0x20, 2, 4]) {
            match f {
                Some(true) => a |= bit,
                Some(false) => a &= !bit,
                None => {}
            }
        }
        if unsafe { SetFileAttributesW(wide(path).as_ptr(), if a == 0 { 0x80 } else { a }) } == 0 {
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
    use chrono::TimeZone;
    let s = s.trim();
    let t = chrono::NaiveDateTime::parse_from_str(s, "%d.%m.%Y %H:%M:%S")
        .or_else(|_| chrono::NaiveDateTime::parse_from_str(s, "%d.%m.%Y %H:%M"))
        .ok()?;
    Some(chrono::Local.from_local_datetime(&t).single()?.into())
}

pub fn set_mtime(path: &Path, t: SystemTime) -> io::Result<()> {
    #[cfg(windows)]
    let f = {
        use std::os::windows::fs::OpenOptionsExt;
        // only the right to change attributes, and folders too
        fs::File::options().access_mode(0x100).custom_flags(0x0200_0000).open(path)?
    };
    #[cfg(not(windows))]
    let f = if path.is_dir() { fs::File::open(path)? } else { fs::File::options().write(true).open(path)? };
    f.set_modified(t)
}

/// Names the drive `p` lies on. Only Windows has one call for this.
pub fn set_label(p: &Path, name: &str) -> io::Result<()> {
    #[cfg(windows)]
    {
        let root = p.ancestors().last().unwrap_or(p);
        if unsafe { SetVolumeLabelW(wide(root).as_ptr(), wide(name).as_ptr()) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = (p, name);
        Err(io::ErrorKind::Unsupported.into())
    }
}

/// Sends a file to the printer the system's way.
pub fn print(path: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        let null = std::ptr::null();
        let r = unsafe { ShellExecuteW(0, wide("print").as_ptr(), wide(path).as_ptr(), null, null, 0) };
        if r <= 32 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
    #[cfg(not(windows))]
    Command::new("lp").arg(path).spawn().map(|_| ())
}

/// "Open with": the system's window for choosing the program of a file type (Windows only).
pub fn associate(path: &Path) -> io::Result<()> {
    #[cfg(windows)]
    return Command::new("rundll32.exe").arg("shell32.dll,OpenAs_RunDLL").arg(path).spawn().map(|_| ());
    #[cfg(not(windows))]
    {
        let _ = path;
        Err(io::ErrorKind::Unsupported.into())
    }
}

/// Network drives. Windows shows its own windows; elsewhere `arg` is the share's address (connect) or mount point.
pub fn net_drive(connect: bool, arg: &str) -> io::Result<()> {
    #[cfg(windows)]
    {
        let _ = arg;
        // the system window blocks its caller until it is closed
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
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let mut c = Command::new("gio");
        c.arg("mount");
        if !connect {
            c.arg("-u");
        }
        c.arg(arg).spawn().map(|_| ())
    }
}

/// Sharing a folder on the network: Windows and macOS open the system's own page, Linux uses Samba's user shares.
pub fn share(on: bool, path: &Path, de: bool) -> io::Result<()> {
    #[cfg(windows)]
    {
        let _ = on;
        let page = wide(if de { "Freigabe" } else { "Sharing" });
        if unsafe { SHObjectProperties(0, 2, wide(path).as_ptr(), page.as_ptr()) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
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
    ZipAdd {
        src: PathBuf,
        name: String,
    },
    ZipDir(String),
    /// an entry of the archive that is rebuilt goes over as it is
    ZipKeep(usize),
    /// a copied folder gets the time of the one it was copied from
    DirTime {
        src: PathBuf,
        dst: PathBuf,
        /// the copy made the folder, so it gets the rights as well
        new: bool,
    },
    /// a new folder like the one it is copied from
    DirLike {
        src: PathBuf,
        dst: PathBuf,
    },
    /// asks before a copy for which the drive of this folder has too little room
    Space(PathBuf),
}

fn copy_line(src: &Path, dst: &Path, mv: bool) -> String {
    format!("{}: {} -> {}", if mv { "Move" } else { "Copy" }, src.display(), dst.display())
}

impl Task {
    /// (kind for the log, its line); no line = nothing to log
    fn line(&self) -> (usize, String) {
        let d = |p: &Path| p.display().to_string();
        match self {
            Task::MkDir(p) | Task::DirLike { dst: p, .. } => (2, format!("NewDir: {}", d(p))),
            Task::Copy { src, dst, mv } => (0, copy_line(src, dst, *mv)),
            Task::RmDir(p) => (2, format!("RemoveDir: {}", d(p))),
            Task::Delete { path, .. } => (1, format!("Delete: {}", d(path))),
            Task::Extract { dst, .. } | Task::Link { dst, .. } => (3, format!("Unpack: {}", d(dst))),
            Task::ZipAdd { src, .. } => (3, format!("Pack: {}", d(src))),
            Task::ZipDir(name) => (3, format!("Pack: {name}")),
            Task::DirTime { .. } | Task::Space(..) | Task::ZipKeep(..) => (2, String::new()),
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
    /// 0 (stored) to 9
    pub zip_level: i64,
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
    /// where an archive is rebuilt; none = the system's temp folder
    pub temp: Option<PathBuf>,
    /// the archive gets the time of its newest entry
    pub newest: bool,
    /// packing with a password: the old ZipCrypto (weak) instead of AES-256
    pub old_crypt: bool,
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
    /// unpacking: the folder names of the entries are kept; without, the files land in the target folder
    pub paths: bool,
    /// unpacking: the code page of the entry names; none = as the archive has them
    pub cp: Option<u32>,
}

/// The first name next to `p` that is free: "a.txt" -> "a (2).txt".
pub fn free_name(p: &Path) -> PathBuf {
    let stem = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let ext = p.extension().map(|s| format!(".{}", s.to_string_lossy())).unwrap_or_default();
    (2..)
        .map(|n| p.with_file_name(format!("{stem} ({n}){ext}")))
        .find(|q| fs::symlink_metadata(q).is_err())
        .unwrap_or_default()
}

/// The rebuilt copy of an archive, on its way to take the archive's place; what is left of it goes.
struct Swap {
    tmp: PathBuf,
    zip: PathBuf,
}

impl Drop for Swap {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.tmp);
    }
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
            zip_level: 6,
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
    use io::BufRead;
    // 64 KiB reads: the default 8 KiB buffer makes a big verify many small system calls
    let mut x = io::BufReader::with_capacity(64 << 10, fs::File::open(a)?);
    let mut y = io::BufReader::with_capacity(64 << 10, fs::File::open(b)?);
    loop {
        let (p, q) = (x.fill_buf()?, y.fill_buf()?);
        let n = p.len().min(q.len());
        if n == 0 {
            return Ok(p.len() == q.len());
        }
        if p[..n] != q[..n] {
            return Ok(false);
        }
        x.consume(n);
        y.consume(n);
    }
}

/// Gives a finished file its name, where nothing has that name yet.
fn persist_new(stage: tempfile::TempPath, dst: &Path) -> io::Result<()> {
    let Err(e) = stage.persist_noclobber(dst) else { return Ok(()) };
    // some drives know no way to do both in one step: look first, then rename
    if fs::symlink_metadata(dst).is_ok() {
        return Err(io::Error::from(io::ErrorKind::AlreadyExists));
    }
    e.path.persist(dst).map_err(|e| e.error)
}

/// The longest target a link of an archive may have.
const LINK_MAX: u64 = 4096;

/// Makes the symbolic link `dst` with the target `to`; the kind of link Windows needs is taken from the target.
fn make_link(to: &Path, dst: &Path) -> io::Result<()> {
    #[cfg(unix)]
    return std::os::unix::fs::symlink(to, dst);
    #[cfg(windows)]
    return if to.is_dir() {
        std::os::windows::fs::symlink_dir(to, dst)
    } else {
        std::os::windows::fs::symlink_file(to, dst)
    };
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

/// A link from an archive may point only inside the folder it is unpacked to, and not through another link:
/// its target is walked from the folder the link sits in.
fn link_inside(root: &Path, dst: &Path, target: &str) -> bool {
    if target.is_empty() || target.starts_with(['/', '\\']) || target.contains(':') {
        return false;
    }
    let Some(mut at) = dst.parent().map(Path::to_path_buf) else { return false };
    if !at.starts_with(root) {
        return false;
    }
    for c in target.split(['/', '\\']) {
        match c {
            "" | "." => {}
            ".." => {
                if at == root || !at.pop() || !at.starts_with(root) {
                    return false;
                }
            }
            _ => {
                at.push(c);
                if fs::symlink_metadata(&at).is_ok_and(|m| m.is_symlink()) {
                    return false;
                }
            }
        }
    }
    true
}

/// Gives an unpacked file the rights its archive entry had (the owner's, group's and others' bits only).
fn set_unix_mode(p: &Path, mode: Option<u32>) {
    #[cfg(unix)]
    if let Some(m) = mode {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(p, fs::Permissions::from_mode(m & 0o777));
    }
    #[cfg(not(unix))]
    let _ = (p, mode);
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
    made.into_temp_path().persist(dst).map_err(|e| e.error)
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

struct Copying {
    r: fs::File,
    w: fs::File,
    // Drop the open handles first, then discard unfinished output on cancel or error.
    stage: tempfile::TempPath,
    replace: bool,
    src: PathBuf,
    dst: PathBuf,
    mv: bool,
    mtime: Option<SystemTime>,
    buf: Vec<u8>,
    /// the data goes to the disk before the copy counts as made
    sync: bool,
}

impl Copying {
    fn finish(self, verify: bool, ntfs: bool) -> io::Result<()> {
        if self.sync || self.mv {
            self.w.sync_data()?;
        }
        if let Some(t) = self.mtime {
            let _ = self.w.set_modified(t);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let source = if self.replace { &self.dst } else { &self.src };
            let mode = fs::metadata(source)?.permissions().mode() & 0o777;
            // drives over the network and sticks may know no rights: the copy counts all the same
            let _ = self.w.set_permissions(fs::Permissions::from_mode(mode));
        }
        drop(self.w);
        if verify && !same_bytes(&self.src, &self.stage)? {
            return Err(oe("the copy differs from the original"));
        }
        if ntfs {
            crate::sys::copy_acl(&self.src, &self.stage)?;
        }
        if self.replace {
            self.stage.persist(&self.dst).map_err(|e| e.error)?;
        } else {
            persist_new(self.stage, &self.dst)?;
        }
        drop(self.r);
        if self.mv {
            fs::remove_file(&self.src)?;
        }
        Ok(())
    }
}

/// A queue of file operations, worked on a little every frame so the window stays alive.
#[derive(Default)]
pub struct Job {
    pub title: String,
    pub tasks: VecDeque<Task>,
    pub total: usize,
    pub current: String,
    /// set while waiting for the person's answer about this file or folder
    pub ask: Option<PathBuf>,
    /// what is asked: 0 the file exists, 1 it is read-only, 2 hidden or a system file (overwriting);
    /// 3 the folder is not empty, 4 read-only, 5 hidden or system (deleting)
    pub why: u8,
    pub conf: JobConf,
    /// "all" answers, one for each kind of question
    all: [Option<bool>; 7],
    once: Option<bool>,
    skipped: bool,
    pub errors: Vec<String>,
    copy: Option<Copying>,
    zipr: Option<zip::ZipArchive<fs::File>>,
    zipw: Option<zip::ZipWriter<fs::File>>,
    /// after the reader and the writer: their files are closed before the rest of a rebuild is removed
    swap: Option<Swap>,
    pub zopt: ZipOpt,
    /// the ZIP file a packing run writes
    zip_at: PathBuf,
    /// the folder an unpacking run writes into: nothing below it may be reached through a link
    unpack_root: Option<PathBuf>,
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
    /// the speed limit: bytes that may still be read, and when the last count was made
    credit: f64,
    clock: Option<Instant>,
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

    /// `items`: (source, full destination path).
    pub fn copy(title: &str, items: Vec<(PathBuf, PathBuf)>, mv: bool) -> Job {
        Job::copy_plan(title, items, mv, Plan::default())
    }

    /// Copy or move as the copy window asked: only the files that match `plan.only`, a whole folder is never renamed then.
    pub fn copy_plan(title: &str, items: Vec<(PathBuf, PathBuf)>, mv: bool, plan: Plan) -> Job {
        let only = plan.only.clone();
        let mut job = Job { what: mv as u8, plan, ..Default::default() };
        let carry = crate::tools::note_conf().carry;
        for (src, dst) in items {
            if dst.starts_with(&src) {
                job.errors.push(format!("{}: cannot be copied or moved into itself", src.display()));
                continue;
            }
            if carry {
                job.notes.push((src.clone(), Some(dst.clone())));
            }
            if mv && only.is_empty() && !dst.exists() && fs::rename(&src, &dst).is_ok() {
                crate::wire::log(0, 0, &copy_line(&src, &dst, true));
                continue;
            }
            job.queue_tree(&src, &dst, &only, mv);
        }
        job.start(title)
    }

    /// Queues the tasks that copy or move the tree `src` to `dst`; `only` picks the files by name.
    fn queue_tree(&mut self, src: &Path, dst: &Path, only: &str, mv: bool) {
        // ponytail: the whole tree is listed up front; a huge tree makes the window pause here
        let mut dirs = Vec::new();
        walk(src, &mut |p, is_dir| {
            let rel = p.strip_prefix(src).unwrap_or(Path::new(""));
            let d = if rel.as_os_str().is_empty() { dst.to_path_buf() } else { dst.join(rel) };
            if is_dir {
                // a folder that is there already keeps its rights
                let new = !d.exists();
                self.tasks.push_back(if new {
                    Task::DirLike { src: p.to_path_buf(), dst: d.clone() }
                } else {
                    Task::MkDir(d.clone())
                });
                dirs.push((p.to_path_buf(), d, new));
            } else if only.is_empty() || p.file_name().is_some_and(|n| mech::wild(only, &n.to_string_lossy())) {
                self.tasks.push_back(Task::Copy { src: p.to_path_buf(), dst: d, mv });
            }
            // else: not of the type asked for
        });
        // the times last: every file written into a folder changes its time
        for (src, dst, new) in dirs.iter().rev().cloned() {
            self.tasks.push_back(Task::DirTime { src, dst, new });
        }
        if mv {
            self.tasks.extend(dirs.into_iter().rev().map(|d| Task::RmDir(d.0)));
        }
    }

    pub fn delete(title: &str, paths: Vec<PathBuf>, trash: bool) -> Job {
        let mut job = Job { what: 2, ..Default::default() };
        if crate::tools::note_conf().carry {
            job.notes = paths.iter().map(|p| (p.clone(), None)).collect();
        }
        job.tasks.extend(paths.into_iter().map(|path| Task::Delete { path, trash }));
        job.start(title)
    }

    /// A new ZIP file with the sources and all they hold, named from their folder on.
    pub fn pack(title: &str, srcs: &[PathBuf], zip_path: &Path) -> io::Result<Job> {
        if zip_path.exists() {
            return Err(oe(format!("{} already exists", zip_path.display())));
        }
        Job::pack_with(title, crate::pack::items(srcs, true, true, false, false), zip_path, ZipOpt::default())
    }

    /// Packs `items` (path, name in the archive, folder) into a ZIP file. One that exists is rebuilt:
    /// what it holds stays, except the entries that come again.
    pub fn pack_with(
        title: &str,
        items: Vec<(PathBuf, String, bool)>,
        zip_path: &Path,
        opt: ZipOpt,
    ) -> io::Result<Job> {
        let mut job = Job { what: 3, zip_at: zip_path.to_path_buf(), ..Default::default() };
        let full = |name: &str| format!("{}{name}", opt.prefix);
        if zip_path.exists() {
            let new: HashSet<String> = items.iter().map(|i| full(&i.1).to_lowercase()).collect();
            job.rebuild(zip_path, opt.temp.as_deref(), &|name| !new.contains(&name.to_lowercase()))?;
        } else {
            job.zipw = Some(zip::ZipWriter::new(fs::File::create(zip_path)?));
        }
        for (src, name, is_dir) in items {
            if src == zip_path {
            } else if is_dir {
                job.tasks.push_back(Task::ZipDir(full(&name)));
            } else {
                job.tasks.push_back(Task::ZipAdd { src, name: full(&name) });
            }
        }
        job.zopt = opt;
        Ok(job.start(title))
    }

    /// Removes entries (`names`: whole names, no "/" at the end) and what lies below them from a ZIP file.
    pub fn zip_delete(title: &str, zip: &Path, names: &[String], temp: Option<PathBuf>) -> io::Result<Job> {
        let mut job = Job { what: 3, zip_at: zip.to_path_buf(), ..Default::default() };
        let gone = |n: &str| {
            names.iter().any(|d| n.strip_prefix(d.as_str()).is_some_and(|r| r.is_empty() || r.starts_with('/')))
        };
        job.rebuild(zip, temp.as_deref(), &|n| !gone(n))?;
        Ok(job.start(title))
    }

    /// Opens a ZIP file for a rebuild: a new file in the temp folder takes over the entries `keep` lets
    /// through (it gets their names without a "/" at the end), and the archive's place when the job ends well.
    fn rebuild(&mut self, zip: &Path, temp: Option<&Path>, keep: &dyn Fn(&str) -> bool) -> io::Result<()> {
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        // the file itself, not a copy of it: what is written must land in the archive
        let mut ar = zip::ZipArchive::new(fs::File::open(zip)?).map_err(oe)?;
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let tmp = temp
            .map_or_else(std::env::temp_dir, Path::to_path_buf)
            .join(format!("twin-panel-{}-{n}.zip.tmp", std::process::id()));
        self.zipw = Some(zip::ZipWriter::new(fs::File::create(&tmp)?));
        self.swap = Some(Swap { tmp, zip: zip.to_path_buf() });
        for i in 0..ar.len() {
            let f = ar.by_index_raw(i).map_err(oe)?;
            let name = zname(&f, zip_cp(zip)).ok_or_else(|| oe("name"))?.replace('\\', "/");
            if keep(name.trim_end_matches('/')) {
                self.tasks.push_back(Task::ZipKeep(i));
            }
        }
        self.zipr = Some(ar);
        Ok(())
    }

    /// The end of a packing run: the archive is closed and, when it was rebuilt, takes the old one's place.
    fn finish_zip(&mut self) {
        let Some(w) = self.zipw.take() else { return };
        let mut res = w.finish().map(drop).map_err(oe);
        self.zipr = None;
        if let Some(s) = self.swap.take() {
            // all or nothing: an entry whose new file failed would be lost with the old archive
            res = res.and_then(|_| match self.errors.is_empty() {
                true => replace(&s.tmp, &s.zip),
                false => Err(oe(format!("{}: left as it was", s.zip.display()))),
            });
        }
        if res.is_ok() && self.zopt.newest {
            if let Some(t) = zip_newest(&self.zip_at) {
                let _ = set_mtime(&self.zip_at, t);
            }
        }
        if let Err(e) = res {
            self.errors.push(e.to_string());
        }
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
        let mut ar = open_zip(zip)?;
        job.zopt.pass = crate::pack::pass(zip).unwrap_or_default();
        job.unpack_root = Some(dst.to_path_buf());
        for i in 0..ar.len() {
            let Ok(f) = ar.by_index_raw(i) else { continue };
            let Some(name) = zname(&f, cp) else { continue };
            let name = name.replace('\\', "/");
            let Some(rest) = name.strip_prefix(prefix) else {
                continue;
            };
            let first = rest.split('/').next().unwrap_or("");
            if names.is_some_and(|n| !n.iter().any(|s| s == first)) {
                continue;
            }
            let Some(rel) = safe_rel(rest) else { continue };
            // without the folder names every file lands in the target folder itself
            let rel = if paths {
                rel
            } else {
                match rel.file_name() {
                    Some(n) if !f.is_dir() => PathBuf::from(n),
                    _ => continue,
                }
            };
            if !only.is_empty()
                && !f.is_dir()
                && !rel.file_name().is_some_and(|n| mech::wild(&only, &n.to_string_lossy()))
            {
                continue;
            }
            if f.is_dir() {
                job.tasks.push_back(Task::MkDir(dst.join(rel)));
            } else if f.is_symlink() {
                job.tasks.push_back(Task::Link { index: i, dst: dst.join(rel) });
            } else {
                job.tasks.push_back(Task::Extract { index: i, dst: dst.join(rel) });
            }
        }
        job.zipr = Some(ar);
        Ok(job.start(title))
    }

    pub fn done(&self) -> usize {
        self.total - self.tasks.len()
    }

    /// 0 to 1: by bytes when they were added up first, else by the number of steps.
    pub fn progress(&self) -> f32 {
        match self.size {
            Some((done, all)) if all > 0 => done as f32 / all as f32,
            _ => self.done() as f32 / self.total.max(1) as f32,
        }
    }

    /// Before the first step: how much there is to do, and whether the target has the room for it.
    /// ponytail: added up in one go, like the listing of the tree itself; a huge tree pauses the window here
    fn count_first(&mut self) {
        match self.what {
            0 | 1 => {
                let len = |t: &Task| match t {
                    Task::Copy { src, .. } => fs::metadata(src).map_or(0, |m| m.len()),
                    _ => 0,
                };
                let all: u64 = self.tasks.iter().map(len).sum();
                self.size = Some((0, all));
                // the first file's target tells the drive
                let to = self.tasks.iter().find_map(|t| match t {
                    Task::Copy { dst, .. } => dst.ancestors().find(|a| a.is_dir()).map(Path::to_path_buf),
                    _ => None,
                });
                if let Some(dir) = to.filter(|d| (1..all).contains(&vol_info(d).1)) {
                    self.tasks.push_front(Task::Space(dir));
                    self.total += 1;
                }
            }
            2 => {
                let mut sum = (0, 0, 0);
                for t in &self.tasks {
                    if let Task::Delete { path, .. } = t {
                        let c = count(path);
                        sum = (sum.0 + c.0, sum.1 + c.1, sum.2 + c.2);
                    }
                }
                self.found = Some(sum);
            }
            _ => {}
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
            if let Some((d, n)) = to.and_then(|d| Some((d.parent()?, d.file_name()?.to_str()?))) {
                let _ = crate::tools::set_note(d, n, &text);
            }
            if fs::symlink_metadata(&src).is_err() {
                let _ = crate::tools::set_note(dir, name, "");
            }
        }
    }

    pub fn answer(&mut self, overwrite: bool, all: bool) {
        self.ask = None;
        if all {
            self.all[self.why as usize] = Some(overwrite);
        } else {
            self.once = Some(overwrite);
        }
    }

    /// Whether `path` may be replaced (or, with `del`, deleted for good); `None` = the person is asked first.
    fn may(&mut self, path: &Path, del: bool) -> Option<bool> {
        self.may_as(path, del, None)
    }

    /// As `may`; `set` = the copy window has decided already (true = replace, false = leave), so nobody is asked.
    fn may_as(&mut self, path: &Path, del: bool, set: Option<bool>) -> Option<bool> {
        let Ok(md) = fs::symlink_metadata(path) else {
            return Some(true);
        };
        let [ro, _, hid, sys] = get_attrs(path);
        let mut c = self.conf;
        if self.plan.hidsys {
            (c.ask_readonly, c.ask_hidden) = (false, false);
        }
        let (why, ask) = if del && md.is_dir() {
            // ponytail: one question for the folder; what lies in it is not asked about file by file
            (3, c.ask_nonempty && fs::read_dir(path).is_ok_and(|mut d| d.next().is_some()))
        } else if ro {
            (1 + 3 * del as u8, c.ask_readonly)
        } else if hid || sys {
            (2 + 3 * del as u8, c.ask_hidden)
        } else {
            (0, !del && c.ask_overwrite)
        };
        let yes = match set {
            Some(v) => Some(v),
            None if ask => self.once.take().or(self.all[why as usize]),
            None => Some(true),
        };
        match yes {
            // such a file can neither be written over nor removed as it is
            Some(true) if (ro || hid || sys) && !md.is_dir() => {
                let _ = set_attrs(path, [Some(false), None, Some(false), Some(false)]);
            }
            None => {
                self.why = why;
                self.ask = Some(path.to_path_buf());
            }
            _ => {}
        }
        yes
    }

    /// The copy window's overwrite option for a target that exists: None = the person is asked as usual,
    /// Some(None) = leave the target, Some(Some(p)) = write to p (the old target has been moved away if it had to be).
    fn over(&self, src: &Path, dst: &Path) -> io::Result<Option<Option<PathBuf>>> {
        let (Ok(dm), Ok(sm)) = (fs::symlink_metadata(dst), fs::metadata(src)) else {
            return Ok(None);
        };
        if self.plan.over == 0 {
            return Ok(None);
        }
        let older = matches!((dm.modified(), sm.modified()), (Ok(d), Ok(s)) if d < s);
        let write = match self.plan.over {
            3 | 8 => older,
            6 => sm.len() > dm.len(),
            7 => sm.len() < dm.len(),
            2 => false,
            _ => true,
        };
        if !write {
            return Ok(Some(None));
        }
        match self.plan.over {
            4 => Ok(Some(Some(free_name(dst)))),
            5 | 8 => {
                fs::rename(dst, free_name(dst))?;
                Ok(Some(Some(dst.to_path_buf())))
            }
            _ => Ok(Some(Some(dst.to_path_buf()))),
        }
    }

    /// The bytes the copy may read now; usize::MAX without a speed limit, 0 = wait for the next step.
    fn allow(&mut self) -> usize {
        if self.conf.rate == 0 {
            return usize::MAX;
        }
        let now = Instant::now();
        let per = self.conf.rate as f64 * 1024.0;
        let last = self.clock.replace(now).unwrap_or(now);
        self.credit = (self.credit + per * (now - last).as_secs_f64()).min(per);
        self.credit.max(0.0) as usize
    }

    /// Works for about `budget`; true when everything is finished.
    pub fn step(&mut self, budget: Duration) -> bool {
        let start = Instant::now();
        if self.conf.precount && !std::mem::replace(&mut self.counted, true) {
            self.count_first();
        }
        while start.elapsed() < budget {
            if self.ask.is_some() {
                return false;
            }
            let want = self.allow();
            if want == 0 && self.copy.is_some() {
                return false;
            }
            if self.copy.is_some() {
                self.pump_copy(want);
                continue;
            }
            let Some(task) = self.tasks.pop_front() else {
                self.finish_zip();
                self.carry_notes();
                return true;
            };
            let res = self.run(&task);
            let skipped = std::mem::take(&mut self.skipped);
            self.settle(task, res, skipped);
        }
        false
    }

    /// One block of the copy in progress, at most `want` bytes.
    fn pump_copy(&mut self, want: usize) {
        let Some(c) = self.copy.as_mut() else {
            return;
        };
        let n_max = want.min(c.buf.len());
        let res = c.r.read(&mut c.buf[..n_max]).and_then(|n| c.w.write_all(&c.buf[..n]).map(|_| n));
        match res {
            Ok(0) => self.finish_copy(),
            Ok(n) => {
                self.credit -= n as f64;
                if let Some(s) = &mut self.size {
                    s.0 += n as u64;
                }
            }
            Err(e) => {
                let c = self.copy.take().unwrap();
                crate::wire::log(0, 1, &copy_line(&c.src, &c.dst, c.mv));
                self.errors.push(format!("{}: {e}", c.src.display()));
            }
        }
    }

    /// The copy in progress has all its bytes: it is finished and logged.
    fn finish_copy(&mut self) {
        let c = self.copy.take().unwrap();
        let (src, dst, mv) = (c.src.clone(), c.dst.clone(), c.mv);
        let end = c.finish(self.conf.verify || self.plan.verify, self.plan.ntfs);
        crate::wire::log(0, end.is_err() as usize, &copy_line(&src, &dst, mv));
        if let Err(e) = end {
            self.errors.push(format!("{}: {e}", src.display()));
        } else if let Some(t) = &self.thumbs {
            crate::thumbs::follow(t, &src, Some(&dst), mv);
        }
    }

    /// What a task that ran leaves behind: tried again later, logged, or its error kept.
    fn settle(&mut self, task: Task, res: io::Result<bool>, skipped: bool) {
        match res {
            Ok(false) => self.tasks.push_front(task),
            // a copy that only began is logged with its last block
            Ok(true) if self.copy.is_some() => {}
            res => {
                if let (Ok(true), false, Some(t)) = (&res, skipped, &self.thumbs) {
                    match &task {
                        Task::Copy { src, dst, mv } => crate::thumbs::follow(t, src, Some(dst), *mv),
                        Task::Delete { path, .. } => crate::thumbs::follow(t, path, None, true),
                        _ => {}
                    }
                }
                let (kind, line) = task.line();
                if !line.is_empty() {
                    let result = if res.is_err() { 1 } else { 2 * skipped as usize };
                    crate::wire::log(kind, result, &line);
                }
                if let Err(e) = res {
                    self.errors.push(format!("{}: {e}", self.current));
                }
            }
        }
    }

    /// false = waiting for an answer, run the task again later.
    fn run(&mut self, task: &Task) -> io::Result<bool> {
        match task {
            Task::MkDir(p) => self.run_mkdir(p),
            Task::Copy { src, dst, mv } => self.run_copy(src, dst, *mv),
            Task::Space(dir) => self.run_space(dir),
            Task::RmDir(p) => {
                self.skipped = fs::remove_dir(p).is_err(); // stays when files in it were skipped
                Ok(true)
            }
            Task::DirLike { src, dst } => {
                let done = self.run_mkdir(dst)?;
                dir_mode(src, dst, true);
                Ok(done)
            }
            Task::DirTime { src, dst, new } => {
                if self.conf.dir_dates {
                    // a time that cannot be set is no reason to call the copy failed
                    let _ = fs::metadata(src).and_then(|m| m.modified()).and_then(|t| set_mtime(dst, t));
                }
                if *new {
                    dir_mode(src, dst, false);
                }
                Ok(true)
            }
            Task::Delete { path, trash } => self.run_delete(path, *trash),
            Task::Extract { index, dst } => self.run_extract(*index, dst),
            Task::Link { index, dst } => self.run_link(*index, dst),
            Task::ZipAdd { src, name } => self.run_zip_add(src, name),
            Task::ZipDir(name) => self.run_zip_dir(name),
            Task::ZipKeep(i) => self.run_zip_keep(*i),
        }
    }

    fn run_mkdir(&mut self, p: &Path) -> io::Result<bool> {
        self.current = p.display().to_string();
        if self.unpack_root.as_deref().is_some_and(|r| through_link(r, p)) {
            return Err(oe("a link of the archive is in the way"));
        }
        fs::create_dir_all(p)?;
        Ok(true)
    }

    /// Copies or moves one file or folder; false while the question about a target is open.
    fn run_copy(&mut self, src: &Path, dst: &Path, mv: bool) -> io::Result<bool> {
        self.current = src.display().to_string();
        if src == dst || (dst.try_exists()? && same_file::is_same_file(src, dst)?) {
            return Err(oe("source and target are the same file"));
        }
        let md = fs::symlink_metadata(src)?;
        if special(&md) && !mv {
            return Err(oe("a pipe, socket or device has no content to copy"));
        }
        let link = md.is_symlink();
        if self.plan.skip_unread && !link && !special(&md) && fs::File::open(src).is_err() {
            self.skipped = true;
            return Ok(true);
        }
        let (target, forced) = match self.over(src, dst)? {
            Some(None) => {
                self.skipped = true;
                return Ok(true);
            }
            Some(Some(p)) => (p, Some(true)),
            None => (dst.to_path_buf(), None),
        };
        let dst = target.as_path();
        let replace = fs::symlink_metadata(dst).is_ok();
        match self.may_as(dst, false, forced) {
            None => return Ok(false),
            Some(false) => {
                self.skipped = true;
                return Ok(true);
            }
            Some(true) => {}
        }
        if mv && fs::rename(src, dst).is_ok() {
            if let (Some(s), Ok(m)) = (&mut self.size, fs::metadata(dst)) {
                s.0 += m.len();
            }
            return Ok(true);
        }
        if special(&md) {
            return Err(oe("a pipe, socket or device cannot go to another drive"));
        }
        if link {
            match copy_link(src, dst) {
                Ok(()) if mv => return fs::remove_file(src).map(|()| true),
                Ok(()) => return Ok(true),
                // a drive without links, or a user who may not make them: the file itself goes over
                Err(_) if fs::metadata(src).is_ok_and(|m| m.is_file()) => {}
                Err(e) => return Err(e),
            }
        }
        let shell = self.conf.method == 2 && cfg!(windows);
        if shell || (self.conf.method != 2 && self.conf.whole(src, dst)) {
            return self.copy_whole(src, dst, mv, shell);
        }
        self.copy_stream(src, dst, mv, replace)
    }

    /// A file copied in one go: by the system's copy, or by std.
    fn copy_whole(&mut self, src: &Path, dst: &Path, mv: bool, shell: bool) -> io::Result<bool> {
        if let Some(p) = dst.parent() {
            fs::create_dir_all(p)?;
        }
        // ponytail: the system copies the file in one go; a very big one pauses the window meanwhile
        if shell {
            crate::sys::shell_op(2, src, Some(dst))?;
        } else {
            fs::copy(src, dst)?;
        }
        if self.plan.ntfs {
            crate::sys::copy_acl(src, dst)?;
        }
        if (self.conf.verify || self.plan.verify) && !same_bytes(src, dst)? {
            return Err(oe("the copy differs from the original"));
        }
        if let (Some(s), Ok(m)) = (&mut self.size, fs::metadata(dst)) {
            s.0 += m.len();
        }
        if mv {
            fs::remove_file(src)?;
        }
        Ok(true)
    }

    /// A file copied block by block: `pump_copy` writes it while the steps run.
    fn copy_stream(&mut self, src: &Path, dst: &Path, mv: bool, replace: bool) -> io::Result<bool> {
        let r = fs::File::open(src)?;
        let md = r.metadata()?;
        let mtime = md.modified().ok();
        if let Some(p) = dst.parent() {
            fs::create_dir_all(p)?;
        }
        let dir = dst.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
        let (w, stage) = tempfile::Builder::new().prefix(".twin-").tempfile_in(dir)?.into_parts();
        let (block, sync) = self.conf.block(md.len(), src, dst);
        self.copy = Some(Copying {
            r,
            w,
            stage,
            replace,
            src: src.to_path_buf(),
            dst: dst.to_path_buf(),
            mv,
            mtime,
            buf: vec![0; block],
            sync,
        });
        Ok(true)
    }

    fn run_space(&mut self, dir: &Path) -> io::Result<bool> {
        self.current = dir.display().to_string();
        match self.once.take().or(self.all[6]) {
            None => {
                self.why = 6;
                self.ask = Some(dir.to_path_buf());
                Ok(false)
            }
            Some(true) => Ok(true),
            // nothing is copied then
            Some(false) => {
                self.tasks.clear();
                Ok(true)
            }
        }
    }

    fn run_delete(&mut self, path: &Path, trash: bool) -> io::Result<bool> {
        self.current = path.display().to_string();
        if trash {
            // the recycle bin takes everything without further questions
            trash::delete(path).map_err(oe)?;
            return Ok(true);
        }
        match self.may(path, true) {
            None => return Ok(false),
            Some(false) => self.skipped = true,
            Some(true) if self.conf.shell_del && cfg!(windows) => crate::sys::shell_op(3, path, None)?,
            Some(true) if fs::symlink_metadata(path)?.is_dir() => fs::remove_dir_all(path)?,
            Some(true) => fs::remove_file(path)?,
        }
        Ok(true)
    }

    fn run_extract(&mut self, index: usize, dst: &Path) -> io::Result<bool> {
        self.current = dst.display().to_string();
        if self.unpack_root.as_deref().is_some_and(|r| through_link(r, dst)) {
            return Err(oe("a link of the archive is in the way"));
        }
        // the unpack window: overwrite (1) or leave the existing files (2); 0 asks
        let forced = match self.plan.over {
            1 => Some(true),
            2 => Some(false),
            _ => None,
        };
        match self.may_as(dst, false, forced) {
            None => return Ok(false),
            Some(false) => {
                self.skipped = true;
                return Ok(true);
            }
            Some(true) => {}
        }
        let pass = Some(self.zopt.pass.as_str()).filter(|p| !p.is_empty());
        let ar = self.zipr.as_mut().ok_or_else(|| oe("archive not open"))?;
        let mode = ar.by_index_raw(index).map_err(oe)?.unix_mode();
        // ponytail: one archive entry per step; a very big entry pauses the window
        let mut f = entry(ar, index, pass)?;
        let when = f.last_modified().and_then(zip_time);
        if let Some(p) = dst.parent() {
            fs::create_dir_all(p)?;
        }
        // a link that is replaced is removed first: writing would go through it to its target
        if fs::symlink_metadata(dst).is_ok_and(|m| m.is_symlink()) {
            fs::remove_file(dst)?;
        }
        let out = fs::File::create(dst)?;
        if let Err(e) = io::copy(&mut f, &mut &out) {
            drop(out);
            if !self.conf.keep_broken {
                let _ = fs::remove_file(dst);
            }
            return Err(e);
        }
        if let Some(t) = when {
            let _ = out.set_modified(t);
        }
        drop(out);
        set_unix_mode(dst, mode);
        Ok(true)
    }

    /// Makes the symbolic link of an archive entry, once its target is checked to stay inside the folder.
    fn run_link(&mut self, index: usize, dst: &Path) -> io::Result<bool> {
        self.current = dst.display().to_string();
        let root = self.unpack_root.clone().ok_or_else(|| oe("archive not open"))?;
        if through_link(&root, dst) {
            return Err(oe("a link of the archive is in the way"));
        }
        let pass = Some(self.zopt.pass.as_str()).filter(|p| !p.is_empty());
        let ar = self.zipr.as_mut().ok_or_else(|| oe("archive not open"))?;
        let mut target = String::new();
        entry(ar, index, pass)?.take(LINK_MAX + 1).read_to_string(&mut target)?;
        if target.len() as u64 > LINK_MAX || !link_inside(&root, dst, &target) {
            return Err(oe(format!("{target}: the link points outside the folder it is unpacked to, left out")));
        }
        match self.may_as(dst, false, None) {
            None => return Ok(false),
            Some(false) => {
                self.skipped = true;
                return Ok(true);
            }
            Some(true) => {}
        }
        if let Some(p) = dst.parent() {
            fs::create_dir_all(p)?;
        }
        if fs::symlink_metadata(dst).is_ok() {
            fs::remove_file(dst)?;
        }
        make_link(Path::new(&target), dst)?;
        Ok(true)
    }

    fn run_zip_add(&mut self, src: &Path, name: &str) -> io::Result<bool> {
        self.current = src.display().to_string();
        let link = fs::symlink_metadata(src)?;
        if link.is_symlink() {
            let (head, opt) = named(SimpleFileOptions::default(), name, self.zopt.names)?;
            let target = fs::read_link(src)?.to_string_lossy().into_owned();
            let w = self.zipw.as_mut().ok_or_else(|| oe("archive not open"))?;
            return w.add_symlink(head.as_str(), target, opt).map(|()| true).map_err(oe);
        }
        let mut r = fs::File::open(src)?;
        let md = r.metadata()?;
        let level = self.zopt.level.unwrap_or(self.conf.zip_level);
        let mut opt = SimpleFileOptions::default()
            .large_file(md.len() > u32::MAX as u64)
            .unix_permissions(crate::pack::mode_of(&md));
        opt = if level == 0 {
            opt.compression_method(zip::CompressionMethod::Stored)
        } else {
            opt.compression_level(Some(level))
        };
        let when = md.modified().ok().map(|t| chrono::DateTime::<chrono::Local>::from(t).naive_local());
        if let Some(d) = when.and_then(|t| zip::DateTime::try_from(t).ok()) {
            opt = opt.last_modified_time(d);
        }
        let (head, opt) = named(opt, name, self.zopt.names)?;
        let w = self.zipw.as_mut().ok_or_else(|| oe("archive not open"))?;
        let pass = self.zopt.pass.as_str();
        if pass.is_empty() {
            w.start_file(head.as_str(), opt).map_err(oe)?;
        } else if self.zopt.old_crypt {
            use zip::unstable::write::FileOptionsExt;
            let opt = opt.with_deprecated_encryption(pass.as_bytes()).map_err(oe)?;
            w.start_file(head.as_str(), opt).map_err(oe)?;
        } else {
            let opt = opt.with_aes_encryption(zip::AesMode::Aes256, pass);
            w.start_file(head.as_str(), opt).map_err(oe)?;
        }
        if let Err(e) = io::copy(&mut r, w) {
            // half an entry would stay in the archive as a broken file
            let _ = w.abort_file();
            return Err(e);
        }
        Ok(true)
    }

    fn run_zip_dir(&mut self, name: &str) -> io::Result<bool> {
        let (head, opt) =
            named(SimpleFileOptions::default(), &format!("{}/", name.trim_end_matches('/')), self.zopt.names)?;
        let w = self.zipw.as_mut().ok_or_else(|| oe("archive not open"))?;
        w.add_directory(head.as_str(), opt).map_err(oe)?;
        Ok(true)
    }

    fn run_zip_keep(&mut self, i: usize) -> io::Result<bool> {
        let (r, w) = (self.zipr.as_mut(), self.zipw.as_mut());
        let (Some(r), Some(w)) = (r, w) else {
            return Err(oe("archive not open"));
        };
        let f = r.by_index_raw(i).map_err(oe)?;
        self.current = f.name().map(|n| n.to_string()).unwrap_or_default();
        w.raw_copy_file(f).map_err(oe)?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn copy_move_pack_unpack_roundtrip() {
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

        run(Job::pack("p", &[base.join("copy")], &base.join("x.zip")).unwrap());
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
        assert!(!j.step(Duration::from_millis(50)) && j.why == 3 && j.ask.is_some());
        j.answer(false, false);
        assert!(j.step(Duration::from_millis(50)) && base.join("moved").exists());
        let mut j = Job::delete("d", vec![base.join("moved")], false);
        j.conf.ask_nonempty = false;
        run(j);
        assert!(!base.join("moved").exists());

        // a read-only file: its own question (and its own "all"), then it is replaced; the copy is compared
        fs::write(base.join("ro.txt"), b"old").unwrap();
        set_attrs(&base.join("ro.txt"), [Some(true), None, None, None]).unwrap();
        let mut j = Job::copy("c", vec![(base.join("src/a.txt"), base.join("ro.txt"))], false);
        j.conf.verify = true;
        assert!(!j.step(Duration::from_millis(50)) && j.why == 1);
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
        let mut j = Job::pack("p", &[base.join("src/sub")], &base.join("stored.zip")).unwrap();
        j.conf.zip_level = 0;
        run(j);
        assert!(fs::metadata(base.join("stored.zip")).unwrap().len() > 100_000);
        assert!(fs::metadata(base.join("x.zip")).unwrap().len() < 10_000);

        assert!(safe_rel("../evil").is_none() && safe_rel("a/../../evil").is_none() && safe_rel("c:/x").is_none());
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn zip_files_change_in_place() {
        let base = std::env::temp_dir().join(format!("twin-panel-zipt-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("d")).unwrap();
        let w = |rel: &str, text: &str| fs::write(base.join(rel), text).unwrap();
        for (rel, text) in [("a.txt", "one"), ("d/b.txt", "two"), ("c.txt", "three"), ("ü.txt", "u"), ("日本.txt", "j")]
        {
            w(rel, text);
        }
        let run = |j: io::Result<Job>| {
            let mut j = j.unwrap();
            while !j.step(Duration::from_millis(50)) {
                assert!(j.ask.is_none());
            }
            assert!(j.errors.is_empty(), "{:?}", j.errors);
        };
        let items = |rels: &[&str]| {
            crate::pack::items(&rels.iter().map(|r| base.join(r)).collect::<Vec<_>>(), true, true, false, false)
        };
        let here = || ZipOpt { temp: Some(base.clone()), ..Default::default() };
        let head =
            |zip: &Path, name: &str| read_head(zip, Some(name), 100).map(|b| String::from_utf8_lossy(&b).into_owned());
        let names = |zip: &Path, pre: &str| {
            let mut n: Vec<String> = list_zip(zip, pre).unwrap().into_iter().map(|e| e.name).collect();
            n.sort();
            n
        };
        let rests = || {
            fs::read_dir(&base).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().ends_with(".tmp")).count()
        };
        let x = base.join("x.zip");

        // a file that comes again replaces its entry, the rest stays; a prefix puts new files into a folder
        run(Job::pack("p", &[base.join("a.txt"), base.join("d")], &x));
        w("a.txt", "ONE");
        run(Job::pack_with("p", items(&["a.txt"]), &x, here()));
        assert_eq!(head(&x, "a.txt").unwrap(), "ONE");
        assert_eq!(head(&x, "d/b.txt").unwrap(), "two");
        assert_eq!(names(&x, ""), ["a.txt", "d"]);
        run(Job::pack_with("p", items(&["c.txt"]), &x, ZipOpt { prefix: "d/".into(), ..here() }));
        assert_eq!(names(&x, "d/"), ["b.txt", "c.txt"]);

        // a run with a failure, and one that is given up, leave the archive as it was - and nothing behind
        let mut j = Job::pack_with("p", vec![(base.join("missing.txt"), "a.txt".into(), false)], &x, here()).unwrap();
        while !j.step(Duration::from_millis(50)) {}
        assert!(!j.errors.is_empty());
        drop(j);
        drop(Job::pack_with("p", items(&["c.txt"]), &x, here()).unwrap());
        assert_eq!(head(&x, "a.txt").unwrap(), "ONE");
        assert_eq!((names(&x, "").len(), rests()), (2, 0));

        // deleting takes a folder with all it holds
        run(Job::zip_delete("d", &x, &["d".into()], Some(base.clone())));
        assert_eq!(names(&x, ""), ["a.txt"]);
        assert_eq!(rests(), 0);

        // a password locks the files and the right one opens them; times travel into the archive and out again
        let locked = base.join("locked.zip");
        let old = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
        set_mtime(&base.join("a.txt"), old).unwrap();
        run(Job::pack_with("p", items(&["a.txt"]), &locked, ZipOpt { pass: "geheim".into(), newest: true, ..here() }));
        assert_eq!(fs::metadata(&locked).unwrap().modified().unwrap(), old);
        assert!(zip_locked(&locked) && !zip_locked(&x));
        assert!(crate::pack::wants_pass(&head(&locked, "a.txt").unwrap_err()));
        assert!(zip_pass_ok(&locked, "geheim") && !zip_pass_ok(&locked, "falsch"));
        crate::pack::pass_set(&locked, "geheim");
        assert!(!zip_locked(&locked));
        assert_eq!(head(&locked, "a.txt").unwrap(), "ONE");
        assert_eq!(test_zip(&locked, &AtomicBool::new(false)).unwrap(), (1, vec![]));
        run(Job::unpack("u", &locked, "", None, &base.join("out")));
        assert_eq!(fs::read(base.join("out/a.txt")).unwrap(), b"ONE");
        assert_eq!(fs::metadata(base.join("out/a.txt")).unwrap().modified().unwrap(), old);
        crate::pack::pass_set(&locked, "");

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
            run(Job::pack_with("p", items(&["ü.txt", "日本.txt"]), &z, ZipOpt { names: mode, ..here() }));
            assert_eq!(names(&z, ""), want, "mode {mode}");
            let raw = fs::read(&z).unwrap();
            assert_eq!(raw.windows(6).any(|w| w == b"__.txt"), mode == 1 || mode == 2, "mode {mode}");
        }
        fs::remove_dir_all(&base).unwrap();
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
        assert_eq!(run(j).found, Some((2, 2, 8000)));
        // room that is short is asked about; "skip" copies nothing
        let mut j = Job::copy("c", vec![(base.join("one.txt"), base.join("to/one.txt"))], false);
        j.tasks.push_front(Task::Space(base.join("to")));
        j.total += 1;
        assert!(!j.step(Duration::from_millis(50)));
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
        run(Job::delete("d", vec![base.join("to/copy.txt")], false));
        assert_eq!(crate::tools::notes(&base.join("to")).len(), 1);
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn cancelled_replace_and_hard_link_do_not_damage_data() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("source");
        let dst = tmp.path().join("target");
        fs::write(&src, b"new contents").unwrap();
        fs::write(&dst, b"keep me").unwrap();
        let start = || {
            let mut j = Job::copy("copy", vec![(src.clone(), dst.clone())], false);
            j.conf.ask_overwrite = false;
            j
        };
        let mut j = start();
        let task = j.tasks.pop_front().unwrap();
        assert!(j.run(&task).unwrap());
        j.copy.as_mut().unwrap().w.write_all(b"partial").unwrap();
        drop(j);
        assert_eq!(fs::read(&dst).unwrap(), b"keep me");
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 2);

        fs::remove_file(&dst).unwrap();
        fs::hard_link(&src, &dst).unwrap();
        let mut j = start();
        while !j.step(Duration::from_millis(10)) {}
        assert_eq!(j.errors.len(), 1);
        assert_eq!(fs::read(&src).unwrap(), b"new contents");
        assert_eq!(fs::read(&dst).unwrap(), b"new contents");
    }

    #[test]
    fn late_destination_is_never_overwritten_without_approval() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("source");
        let dst = tmp.path().join("target");
        fs::write(&src, b"source").unwrap();
        let mut j = Job::copy("copy", vec![(src, dst.clone())], false);
        let task = j.tasks.pop_front().unwrap();
        assert!(j.run(&task).unwrap());
        fs::write(&dst, b"late file").unwrap();
        while !j.step(Duration::from_millis(10)) {}
        assert_eq!(j.errors.len(), 1);
        assert_eq!(fs::read(&dst).unwrap(), b"late file");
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
        assert_eq!(JobConf { method: 1, ..d }.copy_buffer(11 << 20, false), (65536, false));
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
