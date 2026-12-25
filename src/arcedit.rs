//! Changing archives: adding, deleting, renaming and new folders for ZIP, TAR (plain or packed), 7z and the
//! formats that hold one packed file. The new archive is written beside the old one and takes its place
//! only when it is whole; what is not touched is copied as it is packed.
use crate::arcfmt::{self, From7, SevenOpt};
use crate::fsops::{self, ZipOpt};
use crate::pack::{self, bad, cannot, clean_name, oe, Conf, Halt, Kind};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{self, BufReader, BufWriter, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

/// What to do with files of the same name that are in the archive already.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub enum Clash {
    /// nothing is written, and the error names them
    #[default]
    Ask,
    Replace,
    /// they stay, the new ones are left out
    Skip,
}

/// What changes in an archive. All names are whole paths in it, without "/" at the end.
#[derive(Clone, Default)]
pub struct Change {
    /// entries that go, each with all it holds
    pub remove: Vec<String>,
    /// old and new name; what a folder holds goes with it
    pub rename: Vec<(String, String)>,
    pub dirs: Vec<String>,
    /// file, folder or link on the disk; its name in the archive; whether it is a folder
    pub add: Vec<(PathBuf, String, bool)>,
    pub clash: Clash,
}

/// What becomes of one entry.
#[derive(PartialEq, Eq, Debug)]
enum Fate {
    Keep,
    Drop,
    Name(String),
}

/// Two names that are one file where the archive is unpacked: on Windows capitals make no difference.
pub fn fold(name: &str) -> String {
    if cfg!(windows) {
        name.to_lowercase()
    } else {
        name.to_string()
    }
}

/// `name` below the folder `dir` (or that itself): what follows the folder's name.
fn below<'a>(name: &'a str, dir: &str) -> Option<&'a str> {
    name.strip_prefix(dir).filter(|r| r.is_empty() || r.starts_with('/'))
}

/// A change made ready for one archive: the names it brings, to find those that go for them.
struct Plan<'a> {
    c: &'a Change,
    new: HashSet<String>,
    add: Vec<(PathBuf, String, bool)>,
    dirs: Vec<String>,
}

/// No two files get one name, and none the name of a file that stays.
fn names_free(rename: &[(String, String)], old: &HashMap<String, bool>) -> io::Result<()> {
    let mut taken = HashSet::new();
    for (_, to) in rename {
        if !taken.insert(fold(to)) {
            return Err(oe(format!("{to}: two files would have this name")));
        }
        if old.contains_key(&fold(to)) && !rename.iter().any(|r| fold(&r.0) == fold(to)) {
            return Err(io::Error::new(io::ErrorKind::AlreadyExists, to.clone()));
        }
    }
    Ok(())
}

impl Plan<'_> {
    /// `have`: the names in the archive so far, and whether each is a folder.
    fn new<'a>(c: &'a Change, arc: &Path, have: &HashMap<String, bool>) -> io::Result<Plan<'a>> {
        let gone = |n: &str| c.remove.iter().any(|d| below(n, d).is_some());
        let old: HashMap<String, bool> =
            have.iter().filter(|(n, _)| !gone(n)).map(|(n, dir)| (fold(n), *dir)).collect();
        names_free(&c.rename, &old)?;
        let me = fs::canonicalize(arc).ok();
        let mut add = Vec::new();
        let mut twice = Vec::new();
        for item in &c.add {
            let (path, name, is_dir) = item;
            // the archive does not go into itself, and pipes and sockets have no content
            let odd = !is_dir && (fsops::special(&fs::symlink_metadata(path)?) || fs::canonicalize(path).ok() == me);
            match old.get(&fold(name)) {
                _ if odd => crate::wire::log(3, 2, &format!("Pack: {}", path.display())),
                None => add.push(item.clone()),
                // a folder that is there takes the new files in
                Some(true) if *is_dir => {}
                Some(was_dir) if *was_dir != *is_dir => {
                    return Err(oe(format!("{name}: a file and a folder cannot have the same name")));
                }
                Some(_) => {
                    twice.push(name.as_str());
                    if c.clash != Clash::Skip {
                        add.push(item.clone());
                    }
                }
            }
        }
        if c.clash == Clash::Ask && !twice.is_empty() {
            return Err(io::Error::new(io::ErrorKind::AlreadyExists, twice.join("\n")));
        }
        let dirs = c.dirs.iter().filter(|d| !old.contains_key(&fold(d))).cloned().collect();
        let mut new = HashSet::new();
        // without their folders two files can end up with one name
        if let Some(a) = add.iter().filter(|a| !a.2).find(|a| !new.insert(fold(&a.1))) {
            return Err(oe(format!("{}: two files would have this name", a.1)));
        }
        Ok(Plan { c, new, add, dirs })
    }

    fn fate(&self, name: &str) -> Fate {
        if self.new.contains(&fold(name)) || self.c.remove.iter().any(|d| below(name, d).is_some()) {
            return Fate::Drop;
        }
        let new = self.c.rename.iter().find_map(|(old, new)| Some(format!("{new}{}", below(name, old)?)));
        new.map_or(Fate::Keep, Fate::Name)
    }
}

/// True for an archive this module can write to: its format is known here, and it is one whole file
/// without a program in front.
pub fn changes(arc: &Path, conf: &Conf) -> bool {
    conf.kind_at(arc).is_some_and(Kind::is_own)
        && arcfmt::split_parts(arc).is_none()
        && arcfmt::sniff_program(arc).is_none()
}

/// The file itself where `p` is a link to it: the link stays, and what it points to is replaced.
fn real(p: &Path) -> PathBuf {
    match fs::symlink_metadata(p).is_ok_and(|m| m.is_symlink()) {
        true => fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf()),
        false => p.to_path_buf(),
    }
}

/// The rights of the archive that is there already; an error where it must not be written.
fn writable(path: &Path, old: bool, conf: &Conf) -> io::Result<Option<fs::Metadata>> {
    if old && !changes(path, conf) {
        return Err(cannot("this archive can only be read"));
    }
    let md = if old { Some(fs::metadata(path)?) } else { None };
    if md.as_ref().is_some_and(|m| m.permissions().readonly()) {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "the archive is read-only"));
    }
    Ok(md)
}

/// The archives something is written to at this moment.
static HELD: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// An archive nobody else in this program writes to until this goes.
pub struct Hold(PathBuf);

impl Drop for Hold {
    fn drop(&mut self) {
        HELD.lock().unwrap_or_else(|e| e.into_inner()).retain(|p| *p != self.0);
    }
}

/// Waits until `arc` is free: of two changes at once the first one's work would be lost.
pub fn hold(arc: &Path, stop: &AtomicBool) -> io::Result<Hold> {
    let (dir, name) = (arc.parent().unwrap_or(Path::new("")), arc.file_name().unwrap_or_default());
    let at = PathBuf::from(fold(&fs::canonicalize(dir).unwrap_or(dir.into()).join(name).to_string_lossy()));
    loop {
        let mut held = HELD.lock().unwrap_or_else(|e| e.into_inner());
        if !held.contains(&at) {
            held.push(at.clone());
            return Ok(Hold(at));
        }
        drop(held);
        pack::stopped(stop)?;
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

/// Changes the archive `arc`, or makes it. `kind` is the format of a new one.
pub fn change(
    (arc, kind): (&Path, Kind),
    conf: &Conf,
    c: &Change,
    how: &ZipOpt,
    stop: &AtomicBool,
    note: &Mutex<String>,
) -> io::Result<()> {
    let path = real(arc);
    let _hold = hold(&path, stop)?;
    let old = fs::symlink_metadata(&path).is_ok();
    let kind = if old { conf.kind_at(&path).unwrap_or(kind) } else { kind };
    let md = writable(&path, old, conf)?;
    if old && kind.is_single() && c.clash != Clash::Replace {
        // its one file goes for the new one
        return match c.clash {
            Clash::Skip => Ok(()),
            _ => Err(io::Error::new(io::ErrorKind::AlreadyExists, path.display().to_string())),
        };
    }
    let before = pack::key(&path);
    let have = if old { names(arc, conf, stop, note)? } else { HashMap::new() };
    let plan = Plan::new(c, &path, &have)?;
    let dir = path.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let mut b = tempfile::Builder::new();
    b.prefix(".twin-").suffix(".tmp");
    #[cfg(unix)]
    b.permissions(std::os::unix::fs::PermissionsExt::from_mode(0o666));
    let (file, stage) = b.tempfile_in(dir)?.into_parts();
    let w = Work { arc, path: &path, old, conf, plan: &plan, how, stop, note };
    crate::extra::say(note, path.display());
    let done = match kind {
        Kind::Zip => w.zip(file),
        Kind::Seven => w.seven(file),
        k if k.is_tar() => w.tar(k, file),
        k if k.is_single() => w.single(k, file),
        _ => Err(cannot("this format can only be read")),
    };
    pack::or_stopped(stop, done)?;
    w.dress(kind, &stage, md)?;
    // on the disk for certain before the old one goes: after a crash there is the old archive or the new one
    fs::File::options().write(true).open(&stage)?.sync_all()?;
    pack::stopped(stop)?;
    if pack::key(&path) != before {
        return Err(oe("the archive was changed by another program meanwhile; nothing was written"));
    }
    match old {
        true => stage.persist(&path).map_err(|e| e.error)?,
        false => fsops::persist_new(stage, &path)?,
    }
    // the copy for reading shows the old state
    pack::forget(arc);
    Ok(())
}

/// The names in an archive, and whether each is a folder; folders that only show in the names of their files too.
pub fn names(arc: &Path, conf: &Conf, stop: &AtomicBool, note: &Mutex<String>) -> io::Result<HashMap<String, bool>> {
    pack::prepare(arc, conf, stop, note)?;
    let mut all = HashMap::new();
    for (name, dir) in fsops::zip_names(arc)? {
        let Some(name) = clean_name(&name) else { continue };
        let ups = name.match_indices('/').map(|(i, _)| (name[..i].to_string(), true));
        all.extend(ups);
        all.insert(name, dir);
    }
    Ok(all)
}

/// The numbers of one run, for the writers of the formats.
struct Work<'a> {
    arc: &'a Path,
    path: &'a Path,
    old: bool,
    conf: &'a Conf,
    plan: &'a Plan<'a>,
    how: &'a ZipOpt,
    stop: &'a AtomicBool,
    note: &'a Mutex<String>,
}

/// Reads on behind the end of a TAR file: what follows it would be lost.
fn tar_end(r: &mut dyn Read) -> io::Result<()> {
    let mut rest = Rest(false);
    io::copy(r, &mut rest)?;
    match rest.0 {
        true => Err(cannot("TAR: more data follows its end")),
        false => Ok(()),
    }
}

/// Writes the headers that waited for their entry, without what a new name of it (or of its link) replaces.
fn tar_waiting(w: &mut dyn Write, wait: &[([u8; 512], Vec<u8>)], renamed: bool, relinked: bool) -> io::Result<()> {
    for (head, body) in wait {
        let body = match head[156] {
            b'L' if renamed => continue,
            b'K' if relinked => continue,
            b'x' if renamed || relinked => {
                let keep = |k: &[u8]| !(renamed && k == b"path" || relinked && k == b"linkpath");
                pack::pax(body).into_iter().filter(|f| keep(f.0)).flat_map(|(k, v)| pax_line(k, v)).collect()
            }
            _ => body.clone(),
        };
        if !body.is_empty() {
            let mut head = *head;
            put_num(&mut head, 124..136, body.len() as u64);
            w.write_all(&head)?;
            w.write_all(&body)?;
            w.write_all(&vec![0u8; (512 - body.len() % 512) % 512])?;
        }
    }
    Ok(())
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

impl Work<'_> {
    fn level(&self) -> u8 {
        self.how.level.unwrap_or(6).clamp(0, 9) as u8
    }

    /// Gives the new file the rights of the old one and, where asked, the time of its newest file.
    fn dress(&self, kind: Kind, stage: &Path, md: Option<fs::Metadata>) -> io::Result<()> {
        if let Some(md) = &md {
            let _ = fs::set_permissions(stage, md.permissions());
            #[cfg(windows)]
            {
                let _ = crate::sys::copy_acl(self.path, stage);
                // an encrypted archive (EFS) never becomes an open one
                if std::os::windows::fs::MetadataExt::file_attributes(md) & 0x4000 != 0 {
                    crate::sys::ntfs_flag(stage, 1, true)?;
                }
            }
        }
        if self.how.newest {
            if let Some(t) = self.newest(kind, stage) {
                let _ = fsops::set_mtime(stage, t);
            }
        }
        Ok(())
    }

    /// The old archive for reading: it shows how far the run is, and "cancel" takes hold within big entries too.
    fn watch<R: Read>(&self, r: R) -> Watch<'_, R> {
        let name = self.arc.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let len = fs::metadata(self.path).map_or(0, |m| m.len()).max(1);
        Watch { r: Halt(r, self.stop), note: self.note, name, len, seen: 0, shown: None }
    }

    /// The time for the archive when it goes by its newest file.
    fn newest(&self, kind: Kind, zip: &Path) -> Option<SystemTime> {
        match kind {
            Kind::Zip => fsops::zip_newest(zip),
            // ponytail: for the other formats the files just packed count, not those in it already
            _ => self.plan.add.iter().filter(|a| !a.2).filter_map(|a| fs::metadata(&a.0).ok()?.modified().ok()).max(),
        }
    }

    // ----- ZIP -----

    fn zip(&self, file: fs::File) -> io::Result<()> {
        let mut w = zip::ZipWriter::new(BufWriter::new(file));
        let mut how = self.how.clone();
        if self.old {
            self.zip_old(&mut w, &mut how)?;
        }
        for d in &self.plan.dirs {
            fsops::zip_dir(&mut w, d, None, &how)?;
        }
        for (path, name, is_dir) in &self.plan.add {
            pack::stopped(self.stop)?;
            crate::extra::say(self.note, path.display());
            match is_dir {
                true => fsops::zip_dir(&mut w, name, Some(path), &how)?,
                false => fsops::zip_put(&mut w, path, name, &how, self.stop)?,
            }
        }
        w.finish().map_err(oe)?.flush()
    }

    /// The entries of the old ZIP file that stay, packed as they are.
    fn zip_old(&self, w: &mut zip::ZipWriter<BufWriter<fs::File>>, how: &mut ZipOpt) -> io::Result<()> {
        let file = self.watch(fs::File::open(self.path)?);
        let mut ar = zip::ZipArchive::new(BufReader::new(file)).map_err(oe)?;
        w.set_raw_comment(ar.comment().into()).map_err(oe)?;
        let cp = fsops::zip_cp(self.arc);
        let mut locked = false;
        for i in 0..ar.len() {
            pack::stopped(self.stop)?;
            let f = ar.by_index_raw(i).map_err(oe)?;
            locked |= f.encrypted();
            let name = fsops::zname(&f.entry(), cp).ok_or_else(|| bad("ZIP"))?;
            let dir = if f.is_dir() { "/" } else { "" };
            match self.plan.fate(&clean_name(&name).unwrap_or(name)) {
                Fate::Keep => w.raw_copy_file(f).map_err(oe)?,
                Fate::Drop => {}
                Fate::Name(n) => w.raw_copy_file_rename(f, format!("{n}{dir}")).map_err(oe)?,
            }
        }
        // new files in a locked archive are locked too
        if locked && how.pass.is_empty() {
            how.pass = pack::pass(self.arc).ok_or_else(pack::need_pass)?;
        }
        Ok(())
    }

    // ----- one packed file -----

    fn single(&self, kind: Kind, file: fs::File) -> io::Result<()> {
        let c = self.plan.c;
        let plain = c.remove.is_empty() && c.rename.is_empty() && c.dirs.is_empty();
        let [(path, name, false)] = &self.plan.add[..] else {
            return Err(oe("this format holds exactly one file"));
        };
        if !plain {
            return Err(oe("this format holds exactly one file"));
        }
        let mut r = Halt(fs::File::open(path)?, self.stop);
        let file = BufWriter::new(file);
        if kind != Kind::Gz {
            return arcfmt::write_stream(kind, file, self.level(), &mut |w| io::copy(&mut r, w).map(drop));
        }
        // a GZ file keeps the name and the time of its file
        let secs = fs::metadata(path)?.modified()?.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let inner = name.rsplit('/').next().unwrap_or(name);
        let level = flate2::Compression::new(self.level() as u32);
        let mut w = flate2::GzBuilder::new().filename(inner.as_bytes()).mtime(secs as u32).write(file, level);
        io::copy(&mut r, &mut w)?;
        w.finish()?.flush()
    }

    // ----- TAR -----

    fn tar(&self, kind: Kind, file: fs::File) -> io::Result<()> {
        arcfmt::write_stream(kind, BufWriter::new(file), self.level(), &mut |w| {
            if self.old {
                let file = BufReader::new(self.watch(fs::File::open(self.path)?));
                self.tar_old(&mut arcfmt::decoder(kind, file)?, w)?;
            }
            for d in &self.plan.dirs {
                pack::tar_dir(w, d, now(), 0o755, self.conf.gnu_tar)?;
            }
            pack::tar_write(w, &self.plan.add, self.conf.gnu_tar, self.stop, self.note)?;
            w.write_all(&[0u8; 1024])
        })
    }

    /// The entries of the old TAR file, block by block: owners, times and all else in the headers stay.
    fn tar_old(&self, r: &mut dyn Read, w: &mut dyn Write) -> io::Result<()> {
        let mut h = [0u8; 512];
        // the entries that speak about the next one wait until it is clear whether that one stays
        let mut wait: Vec<([u8; 512], Vec<u8>)> = Vec::new();
        let mut long = pack::Long::default();
        while pack::fill(r, &mut h)? {
            if h.iter().all(|b| *b == 0) {
                return tar_end(r);
            }
            if !pack::is_tar(&h) {
                return Err(bad("TAR"));
            }
            let size = pack::tar_size(&h, &long);
            if matches!(h[156], b'L' | b'K' | b'x') {
                let body = pack::tar_body(r, size)?;
                long.take(h[156], &body);
                wait.push((h, body));
                continue;
            }
            self.tar_entry(r, w, &h, &wait, &long, size)?;
            if h[156] != b'g' {
                wait.clear();
                long = pack::Long::default();
            }
        }
        Ok(())
    }

    /// One entry of the old TAR file, its header `h` read already: left out, or copied.
    fn tar_entry(
        &self,
        r: &mut dyn Read,
        w: &mut dyn Write,
        h: &[u8; 512],
        wait: &[([u8; 512], Vec<u8>)],
        long: &pack::Long,
        size: u64,
    ) -> io::Result<()> {
        let pad = size.div_ceil(512) * 512;
        if h[156] == b'S' {
            return Err(cannot("TAR: a file with holes"));
        }
        let name = long.name.clone().unwrap_or_else(|| pack::tar_name(h));
        let fate = match h[156] {
            b'g' => Fate::Keep,
            _ => self.plan.fate(&clean_name(&name).unwrap_or(name)),
        };
        if fate == Fate::Drop {
            pack::tar_skip(r, size)?;
        } else {
            self.tar_head(w, h, if h[156] == b'g' { &[] } else { wait }, long, fate)?;
            if io::copy(&mut (&mut *r).take(pad), w)? != pad {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
        }
        Ok(())
    }

    /// The header of an entry that stays, with those in front of it; changed only where its name
    /// (or, for a hard link, the name of its file) is a new one.
    fn tar_head(
        &self,
        w: &mut dyn Write,
        h: &[u8; 512],
        wait: &[([u8; 512], Vec<u8>)],
        long: &pack::Long,
        fate: Fate,
    ) -> io::Result<()> {
        let link = self.new_link(h, long)?;
        let name = match fate {
            Fate::Name(n) => Some(if h[156] == b'5' { n + "/" } else { n }),
            _ => None,
        };
        if name.is_some() && long.sparse {
            return Err(cannot("TAR: a file with holes"));
        }
        let mut h = *h;
        tar_waiting(w, wait, name.is_some(), link.is_some())?;
        // the way of plain POSIX keeps folders in a field of its own
        if name.is_some() && &h[257..263] == b"ustar\0" {
            h[345..500].fill(0);
        }
        for (new, typ, at) in [(&link, b'K', 157..257), (&name, b'L', 0..100)] {
            let Some(new) = new else { continue };
            if new.len() > 100 {
                pack::tar_long(w, typ, new.as_bytes())?;
            }
            h[at.clone()].fill(0);
            let n = new.len().min(100);
            h[at.start..at.start + n].copy_from_slice(&new.as_bytes()[..n]);
        }
        let sum = pack::tar_sum(&h);
        h[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
        w.write_all(&h)
    }

    /// The new name of the file a hard link points to; none where it keeps its own, or for any other entry.
    fn new_link(&self, h: &[u8; 512], long: &pack::Long) -> io::Result<Option<String>> {
        if h[156] != b'1' {
            return Ok(None);
        }
        let of = long.link.clone().unwrap_or_else(|| pack::text(&h[157..257]));
        match self.plan.fate(&clean_name(&of).unwrap_or_default()) {
            Fate::Keep => Ok(None),
            Fate::Name(n) => Ok(Some(n)),
            Fate::Drop => Err(cannot(format!("TAR: {} is a hard link and needs {of}", pack::tar_name(h)))),
        }
    }

    // ----- 7z -----

    fn seven(&self, file: fs::File) -> io::Result<()> {
        let mut o =
            SevenOpt { how: self.conf.seven_how, level: self.level(), pass: &self.how.pass, hide: self.how.hide };
        let file = BufWriter::new(file);
        let mut w;
        if self.old {
            let pw = pack::pass(self.arc).unwrap_or_default();
            let mut r = self.watch(arcfmt::seven_open(self.path)?);
            let open = |r: &mut Watch<arcfmt::Behind>, pw: &str| {
                sevenz_rust2::Archive::read(r, &sevenz_rust2::Password::new(pw)).map_err(arcfmt::seven_err)
            };
            // an archive that does not open without its password hides its names
            let clear = open(&mut r, "");
            let hidden = clear.as_ref().is_err_and(pack::wants_pass);
            let ar = if hidden { open(&mut r, &pw)? } else { clear? };
            if hidden || (0..ar.files.len()).any(|i| ar.is_file_encrypted(i)) {
                if pw.is_empty() || !(o.pass.is_empty() || o.pass == pw) {
                    return Err(pack::need_pass());
                }
                (o.pass, o.hide) = (&pw, hidden);
            }
            w = arcfmt::seven_writer(file, &o)?;
            self.seven_old(&ar, &mut r, &mut w)?;
            return self.seven_new(w);
        }
        w = arcfmt::seven_writer(file, &o)?;
        self.seven_new(w)
    }

    fn seven_new<W: Write + Seek>(&self, mut w: sevenz_rust2::ArchiveWriter<W>) -> io::Result<()> {
        let t = sevenz_rust2::NtTime::try_from(SystemTime::now()).ok();
        for d in &self.plan.dirs {
            let e = sevenz_rust2::ArchiveEntry {
                has_last_modified_date: t.is_some(),
                last_modified_date: t.unwrap_or_default(),
                ..sevenz_rust2::ArchiveEntry::new_directory(d)
            };
            w.push_archive_entry(e, None::<&[u8]>).map_err(arcfmt::seven_err)?;
        }
        let all: io::Result<Vec<_>> = self.plan.add.iter().map(|a| arcfmt::seven_item(&a.0, &a.1)).collect();
        arcfmt::seven_push(&mut w, all?, self.stop, self.note)?;
        w.finish()?.flush()
    }

    /// The entries of the old 7z file. A block none of whose files goes is copied as it is; of the
    /// others the files that stay are packed anew.
    fn seven_old<W: Write + Seek>(
        &self,
        ar: &sevenz_rust2::Archive,
        r: &mut Watch<arcfmt::Behind>,
        w: &mut sevenz_rust2::ArchiveWriter<W>,
    ) -> io::Result<()> {
        let fate = |name: &str| self.plan.fate(&clean_name(name).unwrap_or_default());
        let named = |e: &sevenz_rust2::ArchiveEntry| match fate(&e.name) {
            Fate::Name(n) => n,
            _ => e.name.clone(),
        };
        let mut again = Vec::new();
        for b in 0..ar.blocks.len() {
            pack::stopped(self.stop)?;
            let inside = |i: &usize| ar.files[*i].has_stream && ar.stream_map.file_block_index[*i] == Some(b);
            let all: Vec<usize> = (0..ar.files.len()).filter(inside).collect();
            let stay: Vec<usize> = all.iter().copied().filter(|i| fate(&ar.files[*i].name) != Fate::Drop).collect();
            if stay.len() == all.len() {
                match w.push_raw_block(ar, b, r, named) {
                    Ok(_) => continue,
                    // half of the block may be written: nothing can follow it
                    Err(sevenz_rust2::Error::Io(e, _)) => return Err(e),
                    // a block without all its check sums
                    Err(_) => {}
                }
            }
            again.extend(stay);
        }
        for e in ar.files.iter().filter(|e| !e.has_stream && fate(&e.name) != Fate::Drop) {
            let e = sevenz_rust2::ArchiveEntry { name: named(e), ..e.clone() };
            w.push_archive_entry(e, None::<&[u8]>).map_err(arcfmt::seven_err)?;
        }
        if again.is_empty() {
            return Ok(());
        }
        let copy = pack::prepare(self.arc, self.conf, self.stop, self.note)?;
        let places = fsops::zip_places(&copy)?;
        let mut all = Vec::new();
        for e in again.iter().map(|i| &ar.files[*i]) {
            let (at, len) = clean_name(&e.name).and_then(|n| places.get(&n).copied()).ok_or_else(|| bad("7z"))?;
            let new = sevenz_rust2::ArchiveEntry { name: named(e), size: len, ..e.clone() };
            all.push((new, From7::Part(copy.clone(), at, len)));
        }
        arcfmt::seven_push(w, all, self.stop, self.note)
    }
}

/// Reads the old archive and says how much of it is through.
struct Watch<'a, R> {
    r: Halt<'a, R>,
    note: &'a Mutex<String>,
    name: String,
    len: u64,
    seen: u64,
    shown: Option<u64>,
}

impl<R: Read> Read for Watch<'_, R> {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        let n = self.r.read(b)?;
        self.seen += n as u64;
        // what is read twice (the list of names) is little: at the end it is cut off
        let now = (self.seen * 100 / self.len).min(100);
        if self.shown != Some(now) {
            self.shown = Some(now);
            crate::extra::say(self.note, format!("{} %   {}", now, self.name));
        }
        Ok(n)
    }
}

impl<R: Seek> Seek for Watch<'_, R> {
    fn seek(&mut self, to: io::SeekFrom) -> io::Result<u64> {
        self.r.0.seek(to)
    }
}

/// Takes bytes and remembers whether one of them was not zero.
struct Rest(bool);

impl Write for Rest {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        self.0 |= b.iter().any(|c| *c != 0);
        Ok(b.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Puts an octal number into a header block and sets its check sum right.
fn put_num(h: &mut [u8; 512], at: std::ops::Range<usize>, n: u64) {
    h[at.clone()].copy_from_slice(format!("{n:0w$o}\0", w = at.len() - 1).as_bytes());
    let sum = pack::tar_sum(h);
    h[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
}

/// A line of a PAX header; its length counts its own digits too.
fn pax_line(k: &[u8], v: &[u8]) -> Vec<u8> {
    let rest = k.len() + v.len() + 3;
    let len = (1..20).map(|d| rest + d).find(|n| n.to_string().len() + rest == *n).unwrap_or(rest);
    [len.to_string().as_bytes(), b" ", k, b"=", v, b"\n"].concat()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    struct Try {
        d: tempfile::TempDir,
        conf: Conf,
    }

    impl Try {
        fn new() -> Try {
            let d = tempfile::tempdir().unwrap();
            let conf = Conf { temp: Some(d.path().join("tmp")), rig: true, ..Default::default() };
            for (name, text) in [("one.txt", "one"), ("two.txt", "two"), ("sub/in.txt", "inner"), ("more.txt", "more")]
            {
                fs::create_dir_all(d.path().join(name).parent().unwrap()).unwrap();
                fs::write(d.path().join(name), text).unwrap();
            }
            Try { d, conf }
        }

        fn p(&self, name: &str) -> PathBuf {
            self.d.path().join(name)
        }

        fn add(&self, names: &[&str]) -> Vec<(PathBuf, String, bool)> {
            pack::items(&names.iter().map(|n| self.p(n)).collect::<Vec<_>>(), true, true, false, false).unwrap()
        }

        fn go(&self, arc: &Path, kind: Kind, c: &Change, how: &ZipOpt) -> io::Result<()> {
            change((arc, kind), &self.conf, c, how, &AtomicBool::new(false), &Mutex::new(String::new()))
        }

        fn list_names(&self, arc: &Path) -> Vec<String> {
            let mut v: Vec<String> =
                names(arc, &self.conf, &AtomicBool::new(false), &Mutex::default()).unwrap().into_keys().collect();
            v.sort();
            v
        }

        /// Names and texts in the archive, folders with "/".
        fn list(&self, arc: &Path) -> Vec<String> {
            let zip = pack::prepare(arc, &self.conf, &AtomicBool::new(false), &Mutex::new(String::new())).unwrap();
            let mut ar = zip::ZipArchive::new(fs::File::open(zip).unwrap()).unwrap();
            let mut all: Vec<String> = (0..ar.len())
                .map(|i| {
                    let mut f = match pack::pass(arc) {
                        Some(pw) => ar.by_index_decrypt(i, pw.as_bytes()).unwrap(),
                        None => ar.by_index(i).unwrap(),
                    };
                    let mut text = String::new();
                    f.read_to_string(&mut text).unwrap();
                    match f.is_dir() {
                        true => f.name().unwrap().to_string(),
                        false => format!("{}={text}", f.name().unwrap()),
                    }
                })
                .collect();
            all.sort();
            all
        }
    }

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    /// Work behind the panels and in front of them can meet at one archive: nobody's files get lost.
    #[test]
    fn changes_at_once_come_one_after_the_other() {
        let t = Try::new();
        let arc = t.p("x.zip");
        let all = ["one.txt", "two.txt", "more.txt", "sub/in.txt"];
        std::thread::scope(|s| {
            for name in all {
                let (t, arc) = (&t, &arc);
                s.spawn(move || {
                    let add = vec![(t.p(name), name.to_string(), false)];
                    t.go(arc, Kind::Zip, &Change { add, ..Default::default() }, &ZipOpt::default()).unwrap();
                });
            }
        });
        assert_eq!(t.list_names(&arc), ["more.txt", "one.txt", "sub", "sub/in.txt", "two.txt"]);
    }

    #[test]
    fn archives_of_every_own_format_are_changed() {
        let t = Try::new();
        for (kind, name) in [
            (Kind::Zip, "x.zip"),
            (Kind::Tar, "x.tar"),
            (Kind::Tgz, "x.tgz"),
            (Kind::TarXz, "x.tar.xz"),
            (Kind::TarBz2, "x.tar.bz2"),
            (Kind::TarZst, "x.tar.zst"),
            (Kind::Seven, "x.7z"),
        ] {
            let (arc, how) = (t.p(name), ZipOpt::default());
            let go = |c: Change| t.go(&arc, kind, &c, &how);
            fs::write(t.p("one.txt"), "one").unwrap();
            go(Change { add: t.add(&["one.txt", "two.txt", "sub"]), ..Default::default() }).unwrap();
            assert_eq!(t.list(&arc), ["one.txt=one", "sub/", "sub/in.txt=inner", "two.txt=two"], "{name}");

            // a name that is there: nothing happens before the answer
            fs::write(t.p("one.txt"), "ONE").unwrap();
            let add = t.add(&["one.txt", "more.txt"]);
            let e = go(Change { add: add.clone(), ..Default::default() }).unwrap_err();
            assert_eq!((e.kind(), e.to_string()), (io::ErrorKind::AlreadyExists, "one.txt".to_string()), "{name}");
            assert_eq!(t.list(&arc).len(), 4);
            go(Change { add: add.clone(), clash: Clash::Skip, ..Default::default() }).unwrap();
            assert_eq!(t.list(&arc)[..2], ["more.txt=more", "one.txt=one"], "{name}");
            go(Change { add, clash: Clash::Replace, ..Default::default() }).unwrap();
            assert_eq!(t.list(&arc)[..2], ["more.txt=more", "one.txt=ONE"], "{name}");

            // renaming a folder takes along what it holds; an existing name is refused
            go(Change { rename: vec![("sub".into(), "new".into())], dirs: s(&["empty"]), ..Default::default() })
                .unwrap();
            assert_eq!(
                t.list(&arc),
                ["empty/", "more.txt=more", "new/", "new/in.txt=inner", "one.txt=ONE", "two.txt=two"],
                "{name}"
            );
            let e = go(Change { rename: vec![("one.txt".into(), "two.txt".into())], ..Default::default() });
            assert_eq!(e.unwrap_err().kind(), io::ErrorKind::AlreadyExists, "{name}");
            go(Change { remove: s(&["new", "more.txt", "empty", "two.txt"]), ..Default::default() }).unwrap();
            assert_eq!(t.list(&arc), ["one.txt=ONE"], "{name}");

            // a run that fails or is stopped leaves the archive as it was, and nothing beside it
            let before = fs::read(&arc).unwrap();
            go(Change { add: vec![(t.p("missing"), "m".into(), false)], ..Default::default() }).unwrap_err();
            let c = Change { add: t.add(&["two.txt"]), ..Default::default() };
            let stop = AtomicBool::new(true);
            change((&arc, kind), &t.conf, &c, &how, &stop, &Mutex::new(String::new())).unwrap_err();
            assert!(fs::read(&arc).unwrap() == before, "{name}");
            let rest = fs::read_dir(t.d.path()).unwrap().flatten();
            assert_eq!(rest.filter(|e| e.file_name().to_string_lossy().starts_with(".twin")).count(), 0);
        }
        fs::write(t.p("not.zip"), "no archive").unwrap();
        t.go(&t.p("not.zip"), Kind::Zip, &Change::default(), &ZipOpt::default()).unwrap_err();
        assert_eq!(fs::read(t.p("not.zip")).unwrap(), b"no archive");
    }

    /// A big archive: it shows how far it is, a cancel in the midst of its one big entry ends it, and so does a
    /// disk that becomes full. The old archive stays each time, with nothing beside it.
    #[test]
    fn a_long_change_shows_its_way_and_ends_without_harm() {
        let t = Try::new();
        // no two places alike, so that no format makes it small
        let mut x = 1u32;
        let noise = |_| {
            x = x.wrapping_mul(1664525).wrapping_add(1013904223);
            (x >> 24) as u8
        };
        let big: Vec<u8> = (0..6 << 20).map(noise).collect();
        fs::write(t.p("big.bin"), &big).unwrap();
        for (kind, name) in [(Kind::Zip, "b.zip"), (Kind::Tgz, "b.tgz"), (Kind::Seven, "b.7z")] {
            let arc = t.p(name);
            let how = ZipOpt { level: Some(1), ..Default::default() };
            t.go(&arc, kind, &Change { add: t.add(&["big.bin"]), ..Default::default() }, &how).unwrap();
            let before = fs::read(&arc).unwrap();
            let c = Change { add: t.add(&["one.txt"]), ..Default::default() };
            // the list of names is made first, and once
            names(&arc, &t.conf, &AtomicBool::new(false), &Mutex::default()).unwrap();
            // on a busy computer the change can be over before the other thread looks: then once more
            let run = || {
                let (stop, note, seen) = (AtomicBool::new(false), Mutex::new(String::new()), Mutex::new(false));
                let got = std::thread::scope(|s| {
                    s.spawn(|| {
                        let on_its_way = |n: &String| {
                            n.split_once(" %").is_some_and(|(p, _)| p.parse::<u64>().is_ok_and(|p| p < 100))
                        };
                        while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                            let Some(n) = Some(note.lock().unwrap().clone()).filter(on_its_way) else { continue };
                            *seen.lock().unwrap() = n.contains(name);
                            stop.store(true, std::sync::atomic::Ordering::Relaxed);
                        }
                    });
                    let got = change((&arc, kind), &t.conf, &c, &how, &stop, &note);
                    stop.store(true, std::sync::atomic::Ordering::Relaxed);
                    got
                });
                if got.is_ok() {
                    fs::write(&arc, &before).unwrap();
                }
                got.is_err() && seen.into_inner().unwrap()
            };
            assert!((0..20).any(|_| run()), "{name}");
            assert!(fs::read(&arc).unwrap() == before, "{name}");
            t.go(&arc, kind, &c, &how).unwrap();
            assert_eq!(t.list_names(&arc), ["big.bin", "one.txt"], "{name}");
        }
        let rest = fs::read_dir(t.d.path()).unwrap().flatten();
        assert_eq!(rest.filter(|e| e.file_name().to_string_lossy().starts_with(".twin")).count(), 0);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_full_disk_leaves_the_old_archive() {
        let _one = crate::e2e::SHM.lock().unwrap_or_else(|e| e.into_inner());
        let shm = Path::new("/dev/shm");
        let room = fsops::vol_info(shm).1;
        if room == 0 || room > 256 << 20 {
            return;
        }
        let (t, at) = (Try::new(), tempfile::tempdir_in(shm).unwrap());
        fs::write(t.p("big.bin"), vec![7; room as usize + (1 << 20)]).unwrap();
        for (kind, name) in [(Kind::Zip, "f.zip"), (Kind::Tar, "f.tar"), (Kind::Seven, "f.7z")] {
            let arc = at.path().join(name);
            let how = ZipOpt { level: Some(0), ..Default::default() };
            t.go(&arc, kind, &Change { add: t.add(&["one.txt"]), ..Default::default() }, &how).unwrap();
            let before = fs::read(&arc).unwrap();
            t.go(&arc, kind, &Change { add: t.add(&["big.bin"]), ..Default::default() }, &how).unwrap_err();
            assert!(fs::read(&arc).unwrap() == before, "{name}");
            assert_eq!(fs::read_dir(at.path()).unwrap().count(), 1, "{name}");
            fs::remove_file(&arc).unwrap();
        }
    }

    #[test]
    fn one_file_formats_ask_before_they_replace() {
        let t = Try::new();
        for (kind, name) in [(Kind::Gz, "one.gz"), (Kind::Xz, "one.xz"), (Kind::Bz2, "one.bz2"), (Kind::Zst, "one.zst")]
        {
            let arc = t.p(name);
            let go = |n: &str, clash| {
                t.go(&arc, kind, &Change { add: t.add(&[n]), clash, ..Default::default() }, &ZipOpt::default())
            };
            go("one.txt", Clash::Ask).unwrap();
            assert_eq!(t.list(&arc), ["one=one"]);
            assert_eq!(go("two.txt", Clash::Ask).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
            go("two.txt", Clash::Skip).unwrap();
            assert_eq!(t.list(&arc), ["one=one"]);
            go("two.txt", Clash::Replace).unwrap();
            assert_eq!(t.list(&arc), ["one=two"]);
        }
    }

    #[test]
    fn passwords_and_comments_stay() {
        let t = Try::new();
        for (kind, name) in [(Kind::Zip, "p.zip"), (Kind::Seven, "p.7z"), (Kind::Seven, "h.7z")] {
            let arc = t.p(name);
            let lock = ZipOpt { pass: "geheim".into(), hide: name == "h.7z", ..Default::default() };
            t.go(&arc, kind, &Change { add: t.add(&["one.txt"]), ..Default::default() }, &lock).unwrap();
            let more = Change { add: t.add(&["two.txt"]), ..Default::default() };
            // without the password nothing goes in, with it the new file is locked as well
            assert!(pack::wants_pass(&t.go(&arc, kind, &more, &ZipOpt::default()).unwrap_err()), "{name}");
            pack::pass_set(&arc, "geheim");
            t.go(&arc, kind, &more, &ZipOpt::default()).unwrap();
            assert_eq!(t.list(&arc), ["one.txt=one", "two.txt=two"], "{name}");
            pack::pass_set(&arc, "");
            pack::forget(&arc);
            let raw = fs::read(&arc).unwrap();
            if kind == Kind::Zip {
                let mut ar = zip::ZipArchive::new(io::Cursor::new(raw)).unwrap();
                assert!((0..2).all(|i| ar.by_index_raw(i).unwrap().encrypted()));
            } else {
                let open = sevenz_rust2::Archive::read(&mut io::Cursor::new(raw), &sevenz_rust2::Password::empty());
                match open {
                    Ok(a) => assert!(name == "p.7z" && (0..2).all(|i| a.is_file_encrypted(i))),
                    Err(e) => assert!(name == "h.7z" && pack::wants_pass(&arcfmt::seven_err(e))),
                }
            }
        }
        // the comment of a ZIP file, and the way its other files are packed
        let arc = t.p("c.zip");
        let mut w = zip::ZipWriter::new(fs::File::create(&arc).unwrap());
        w.set_comment("a note").unwrap();
        w.start_file("old.txt", zip::write::SimpleFileOptions::default()).unwrap();
        w.write_all(b"old").unwrap();
        w.finish().unwrap();
        t.go(&arc, Kind::Zip, &Change { add: t.add(&["one.txt"]), ..Default::default() }, &ZipOpt::default()).unwrap();
        assert_eq!(zip::ZipArchive::new(fs::File::open(&arc).unwrap()).unwrap().comment(), b"a note");
        // the archive can take the time of its newest file
        let old = UNIX_EPOCH + Duration::from_secs(1_000_000_000);
        fsops::set_mtime(&t.p("one.txt"), old).unwrap();
        let how = ZipOpt { newest: true, ..Default::default() };
        t.go(&t.p("t.zip"), Kind::Zip, &Change { add: t.add(&["one.txt"]), ..Default::default() }, &how).unwrap();
        assert_eq!(fs::metadata(t.p("t.zip")).unwrap().modified().unwrap(), old);
    }

    #[test]
    fn tar_headers_stay_and_long_names_work() {
        let t = Try::new();
        let arc = t.p("l.tar");
        let long = "n".repeat(130);
        fs::write(t.p(&long), "long").unwrap();
        t.go(&arc, Kind::Tar, &Change { add: t.add(&["one.txt", &long]), ..Default::default() }, &ZipOpt::default())
            .unwrap();
        // the owner in a header of the old file is still there after a rename to a long name and back
        let mut raw = fs::read(&arc).unwrap();
        raw[265..270].copy_from_slice(b"milan");
        let mut h: [u8; 512] = raw[..512].try_into().unwrap();
        put_num(&mut h, 108..116, 1234);
        raw[..512].copy_from_slice(&h);
        fs::write(&arc, raw).unwrap();
        let far = format!("dir/{}", "x".repeat(200));
        for (a, b) in [("one.txt", far.as_str()), (&far, "back.txt"), (&long, "short.txt")] {
            t.go(
                &arc,
                Kind::Tar,
                &Change { rename: vec![(a.into(), b.into())], ..Default::default() },
                &ZipOpt::default(),
            )
            .unwrap();
        }
        assert_eq!(t.list(&arc), ["back.txt=one", "short.txt=long"]);
        let raw = fs::read(&arc).unwrap();
        assert!(&raw[265..270] == b"milan" && pack::tar_num(&raw[108..116]) == 1234);

        // a PAX name and a hard link: the link follows its file, and keeps it from being deleted alone
        let mut t2 = Vec::new();
        let head = |name: &str, typ: u8, size: usize, link: &str| {
            let mut h = [0u8; 512];
            h[..name.len()].copy_from_slice(name.as_bytes());
            h[156] = typ;
            h[257..265].copy_from_slice(b"ustar\x0000");
            h[157..157 + link.len()].copy_from_slice(link.as_bytes());
            put_num(&mut h, 124..136, size as u64);
            h
        };
        let block = |v: &[u8]| [v, &vec![0u8; v.len().next_multiple_of(512) - v.len()]].concat();
        let pax = [pax_line(b"path", "grün.txt".as_bytes()), pax_line(b"comment", b"kept")].concat();
        t2.extend([&head("pax", b'x', pax.len(), "")[..], &block(&pax)].concat());
        t2.extend([&head("plain", b'0', 4, "")[..], &block(b"data")].concat());
        t2.extend(head("twin", b'1', 0, "grün.txt"));
        t2.extend([0u8; 1024]);
        let arc = t.p("pax.tar");
        fs::write(&arc, t2).unwrap();
        assert_eq!(t.list(&arc), ["grün.txt=data", "twin=data"]);
        let c = |remove: &[&str], rename: &[(&str, &str)]| Change {
            remove: s(remove),
            rename: rename.iter().map(|r| (r.0.into(), r.1.into())).collect(),
            ..Default::default()
        };
        let e = t.go(&arc, Kind::Tar, &c(&["grün.txt"], &[]), &ZipOpt::default()).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::Unsupported);
        t.go(&arc, Kind::Tar, &c(&[], &[("grün.txt", "neu.txt")]), &ZipOpt::default()).unwrap();
        assert_eq!(t.list(&arc), ["neu.txt=data", "twin=data"]);
        assert!(fs::read(&arc).unwrap().windows(12).any(|w| w == b"comment=kept"));
        t.go(&arc, Kind::Tar, &c(&["neu.txt", "twin"], &[]), &ZipOpt::default()).unwrap();
        assert!(t.list(&arc).is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn links_and_rights_go_in_and_come_out() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let t = Try::new();
        let mode = |p: &Path, m| fs::set_permissions(p, fs::Permissions::from_mode(m)).unwrap();
        mode(&t.p("one.txt"), 0o750);
        symlink("one.txt", t.p("good")).unwrap();
        symlink("/etc/passwd", t.p("out")).unwrap();
        for (kind, name) in [(Kind::Zip, "l.zip"), (Kind::Tgz, "l.tgz"), (Kind::Seven, "l.7z")] {
            let arc = t.p(name);
            t.go(
                &arc,
                kind,
                &Change { add: t.add(&["one.txt", "good", "out"]), ..Default::default() },
                &ZipOpt::default(),
            )
            .unwrap();
            mode(&arc, 0o600);
            t.go(&arc, kind, &Change { dirs: s(&["d"]), ..Default::default() }, &ZipOpt::default()).unwrap();
            assert_eq!(fs::metadata(&arc).unwrap().permissions().mode() & 0o777, 0o600);
            pack::prepare(&arc, &t.conf, &AtomicBool::new(false), &Mutex::new(String::new())).unwrap();
            let to = t.p(&format!("{name}.d"));
            let mut j = fsops::Job::unpack("u", &arc, "", None, &to).unwrap();
            while !j.step(Duration::from_millis(50)) {}
            // the link out of the folder is not made, and said so
            assert_eq!(j.errors.len(), 1, "{name}: {:?}", j.errors);
            assert_eq!(fs::read_link(to.join("good")).unwrap(), Path::new("one.txt"), "{name}");
            assert!(fs::symlink_metadata(to.join("out")).is_err());
            assert_eq!(
                fs::metadata(to.join("one.txt")).unwrap().permissions().mode() & 0o777 & !0o022,
                0o750,
                "{name}"
            );
        }
    }
}
