//! Copying, moving and deleting beside the window: neither a big file nor a huge tree nor a slow drive stops it.
//! The job (`fsops::Job`) decides and asks; what takes time runs here, one piece at a time, in a thread.
#[cfg(windows)]
use super::wide_path;
use super::{
    copy_link, count_until, dir_mode, free_name, get_attrs, mech, oe, over, persist, persist_new, question, same_dev,
    set_attrs, set_mtime, special, through_link, vol_info, Over, Unpack, LINKED,
};
use super::{
    fs, io, AtomicBool, Duration, HashSet, Instant, JobConf, OsString, Path, PathBuf, Plan, Read, SystemTime, Task,
    Write,
};
#[cfg(test)]
use super::{walk, Command, Job};
use crate::raw::Raw;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{mpsc, Arc, Mutex};

pub(super) const ITSELF: &str = "cannot be copied or moved into itself";
pub(super) const SAME: &str = "source and target are the same file";
const DIFFERS: &str = "the copy differs from the original";
const CHANGED: &str = "the original was changed while it was copied; it stays where it is";
const NOT_A_START: &str = "the existing file is not the beginning of the new one";
const FOLDER_THERE: &str = "a folder has this name already";
const STREAMS: &str = "copied, but the original stays: its extra data streams do not fit on the target drive";
const PIPE: &str = "a pipe, socket or device has no content to copy";
/// The bin of the system does not take it: a network drive, for example, has none.
pub(super) const NO_BIN: &str = "the recycle bin does not take it; Shift+F8 deletes it for good";
const STOPPED: &str = "cancelled";
/// This one is asked about, see `Job::bare`.
pub(crate) const BARE: &str = "the target cannot store the file encrypted";
const BARE_DIR: &str = "the original folder is encrypted, the new one is not: new files in it will not be encrypted";
/// Added to an existing target: the whole new file, or only what it has beyond the target.
pub const APPEND: u8 = 1;
pub const RESUME: u8 = 2;

/// What the program's own errors say in German. They stand at the end of a message, mostly behind a file's name;
/// the system's own messages come in the system's language.
const DE: &[(&str, &str)] = &[
    (ITSELF, "kann nicht in sich selbst kopiert oder bewegt werden"),
    (SAME, "Quelle und Ziel sind dieselbe Datei"),
    (DIFFERS, "die Kopie weicht vom Original ab"),
    (CHANGED, "das Original wurde während des Kopierens geändert; es bleibt, wo es ist"),
    (NOT_A_START, "die vorhandene Datei ist nicht der Anfang der neuen"),
    (FOLDER_THERE, "ein Ordner hat schon diesen Namen"),
    (STREAMS, "kopiert, aber das Original bleibt: Seine Zusatzdaten passen nicht auf das Ziellaufwerk"),
    (BARE, "das Ziel kann die Datei nicht verschlüsselt speichern"),
    (BARE_DIR, "der Ordner war verschlüsselt, der neue ist es nicht: Neue Dateien darin werden nicht verschlüsselt"),
    (NO_BIN, "der Papierkorb nimmt das nicht auf. Umschalt+F8 löscht es endgültig"),
    (PIPE, "eine Pipe, ein Socket oder Gerät hat keinen Inhalt zum Kopieren"),
    (STOPPED, "abgebrochen"),
    ("the work ended unexpectedly", "die Arbeit ist unerwartet abgebrochen"),
    (" already exists", " gibt es schon"),
    // splitting, joining, coding, check sums, comments
    ("file is larger than 256 MB", "die Datei ist größer als 256 MB"),
    ("part size must be greater than 0", "die Teile müssen größer als 0 sein"),
    ("source is not a file", "die Quelle ist keine Datei"),
    ("more than 999 parts", "das wären mehr als 999 Teile"),
    ("not a .001 or .crc file", "das ist keine Datei mit der Endung .001 oder .crc"),
    ("invalid file name in .crc file", "in der .crc-Datei steht ein ungültiger Dateiname"),
    ("first part (.001) not found", "der erste Teil (.001) fehlt"),
    ("joined size does not match the .crc file", "die Teile ergeben eine andere Größe, als in der .crc-Datei steht"),
    ("joined CRC32 does not match the .crc file", "die Teile passen nicht zur Prüfsumme in der .crc-Datei"),
    ("nothing to decode", "in der Datei ist nichts zum Dekodieren"),
    ("Checksum output is also an input file", "die Prüfsummendatei gehört selbst zu den geprüften Dateien"),
    (crate::tools::TOO_MANY, "zu viele Dateien, höchstens 200000 lassen sich vergleichen"),
    ("path has no file name", "der Pfad enthält keinen Dateinamen"),
    ("not a checksum file", "das ist keine Datei mit Prüfsummen"),
    ("invalid file name for a comment", "eine Datei mit diesem Namen kann keinen Kommentar haben"),
    // archives
    ("damaged archive", "das Archiv ist beschädigt"),
    ("not an archive", "das ist kein Archiv"),
    ("a part is missing or damaged", "ein Teil fehlt oder ist beschädigt"),
    ("not found in archive", "die Datei ist nicht im Archiv"),
    ("archive not open", "das Archiv ist nicht offen"),
    ("a link of the archive is in the way", "ein Link aus dem Archiv ist im Weg"),
    ("the size is not the one the archive says", "die Größe ist anders, als im Archiv steht"),
    (
        "the link points outside the folder it is unpacked to, left out",
        "der Link zeigt aus dem Zielordner hinaus und wurde ausgelassen",
    ),
    ("CRC error", "die Prüfsumme stimmt nicht, das Archiv ist beschädigt"),
    ("password needed", "dafür wird das Passwort gebraucht"),
    ("scrambled with a password", "mit einem Passwort verschlüsselt"),
    ("an archive in several parts", "ein Archiv aus mehreren Teilen"),
    ("a file with holes", "eine Datei mit Lücken"),
    (
        "the archive uses something this program cannot read",
        "das Archiv benutzt etwas, das dieses Programm nicht lesen kann",
    ),
    ("the archive needs too much memory", "das Archiv braucht zu viel Arbeitsspeicher"),
    ("this archive can only be read", "dieses Archiv lässt sich nur lesen"),
    ("this format can only be read", "dieses Format lässt sich nur lesen"),
    ("the archive is read-only", "das Archiv ist schreibgeschützt"),
    (
        "the archive was changed by another program meanwhile; nothing was written",
        "ein anderes Programm hat das Archiv inzwischen geändert; es wurde nichts geschrieben",
    ),
    ("this format holds exactly one file", "dieses Format fasst genau eine Datei"),
    ("two files would have this name", "zwei Dateien hätten diesen Namen"),
    ("a file and a folder cannot have the same name", "eine Datei und ein Ordner können nicht gleich heißen"),
    ("the link target is too long for this kind of TAR file", "das Ziel des Links ist zu lang für diese Art TAR-Datei"),
    ("the name is too long for this kind of TAR file", "der Name ist zu lang für diese Art TAR-Datei"),
    ("the file changed while it was read", "die Datei wurde während des Lesens geändert"),
    // servers
    ("FTP: not connected", "FTP: nicht verbunden"),
    ("FTPS: unexpected data after upload", "FTPS: Der Server hat nach dem Hochladen unerwartete Daten geschickt"),
    ("FTP connection closed", "die FTP-Verbindung wurde getrennt"),
    (
        "FTP: the server did not come for the data (PORT mode); the passive mode may help",
        "FTP: Der Server hat die Datenverbindung nicht aufgebaut (Port-Modus). Der Passivmodus hilft vielleicht",
    ),
    ("the firewall server gave no answer", "der Firewall-Server antwortet nicht"),
    ("host has no address", "zu diesem Servernamen gibt es keine Adresse"),
    ("the user name or the password was refused", "Benutzername oder Passwort wurde abgelehnt"),
    ("the name or the password is too long", "Name oder Passwort ist zu lang"),
    ("the server takes no login method of ours", "der Server verlangt eine Anmeldung, die das Programm nicht kennt"),
    ("Unlock phrase required", "zuerst müssen die Passwörter entsperrt werden"),
    // the rest
    (": read-only", ": schreibgeschützt"),
    ("not available on this system", "auf diesem System nicht möglich"),
    ("No settings directory", "der Ordner für die Einstellungen ist nicht zu finden"),
    ("nothing to show", "nichts anzuzeigen"),
    ("the clipboard stays with another program", "ein anderes Programm gibt die Zwischenablage nicht frei"),
];

/// Those that go on behind these words, with a number, a name or what the server said.
const DE_ON: [(&str, &str); 7] = [
    ("unexpected reply: ", "unerwartete Antwort des Servers: "),
    ("the server refused the connection (code ", "der Server hat die Verbindung abgelehnt (Code "),
    ("firewall server: ", "Firewall-Server: "),
    ("the name exists: ", "den Namen gibt es schon: "),
    ("unknown compression method: ", "unbekanntes Packverfahren: "),
    ("invalid name ", "ungültiger Name "),
    ("the system's file routine failed (code ", "die Dateifunktion des Systems ist gescheitert (Code "),
];

/// What the ZIP library says, in the words of its code: from there to the end of the line this is said instead.
const ZIP: [(&str, &str, &str); 3] = [
    (
        "invalid Zip archive: ",
        "Das Archiv ist beschädigt oder keine ZIP-Datei.",
        "The archive is damaged or not a ZIP file.",
    ),
    (
        "unsupported Zip archive: ",
        "Das Archiv benutzt etwas, das dieses Programm nicht lesen kann.",
        "The archive uses something this program cannot read.",
    ),
    (
        "compression method not supported: ",
        "Dieses Programm kennt das Packverfahren nicht.",
        "This program does not know the compression method.",
    ),
];

/// A message, line by line, in the language of the window.
pub fn say(de: bool, text: &str) -> String {
    text.split('\n').map(|l| say_line(de, l)).collect::<Vec<_>>().join("\n")
}

fn say_line(de: bool, line: &str) -> String {
    if let Some((from, g, e)) = ZIP.iter().find(|z| line.contains(z.0)) {
        let head = line.split(from).next().unwrap_or_default();
        return format!("{head}{}", if de { g } else { e });
    }
    if !de {
        return line.to_string();
    }
    let on = DE_ON.iter().find_map(|(en, own)| Some((line.split_once(en)?, own)));
    let end = || DE.iter().find_map(|(en, own)| Some(((line.strip_suffix(en)?, ""), own)));
    match on.or_else(end) {
        // a sentence of its own begins with a capital letter
        Some((("", rest), own)) => {
            let mut c = own.chars();
            c.next().into_iter().flat_map(char::to_uppercase).chain(c).chain(rest.chars()).collect()
        }
        Some(((head, rest), own)) => format!("{head}{own}{rest}"),
        None => line.to_string(),
    }
}

/// What the window tells the thread, and the bytes the thread has worked off.
#[derive(Default)]
pub(super) struct Ctl {
    pub stop: AtomicBool,
    pub hold: AtomicBool,
    /// kB/s; 0 = no limit
    pub rate: AtomicU32,
    pub bytes: AtomicU64,
    /// a run of many tasks: the file at hand, and those that are done (true = left out)
    /// since the window last looked
    pub at: Mutex<PathBuf>,
    pub did: Mutex<Vec<(Task, bool)>>,
}

impl Ctl {
    /// Waits while the job is held; an error once it is given up.
    fn go(&self) -> io::Result<()> {
        while self.hold.load(Relaxed) && !self.stop.load(Relaxed) {
            std::thread::sleep(Duration::from_millis(20));
        }
        if self.stop.load(Relaxed) {
            return Err(oe(STOPPED));
        }
        Ok(())
    }

    /// Counts `n` bytes worked off since `t`, and waits as long as the speed limit asks for.
    fn took(&self, n: usize, t: Instant) -> io::Result<()> {
        self.bytes.fetch_add(n as u64, Relaxed);
        loop {
            self.go()?;
            let rate = self.rate.load(Relaxed);
            let due = Duration::from_secs_f64(if rate == 0 { 0.0 } else { n as f64 / (rate as f64 * 1024.0) });
            let left = due.saturating_sub(t.elapsed());
            if left.is_zero() {
                return Ok(());
            }
            std::thread::sleep(left.min(Duration::from_millis(50)));
        }
    }

    /// The bytes read in one go: with a speed limit a quarter of a second's worth.
    fn block(&self, full: usize) -> usize {
        match self.rate.load(Relaxed) as usize {
            0 => full,
            rate => full.min((rate * 256).max(4096)),
        }
    }
}

/// How a piece of work ended.
pub(super) enum Made {
    Done,
    /// left out, as the person or the rule said
    Skipped,
    /// all is done but for this
    Note(String),
    /// the copy is made, but the original could not be removed
    Left(io::Error),
    Found(Box<Found>),
    Ran(Box<Ran>),
}

/// How a run of many tasks ended: the one that did not simply work out, and those that were not begun.
pub(super) struct Ran {
    pub last: Option<(Task, io::Result<Made>)>,
    pub rest: Vec<Task>,
    /// the archive goes back to the job
    pub pack: Option<Unpack>,
}

/// What the person has said for the whole job: the settings, the window that started it, the "all" answers.
pub(super) struct Said {
    pub conf: JobConf,
    pub plan: Plan,
    pub all: [Option<bool>; 9],
}

impl Said {
    /// Whether `path` may be replaced, or with `del` deleted for good; an error is the number of the question to
    /// put first (`Job::why`). `set` = a rule has decided already (true = replace, false = leave): then only a
    /// protected file is asked about. `once`: the answer for this file. `again`: this job wrote it itself.
    pub fn may(&self, path: &Path, del: bool, set: Option<bool>, once: Option<bool>, again: bool) -> Result<bool, u8> {
        let Ok(md) = fs::symlink_metadata(path) else {
            return Ok(true);
        };
        let [ro, _, hid, sys] = get_attrs(path);
        let (mut c, free) = (self.conf, self.plan.hidsys && (ro || hid || sys));
        if free {
            (c.ask_readonly, c.ask_hidden) = (false, false);
        }
        let over = again || (!del && !free && c.ask_overwrite && set.is_none());
        let (why, ask) = question(&c, path, md.is_dir(), del, [ro, hid, sys], over);
        let all = self.all[why as usize].filter(|yes| !(again && *yes));
        match set {
            Some(false) => Ok(false),
            _ if ask => once.or(all).ok_or(why),
            _ => Ok(true),
        }
    }

    /// Whether this file or link is deleted for good or left; none = the window has to look at it. Of a folder the
    /// job lists first what is in it.
    pub fn deletes(&self, p: &Path) -> Option<bool> {
        if (self.conf.shell_del && cfg!(windows)) || !fs::symlink_metadata(p).is_ok_and(|m| !m.is_dir()) {
            return None;
        }
        self.may(p, true, None, None, false).ok()
    }

    /// Where the entry of the archive goes, whose place is `dst`: Ok(None) = it is left out, Err = the question to
    /// put first. What is there makes room: it gets another name, or loses the marks that protect it.
    pub fn unpacks(
        &self,
        pack: &Unpack,
        index: usize,
        dst: &Path,
        once: Option<bool>,
    ) -> io::Result<Result<Option<PathBuf>, u8>> {
        if through_link(&pack.root, dst) {
            return Err(oe(LINKED));
        }
        let Ok(dm) = fs::symlink_metadata(dst) else { return Ok(Ok(Some(dst.to_path_buf()))) };
        if dm.is_dir() {
            return Err(oe(FOLDER_THERE));
        }
        let set = match over(self.plan.over, pack.info(index).unwrap_or_default(), dst) {
            Over::Leave => return Ok(Ok(None)),
            Over::Name(p) => return Ok(Ok(Some(p))),
            Over::Aside => return fs::rename(dst, free_name(dst)).map(|()| Ok(Some(dst.to_path_buf()))),
            Over::Write => Some(true),
            Over::Ask => None,
        };
        let yes = self.may(dst, false, set, once, false);
        let [ro, _, hid, sys] = get_attrs(dst);
        if yes == Ok(true) && (ro || hid || sys) && !dst.is_dir() {
            // such a file can not be written over as it is
            let _ = set_attrs(dst, [Some(false), None, Some(false), Some(false)]);
        }
        Ok(yes.map(|yes| yes.then(|| dst.to_path_buf())))
    }
}

fn free(dst: &Path) -> bool {
    fs::symlink_metadata(dst).is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
}

/// The thread of a job. Dropping it ends the work and waits a moment, so that a half-written file is gone by then.
#[derive(Default)]
pub(super) struct Worker {
    pub ctl: Arc<Ctl>,
    now: Option<(Task, mpsc::Receiver<io::Result<Made>>)>,
    since: Option<Instant>,
    /// how many threads there were so far
    #[cfg(test)]
    pub started: usize,
}

impl Worker {
    pub fn start(&mut self, task: Task, f: impl FnOnce(&Ctl) -> io::Result<Made> + Send + 'static) {
        let (tx, rx) = mpsc::channel();
        let ctl = self.ctl.clone();
        std::thread::spawn(move || {
            let _ = tx.send(f(&ctl));
        });
        self.now = Some((task, rx));
        self.since = Some(Instant::now());
        #[cfg(test)]
        {
            self.started += 1;
        }
    }

    pub fn busy(&self) -> bool {
        self.now.is_some()
    }

    /// Whether the work at hand takes its time, so that the window need not look again at once.
    pub fn slow(&self) -> bool {
        self.busy() && self.since.is_some_and(|t| t.elapsed() > Duration::from_millis(50))
    }

    /// The end of the work, if it comes within `wait`.
    pub fn poll(&mut self, wait: Duration) -> Option<(Task, io::Result<Made>)> {
        let res = match self.now.as_ref()?.1.recv_timeout(wait) {
            Ok(res) => res,
            Err(mpsc::RecvTimeoutError::Timeout) => return None,
            Err(mpsc::RecvTimeoutError::Disconnected) => Err(oe("the work ended unexpectedly")),
        };
        self.now.take().map(|(task, _)| (task, res))
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.ctl.stop.store(true, Relaxed);
        if let Some((_, rx)) = &self.now {
            let _ = rx.recv_timeout(Duration::from_secs(2));
        }
        // what a run got done since the window last looked still belongs in the log
        for (t, skipped) in self.ctl.did.lock().unwrap_or_else(|e| e.into_inner()).drain(..) {
            let (kind, line) = t.line();
            if !line.is_empty() {
                crate::oplog::log(kind, 2 * skipped as usize, &line);
            }
        }
    }
}

// ---- what there is to do ----

#[derive(Clone, Copy, PartialEq)]
pub enum Way {
    Copy,
    Move,
    Delete,
}

/// What a listing found: the tasks in their order, what a move within one drive has done already, and the sums.
#[derive(Default)]
pub(super) struct Found {
    pub tasks: Vec<Task>,
    pub moved: Vec<(PathBuf, PathBuf)>,
    pub errors: Vec<String>,
    pub bytes: u64,
    /// targets that more than one of the sources goes to
    pub twice: HashSet<OsString>,
    /// only counted: files, folders, bytes
    pub counts: Option<(u64, u64, u64)>,
}

/// The file filter of a copy: name masks as everywhere, and behind the "|" also folders to leave out ("temp\").
/// "|**\" makes no folder that would stay empty.
#[derive(Default)]
struct Filter {
    files: String,
    dirs: Vec<String>,
    no_empty: bool,
}

impl Filter {
    fn new(text: &str) -> Filter {
        let (with, without) = text.split_once('|').unwrap_or((text, ""));
        let folder = |t: &String| t.ends_with(['\\', '/']);
        let (dirs, files): (Vec<String>, Vec<String>) = mech::tokens(without).into_iter().partition(folder);
        let quoted = files.iter().map(|t| format!("\"{t}\"")).collect::<Vec<_>>().join(" ");
        let dirs: Vec<String> = dirs.iter().map(|d| d.trim_end_matches(['\\', '/']).to_string()).collect();
        Filter {
            files: match (with.trim(), quoted.as_str()) {
                (w, "") => w.to_string(),
                (w, x) => format!("{w}|{x}"),
            },
            no_empty: dirs.iter().any(|d| d == "**"),
            dirs: dirs.into_iter().filter(|d| d != "**").collect(),
        }
    }

    fn all(&self) -> bool {
        self.files.is_empty() && self.dirs.is_empty() && !self.no_empty
    }
}

/// What a listing still has to do, the next at the end.
enum Step {
    Enter { src: PathBuf, dst: PathBuf, is_dir: bool, len: u64 },
    Leave { src: PathBuf, dst: PathBuf, at: usize, new: bool, time: Option<SystemTime> },
}

struct Lister<'a> {
    ctl: &'a Ctl,
    way: Way,
    filter: Filter,
    found: Found,
}

/// Lists what `items` (source, target) hold. A move within one drive needs no listing: it is done right here.
/// A folder that cannot be read becomes a listing of its own, which asks about it when its turn comes.
pub(super) fn list(items: &[(PathBuf, PathBuf)], way: Way, only: &str, ctl: &Ctl) -> io::Result<Found> {
    let mut l = Lister { ctl, way, filter: Filter::new(only), found: Found::default() };
    l.readable(items)?;
    let mut need = 0;
    for (src, dst) in items {
        let before = l.found.bytes;
        l.top(src, dst)?;
        if way == Way::Copy || (way == Way::Move && !same_dev(src, dst)) {
            need += l.found.bytes - before;
        }
    }
    let mut found = l.found;
    // on Windows one folder cannot hold two names that the target would take for one
    if way != Way::Delete && (items.len() > 1 || !cfg!(windows)) {
        found.twice = twice(&found.tasks);
    }
    if let Some(task) = no_room(items, need) {
        found.tasks.insert(0, task);
    }
    Ok(found)
}

/// The question about room, where the drive of the first target has less free than `need` bytes.
fn no_room(items: &[(PathBuf, PathBuf)], need: u64) -> Option<Task> {
    let dir = items.first().and_then(|(_, d)| d.ancestors().find(|a| a.is_dir()));
    let dir = dir.filter(|_| need > 0)?;
    let (_, free, all) = vol_info(dir);
    (all > 0 && free < need).then(|| Task::Space(dir.to_path_buf()))
}

/// The targets that come up more than once.
fn twice(tasks: &[Task]) -> HashSet<OsString> {
    let mut seen = HashSet::new();
    let targets = tasks.iter().filter_map(|t| match t {
        Task::Copy { dst, .. } => Some(dst),
        _ => None,
    });
    targets.map(|d| key(d)).filter(|k| !seen.insert(k.clone())).collect()
}

/// A path without upper and lower case: many drives do not tell them apart, on Linux as well. Where one does,
/// the worst is a question too many.
pub(super) fn key(p: &Path) -> OsString {
    p.text().to_lowercase().into()
}

/// Whether both names lead to one file or folder, whatever they are called.
pub(super) fn same_id(a: &Path, b: &Path) -> io::Result<bool> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let (a, b) = (fs::metadata(a)?, fs::metadata(b)?);
        Ok((a.dev(), a.ino()) == (b.dev(), b.ino()))
    }
    #[cfg(not(unix))]
    same_file::is_same_file(a, b)
}

/// Whether `dst` lies in the folder `src` or is that folder, also through links and under other names.
fn inside(dst: &Path, src: &Path) -> bool {
    let there = dst.ancestors().find(|a| a.exists()).map(|a| fs::canonicalize(a).unwrap_or_else(|_| a.to_path_buf()));
    dst.starts_with(src) || there.is_some_and(|d| d.ancestors().any(|a| same_id(a, src).unwrap_or(false)))
}

/// The same place, only written with other upper and lower case letters.
pub fn case_only(src: &Path, dst: &Path) -> bool {
    let low = |p: &Path| p.text().to_lowercase();
    src != dst && low(src) == low(dst) && same_id(src, dst).unwrap_or(false)
}

impl Lister<'_> {
    /// Whether a move can be one rename: nothing is filtered, and nothing is in the way.
    fn at_once(&self, src: &Path, dst: &Path) -> bool {
        self.way == Way::Move
            && (case_only(src, dst) || (self.filter.all() && fs::symlink_metadata(dst).is_err() && !inside(dst, src)))
            && dst.parent().is_none_or(|d| fs::create_dir_all(d).is_ok())
    }

    /// A single folder that cannot be read ends the listing with that error.
    fn readable(&self, items: &[(PathBuf, PathBuf)]) -> io::Result<()> {
        let [(src, dst)] = items else { return Ok(()) };
        let md = fs::symlink_metadata(src);
        if md.is_ok_and(|m| m.is_dir()) && !self.at_once(src, dst) {
            fs::read_dir(src)?.collect::<io::Result<Vec<_>>>()?;
        }
        Ok(())
    }

    fn top(&mut self, src: &Path, dst: &Path) -> io::Result<()> {
        self.ctl.go()?;
        let md = fs::symlink_metadata(src);
        let is_dir = md.as_ref().is_ok_and(|m| m.is_dir());
        if self.at_once(src, dst) && fs::rename(src, dst).is_ok() {
            self.found.moved.push((src.to_path_buf(), dst.to_path_buf()));
            return Ok(());
        }
        if is_dir && self.way != Way::Delete && inside(dst, src) {
            self.found.errors.push(format!("{}: {ITSELF}", src.display()));
            return Ok(());
        }
        // what is not there (any more) becomes a task all the same: that one says so
        self.tree(src, dst, is_dir, md.map_or(0, |m| m.len()))
    }

    /// One file of the listing, when its name passes the filter.
    fn file(&mut self, src: &Path, dst: &Path, name: &str, len: u64) {
        if self.filter.files.is_empty() || mech::wild(&self.filter.files, name) {
            self.found.tasks.push(match self.way {
                Way::Delete => Task::Delete { path: src.to_path_buf(), trash: false },
                way => {
                    // only what is copied or moved is counted off byte by byte
                    self.found.bytes += len;
                    Task::Copy { src: src.to_path_buf(), dst: dst.to_path_buf(), mv: way == Way::Move }
                }
            });
        }
    }

    fn tree(&mut self, src: &Path, dst: &Path, is_dir: bool, len: u64) -> io::Result<()> {
        // a list instead of a call per level: very deep folders would overflow the stack
        let mut todo = vec![Step::Enter { src: src.to_path_buf(), dst: dst.to_path_buf(), is_dir, len }];
        while let Some(step) = todo.pop() {
            match step {
                Step::Enter { src, dst, is_dir, len } => self.enter(src, dst, is_dir, len, &mut todo)?,
                Step::Leave { src, dst, at, new, time } => self.leave(src, dst, at, new, time),
            }
        }
        Ok(())
    }

    /// Takes a file, or opens a folder: what is in it goes on the `todo`, and below that its end.
    fn enter(&mut self, src: PathBuf, dst: PathBuf, is_dir: bool, len: u64, todo: &mut Vec<Step>) -> io::Result<()> {
        self.ctl.go()?;
        let name = src.file_name().unwrap_or_default().to_string_lossy();
        if !is_dir {
            self.file(&src, &dst, &name, len);
            return Ok(());
        }
        if self.filter.dirs.iter().any(|d| mech::wild_one(d, &name)) {
            return Ok(());
        }
        let Ok(entries) = fs::read_dir(&src).and_then(|r| r.collect::<io::Result<Vec<_>>>()) else {
            self.found.tasks.push(Task::List { items: vec![(src, dst)], way: self.way });
            return Ok(());
        };
        let at = self.found.tasks.len();
        // the time now: a move takes the files out, and that changes it. A folder that is there keeps its rights
        let time = fs::metadata(&src).and_then(|m| m.modified()).ok();
        let new = self.way != Way::Delete && !dst.exists();
        if self.way != Way::Delete {
            self.found.tasks.push(match new {
                true => Task::DirLike { src: src.clone(), dst: dst.clone() },
                false => Task::MkDir(dst.clone()),
            });
        }
        // links are not followed: they are copied and deleted as links
        let within = entries.iter().rev().map(|e| Step::Enter {
            src: e.path(),
            dst: dst.join(e.file_name()),
            is_dir: e.file_type().is_ok_and(|t| t.is_dir()),
            len: e.metadata().map_or(0, |m| m.len()),
        });
        let within: Vec<Step> = within.collect();
        todo.push(Step::Leave { src, dst, at, new, time });
        todo.extend(within);
        Ok(())
    }

    /// The end of a folder whose tasks begin at `at`: everything in it is listed.
    fn leave(&mut self, src: PathBuf, dst: PathBuf, at: usize, new: bool, time: Option<SystemTime>) {
        let some = |t: &Task| matches!(t, Task::Copy { .. } | Task::List { .. });
        if self.filter.no_empty && !self.found.tasks[at..].iter().any(some) {
            self.found.tasks.truncate(at);
            return;
        }
        // the time last: every file written into a folder changes it
        if self.way != Way::Delete {
            self.found.tasks.push(Task::DirTime { src: src.clone(), dst, new, time });
        }
        if self.way != Way::Copy {
            self.found.tasks.push(Task::RmDir(src));
        }
    }
}

/// Files, folders and bytes below all these paths, for the window of a job that deletes.
pub(super) fn sum(paths: &[PathBuf], ctl: &Ctl) -> io::Result<Made> {
    let mut all = (0, 0, 0);
    for p in paths {
        let c = count_until(p, &ctl.stop).ok_or_else(|| oe(STOPPED))?;
        all = (all.0 + c.0, all.1 + c.1, all.2 + c.2);
    }
    Ok(Made::Found(Box::new(Found { counts: Some(all), ..Default::default() })))
}

// ---- many tasks in one go ----

/// Works off tasks that need no answer from the person, in their order. It stops at the first one that does, or
/// that fails: the window goes on from there. Between two looks of the window hundreds of small files fit in.
pub(super) fn run(tasks: Vec<Task>, said: &Said, mut pack: Option<Unpack>, ctl: &Ctl) -> io::Result<Made> {
    let mut all = tasks.into_iter();
    let (mut last, mut rest) = (None, vec![]);
    for mut task in all.by_ref() {
        if let (Some(p), Ok(mut at)) = (task.place(), ctl.at.lock()) {
            *at = p.to_path_buf();
        }
        match ctl.go().map_or_else(|e| Some(Err(e)), |()| plain(&mut task, said, &mut pack, ctl)) {
            Some(Ok(made @ (Made::Done | Made::Skipped))) => {
                let skipped = matches!(made, Made::Skipped);
                ctl.did.lock().unwrap_or_else(|e| e.into_inner()).push((task, skipped));
            }
            Some(res) => {
                last = Some((task, res));
                break;
            }
            None => {
                rest.push(task);
                break;
            }
        }
    }
    rest.extend(all);
    Ok(Made::Ran(Box::new(Ran { last, rest, pack })))
}

/// One task of such a run; none = the window has to look at it.
fn plain(task: &mut Task, said: &Said, pack: &mut Option<Unpack>, ctl: &Ctl) -> Option<io::Result<Made>> {
    let done = |r: io::Result<()>| Some(r.map(|()| Made::Done));
    let (conf, plan) = (&said.conf, &said.plan);
    match task {
        Task::MkDir(p) => done(fs::create_dir_all(p)),
        Task::DirLike { src, dst } => done(new_dir(src, dst)),
        Task::DirTime { src, dst, new, time } => done(end_dir((src, dst), *new, *time, conf, plan)),
        // a folder that is not empty may be one where something was left out
        Task::RmDir(p) => rmdir(p).ok().map(|()| Ok(Made::Done)),
        Task::Copy { src, dst, mv } => {
            if !free(dst) || (plan.skip_unread && fs::File::open(&*src).is_err()) {
                return None;
            }
            let len = match fs::symlink_metadata(&*src) {
                Ok(m) => m.len(),
                Err(e) => return Some(Err(e)),
            };
            Some(make(&Order::new((src, dst), *mv, len, conf, plan), ctl))
        }
        Task::Delete { path, trash: true } => done(bin(path)),
        Task::Delete { path, .. } => match said.deletes(path)? {
            true => done(unlink(path)),
            false => Some(Ok(Made::Skipped)),
        },
        Task::Extract { index, dst } => {
            let pack = pack.as_mut()?;
            match said.unpacks(pack, *index, dst, None) {
                Err(e) => Some(Err(e)),
                // only the window can ask
                Ok(Err(_)) => None,
                Ok(Ok(None)) => Some(Ok(Made::Skipped)),
                Ok(Ok(Some(to))) => {
                    *dst = to;
                    done(pack.file(*index, dst, conf.keep_broken, ctl))
                }
            }
        }
        Task::Folder { index, dst } => done(pack.as_mut()?.folder(*index, dst)),
        Task::FolderEnd { index, dst } => done(pack.as_ref()?.folder_end(*index, dst)),
        _ => None,
    }
}

/// A new folder for what `src` holds, with its rights.
pub(super) fn new_dir(src: &Path, dst: &Path) -> io::Result<()> {
    fs::create_dir_all(dst)?;
    dir_mode(src, dst, true);
    #[cfg(windows)]
    if let Ok(md) = fs::metadata(src) {
        // what is written into it takes after it. A drive that cannot: `end_dir` and each encrypted file say so
        for (kind, bit) in [(0, PACKED), (1, ENCRYPTED)] {
            if attr(&md) & bit != 0 {
                let _ = crate::sys::ntfs_flag(dst, kind, true);
            }
        }
    }
    Ok(())
}

/// A copied folder has all its files.
pub(super) fn end_dir(
    (src, dst): (&Path, &Path),
    new: bool,
    time: Option<SystemTime>,
    conf: &JobConf,
    plan: &Plan,
) -> io::Result<()> {
    if new {
        dress(src, dst, plan.ntfs)?;
    }
    if new && !plan.bare && encrypted(src, &fs::metadata(src)?) && !encrypted(dst, &fs::metadata(dst)?) {
        return Err(oe(BARE_DIR));
    }
    if let (true, Some(t)) = (conf.dir_dates, time) {
        // a time that cannot be set is no reason to call the copy failed
        let _ = set_mtime(dst, t);
    }
    Ok(())
}

// ---- one file ----

/// One file, link or special file on its way, after all questions are answered.
pub(super) struct Order {
    pub src: PathBuf,
    pub dst: PathBuf,
    pub mv: bool,
    /// the target exists and may be replaced
    pub replace: bool,
    /// the target exists and gets another name first
    pub aside: bool,
    /// 0, `APPEND` or `RESUME`
    pub add: u8,
    pub verify: bool,
    /// the access rights travel along
    pub rights: bool,
    /// the system's own routine moves the data
    pub whole: bool,
    pub block: usize,
    /// the data goes to the disk before the copy counts as made
    pub sync: bool,
    /// an encrypted file may lie unencrypted at the target
    pub bare: bool,
}

impl Order {
    /// The copy of a file of `len` bytes to a place where nothing is yet.
    pub fn new((src, dst): (&Path, &Path), mv: bool, len: u64, conf: &JobConf, plan: &Plan) -> Order {
        let (block, sync) = conf.block(len, src, dst);
        Order {
            src: src.to_path_buf(),
            dst: dst.to_path_buf(),
            mv,
            replace: false,
            aside: false,
            add: 0,
            verify: conf.verify || plan.verify,
            rights: plan.ntfs,
            whole: conf.method == 2 || conf.whole(src, dst),
            block,
            sync,
            bare: plan.bare,
        }
    }
}

/// Copies or moves one file; what it counted is taken back when it fails.
pub(super) fn make(o: &Order, ctl: &Ctl) -> io::Result<Made> {
    let before = ctl.bytes.load(Relaxed);
    let res = make_it(o, ctl);
    if res.is_err() {
        ctl.bytes.store(before, Relaxed);
    }
    res
}

fn make_it(o: &Order, ctl: &Ctl) -> io::Result<Made> {
    ctl.go()?;
    let md = fs::symlink_metadata(&o.src)?;
    // looked at first: making what is there already takes three times as long
    if let Some(d) = o.dst.parent().filter(|d| !d.is_dir()) {
        fs::create_dir_all(d)?;
    }
    match fs::symlink_metadata(&o.dst) {
        Ok(t) if t.is_dir() => return Err(oe(FOLDER_THERE)),
        // it came after the question was settled
        Ok(_) if !o.replace && !o.aside => return Err(io::ErrorKind::AlreadyExists.into()),
        _ => {}
    }
    if o.add == RESUME {
        return resume(o, ctl);
    }
    if o.mv && o.add == 0 {
        match place(&o.dst, o.aside, || fs::rename(&o.src, &o.dst)) {
            Ok(()) => {
                ctl.bytes.fetch_add(md.len(), Relaxed);
                return Ok(Made::Done);
            }
            // locked or not ours: a copy would only leave the file in both places
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied || matches!(win_error(&e), Some(32 | 33)) => {
                return Err(e)
            }
            Err(_) => {}
        }
    }
    if special(&md) {
        return Err(oe(PIPE));
    }
    if md.is_symlink() {
        match place(&o.dst, o.aside, || copy_link(&o.src, &o.dst)) {
            Ok(()) if o.mv => return Ok(gone(&o.src)),
            Ok(()) => return Ok(Made::Done),
            // a drive without links, or a user who may not make them: the file itself goes over
            Err(_) if fs::metadata(&o.src).is_ok_and(|m| m.is_file()) => {}
            Err(e) => return Err(e),
        }
    }
    copy(o, ctl)
}

fn win_error(e: &io::Error) -> Option<i32> {
    e.raw_os_error().filter(|_| cfg!(windows))
}

/// Writes the copy beside its place under a name of its own, and gives it its name only once it is whole.
fn copy(o: &Order, ctl: &Ctl) -> io::Result<Made> {
    let mut r = fs::File::open(&o.src)?;
    let md = r.metadata()?;
    let dir = o.dst.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let (w, stage) = stage(o, dir, &md)?.into_parts();
    let (w, from) = fill(o, &mut r, w, &stage, &md, ctl)?;
    if o.sync || o.mv {
        w.sync_all()?;
    }
    let lost = extras(o, &stage);
    looks(o, &w, &md);
    drop(w);
    check(o, &stage, &md, from, ctl)?;
    place(&o.dst, o.aside, || match o.replace {
        true => persist(stage, &o.dst),
        false => persist_new(stage, &o.dst),
    })?;
    if o.add == 0 {
        marks(&md, &o.dst);
    }
    drop(r);
    Ok(match (o.mv, lost) {
        (true, true) => Made::Note(STREAMS.into()),
        (true, false) => gone(&o.src),
        _ => Made::Done,
    })
}

// what NTFS does with the data of a file: written with holes, compressed, encrypted (FILE_ATTRIBUTE_...)
#[cfg(windows)]
const HOLES: u32 = 0x200;
#[cfg(windows)]
const PACKED: u32 = 0x800;
const ENCRYPTED: u32 = 0x4000;

/// The attributes as Windows counts them; 0 elsewhere.
fn attr(md: &fs::Metadata) -> u32 {
    #[cfg(windows)]
    return std::os::windows::fs::MetadataExt::file_attributes(md);
    #[cfg(not(windows))]
    {
        let _ = md;
        0
    }
}

/// Whether the system keeps the file or folder `p` encrypted (EFS).
fn encrypted(p: &Path, md: &fs::Metadata) -> bool {
    // a real one would make keys for whoever runs the tests: there the name decides, and no target can take it
    let played = cfg!(test) && p.extension().is_some_and(|e| e == "secret-in-tests");
    played || attr(md) & ENCRYPTED != 0
}

/// The file the copy is written to first. What is encrypted at its source is so here before the first byte: a drive
/// that cannot do that gets nothing. What is compressed or has holes stays so where the drive can.
fn stage(o: &Order, dir: &Path, md: &fs::Metadata) -> io::Result<tempfile::NamedTempFile> {
    let (mut own, mut encrypt) = (attr(md), encrypted(&o.src, md));
    if o.add == APPEND {
        let old = fs::metadata(&o.dst)?;
        (own, encrypt) = (attr(&old), encrypt || encrypted(&o.dst, &old));
    }
    let mut new = tempfile::Builder::new();
    new.prefix(".twin-");
    if encrypt && !o.bare {
        return locked(&new, dir);
    }
    let f = new.tempfile_in(dir)?;
    #[cfg(windows)]
    for (kind, bit) in [(0, PACKED), (2, HOLES)] {
        if own & bit != 0 {
            let _ = crate::sys::ntfs_file_flag(f.as_file(), kind, true);
        }
    }
    let _ = own;
    Ok(f)
}

/// A new file that is encrypted from the start.
fn locked(new: &tempfile::Builder, dir: &Path) -> io::Result<tempfile::NamedTempFile> {
    let f = new.make_in(dir, |p| {
        let mut o = fs::File::options();
        o.read(true).write(true).create_new(true);
        #[cfg(windows)]
        std::os::windows::fs::OpenOptionsExt::attributes(&mut o, if cfg!(test) { 0 } else { ENCRYPTED });
        o.open(p)
    });
    match f {
        // the errors around encrypted files, "not supported" and "wrong parameter"
        Err(e) if matches!(win_error(&e), Some(6000..=6023 | 50 | 87)) => Err(oe(BARE)),
        Ok(f) if attr(&f.as_file().metadata()?) & ENCRYPTED == 0 => Err(oe(BARE)),
        f => f,
    }
}

/// Puts the data into the prepared file `w`: the file, open for what comes after it, and the byte from which
/// this copy wrote.
fn fill(
    o: &Order,
    r: &mut fs::File,
    mut w: fs::File,
    stage: &Path,
    md: &fs::Metadata,
    ctl: &Ctl,
) -> io::Result<(fs::File, u64)> {
    let whole = o.whole && o.add == 0;
    #[cfg(windows)]
    if whole && attr(md) & (HOLES | ENCRYPTED) == 0 {
        drop(w);
        system_copy(&o.src, stage, ctl)?;
        // the marks came along; they are set again at the end
        set_attrs(stage, [Some(false), None, Some(false), Some(false)])?;
        return Ok((fs::File::options().read(true).write(true).open(stage)?, 0));
    }
    let _ = stage;
    let mut from = 0;
    if o.add == APPEND {
        from = old_part(o, &mut w, ctl)?;
    } else if with_holes(md) {
        parts(r, &mut w, md.len(), &mut |r, w| pump(r, w, o.block, ctl), &mut |n| {
            ctl.bytes.fetch_add(n, Relaxed);
        })?;
    } else if whole {
        kernel(r, &mut w, ctl)?;
    }
    pump(r, &mut w, o.block, ctl)?;
    Ok((w, from))
}

/// The system moves the data itself, piece by piece: on Linux it never comes here, and some drives only note that
/// both files share it.
fn kernel(r: &mut fs::File, w: &mut fs::File, ctl: &Ctl) -> io::Result<()> {
    loop {
        ctl.go()?;
        let t = Instant::now();
        // `io::copy` takes copy_file_range where both sides can, and reads and writes where not
        match io::copy(&mut r.take(ctl.block(4 << 20) as u64), w)? {
            0 => return Ok(()),
            n => ctl.took(n as usize, t)?,
        }
    }
}

/// CopyFileExW: it tells how far it is after each piece, and that is where pause, cancel and speed limit take hold.
#[cfg(windows)]
fn system_copy(src: &Path, dst: &Path, ctl: &Ctl) -> io::Result<()> {
    use std::ffi::c_void;
    type Told<'a> = (&'a Ctl, u64, Instant);
    #[link(name = "kernel32")]
    extern "system" {
        fn CopyFileExW(
            src: *const u16,
            dst: *const u16,
            tell: unsafe extern "system" fn(i64, i64, i64, i64, u32, u32, isize, isize, *mut c_void) -> u32,
            told: *mut c_void,
            cancel: *mut i32,
            flags: u32,
        ) -> i32;
    }
    /// 0 = go on, 1 = cancel. The first stream is the content of the file, that is what the window counts.
    unsafe extern "system" fn tell(
        _: i64,
        _: i64,
        _: i64,
        done: i64,
        stream: u32,
        _: u32,
        _: isize,
        _: isize,
        told: *mut c_void,
    ) -> u32 {
        // SAFETY: the pointer given to CopyFileExW below, which calls back only while it runs
        let (ctl, seen, t) = unsafe { &mut *told.cast::<Told>() };
        let new = if stream == 1 { (done as u64).saturating_sub(*seen) } else { 0 };
        *seen += new;
        let end = ctl.took(new as usize, *t);
        *t = Instant::now();
        end.is_err() as u32
    }
    let (s, d) = (wide_path(src), wide_path(dst));
    let mut told: Told = (ctl, 0, Instant::now());
    // SAFETY: both names end with a zero, and `told` outlives the call
    let ok = unsafe { CopyFileExW(s.as_ptr(), d.as_ptr(), tell, (&raw mut told).cast(), std::ptr::null_mut(), 0) };
    let e = io::Error::last_os_error();
    ctl.go()?;
    if ok != 0 {
        Ok(())
    } else {
        Err(e)
    }
}

// ---- files with holes ----

/// Whether the file may hold less on the disk than it is long.
fn with_holes(md: &fs::Metadata) -> bool {
    #[cfg(unix)]
    return std::os::unix::fs::MetadataExt::blocks(md) * 512 < md.len();
    #[cfg(not(unix))]
    return attr(md) & HOLES != 0;
}

/// Copies only the parts that hold data; between them the new file has holes as well (or zeros, where the drive has
/// no holes). `skip` counts what is left out. Both files stand at the old end after it, for what was added since.
fn parts(
    r: &mut fs::File,
    w: &mut fs::File,
    len: u64,
    copy: &mut dyn FnMut(&mut io::Take<&mut fs::File>, &mut fs::File) -> io::Result<u64>,
    skip: &mut dyn FnMut(u64),
) -> io::Result<()> {
    use std::io::{Seek, SeekFrom::Start};
    let mut at = 0;
    while let Some((a, b)) = next_part(r, at, len) {
        skip(a - at);
        r.seek(Start(a))?;
        w.seek(Start(a))?;
        at = a + copy(&mut (&mut *r).take(b - a), w)?;
        if at < b {
            break; // it became shorter meanwhile
        }
    }
    let end = r.metadata()?.len().min(len).max(at);
    skip(end - at);
    w.set_len(end)?;
    r.seek(Start(end))?;
    w.seek(Start(end))?;
    Ok(())
}

/// The next part with data from `at` on (start, end), before `len`. A drive that does not tell: all of it.
fn next_part(f: &fs::File, at: u64, len: u64) -> Option<(u64, u64)> {
    if at >= len {
        return None;
    }
    let (a, b) = data_from(f, at, len).unwrap_or(Some((at, len)))?;
    let (a, b) = (a.max(at), b.min(len));
    (a < b).then_some((a, b))
}

#[cfg(windows)]
fn data_from(f: &fs::File, at: u64, len: u64) -> io::Result<Option<(u64, u64)>> {
    crate::sys::allocated(f, at, len).map(|r| r.map(|(a, n)| (a, a + n)))
}

#[cfg(all(unix, not(target_os = "macos")))]
fn data_from(f: &fs::File, at: u64, len: u64) -> io::Result<Option<(u64, u64)>> {
    use std::os::fd::AsRawFd;
    let seek = |from: u64, what| {
        // SAFETY: the file is open for the call; it only moves its place
        let n = unsafe { libc::lseek(f.as_raw_fd(), from as libc::off_t, what) };
        u64::try_from(n).map_err(|_| io::Error::last_os_error())
    };
    match seek(at, libc::SEEK_DATA) {
        // nothing but a hole up to the end
        Err(e) if e.raw_os_error() == Some(libc::ENXIO) => Ok(None),
        a => a.map(|a| Some((a, seek(a, libc::SEEK_HOLE).unwrap_or(len)))),
    }
}

#[cfg(target_os = "macos")]
fn data_from(_: &fs::File, _: u64, _: u64) -> io::Result<Option<(u64, u64)>> {
    Err(oe("not known here"))
}

/// Appending: the existing target comes first. It is no part of what the window counts.
fn old_part(o: &Order, w: &mut fs::File, ctl: &Ctl) -> io::Result<u64> {
    let count = Ctl::default();
    let mut old = fs::File::open(&o.dst)?;
    let mut from = 0;
    while from < old.metadata()?.len() {
        ctl.go()?;
        match pump(&mut (&mut old).take(o.block as u64), w, o.block, &count)? {
            0 => break,
            n => from += n,
        }
    }
    Ok(from)
}

/// What has to hold before the written file may take its place.
fn check(o: &Order, stage: &Path, md: &fs::Metadata, from: u64, ctl: &Ctl) -> io::Result<()> {
    if o.verify && !same_from(&o.src, stage, from, ctl)? {
        return Err(oe(DIFFERS));
    }
    if o.rights && o.add == 0 {
        crate::sys::copy_acl(&o.src, stage)?;
    }
    if o.mv {
        unchanged(&o.src, md)?;
    }
    ctl.go()
}

/// Copies all bytes from `r` to `w`; the number of them.
fn pump(r: &mut impl Read, w: &mut impl Write, block: usize, ctl: &Ctl) -> io::Result<u64> {
    let (mut buf, mut all) = (vec![0; block.max(4096)], 0);
    loop {
        ctl.go()?;
        let t = Instant::now();
        let n = match r.read(&mut buf[..ctl.block(block.max(4096))]) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            n => n?,
        };
        if n == 0 {
            return Ok(all);
        }
        w.write_all(&buf[..n])?;
        all += n as u64;
        ctl.took(n, t)?;
    }
}

/// Carries on a copy that broke off: once the existing part is found to be the same, the rest is added to it.
fn resume(o: &Order, ctl: &Ctl) -> io::Result<Made> {
    let mut r = fs::File::open(&o.src)?;
    let mut w = fs::File::options().read(true).write(true).open(&o.dst)?;
    let (md, old) = (r.metadata()?, w.metadata()?);
    if !o.bare && encrypted(&o.src, &md) && !encrypted(&o.dst, &old) {
        return Err(oe(BARE));
    }
    if !fs::symlink_metadata(&o.dst)?.is_file() || old.len() > md.len() {
        return Err(oe(NOT_A_START));
    }
    let (mut a, mut b, mut left) = (vec![0; 64 << 10], vec![0; 64 << 10], old.len());
    while left > 0 {
        ctl.go()?;
        let n = left.min(a.len() as u64) as usize;
        r.read_exact(&mut a[..n])?;
        w.read_exact(&mut b[..n])?;
        if a[..n] != b[..n] {
            return Err(oe(NOT_A_START));
        }
        left -= n as u64;
        ctl.bytes.fetch_add(n as u64, Relaxed);
    }
    pump(&mut r, &mut w, o.block, ctl)?;
    if o.sync || o.mv {
        w.sync_all()?;
    }
    looks(o, &w, &md);
    drop(w);
    if o.verify && !same_from(&o.src, &o.dst, 0, ctl)? {
        return Err(oe(DIFFERS));
    }
    if !o.mv {
        return Ok(Made::Done);
    }
    unchanged(&o.src, &md)?;
    Ok(gone(&o.src))
}

/// The original of a move must be as it was when the copy began, or what was added would be lost with it.
fn unchanged(src: &Path, md: &fs::Metadata) -> io::Result<()> {
    let now = fs::metadata(src)?;
    if now.len() != md.len() || now.modified().ok() != md.modified().ok() {
        return Err(oe(CHANGED));
    }
    Ok(())
}

/// Whether `b` holds the bytes of `a` from the place `from` on, and nothing after them.
fn same_from(a: &Path, b: &Path, from: u64, ctl: &Ctl) -> io::Result<bool> {
    use std::io::Seek;
    let (x, mut y) = (fs::File::open(a)?, fs::File::open(b)?);
    y.seek(io::SeekFrom::Start(from))?;
    same_data(x, y, &mut || ctl.go())
}

/// Whether two files hold the same bytes; `go` is asked before each block and may end it with an error.
pub fn same_data(a: impl Read, b: impl Read, go: &mut dyn FnMut() -> io::Result<()>) -> io::Result<bool> {
    use io::BufRead;
    // 64 KiB reads: the default 8 KiB buffer makes a big verify many small system calls
    let (mut x, mut y) = (io::BufReader::with_capacity(64 << 10, a), io::BufReader::with_capacity(64 << 10, b));
    loop {
        go()?;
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

/// Lets `f` put the new file at `dst`. What is there gets a free name first (`aside`), or loses the marks that
/// protect it from being replaced; when `f` fails it is as before.
fn place(dst: &Path, aside: bool, f: impl FnOnce() -> io::Result<()>) -> io::Result<()> {
    let there = fs::symlink_metadata(dst).is_ok();
    if there && aside {
        let old = free_name(dst);
        fs::rename(dst, &old)?;
        return f().inspect_err(|_| {
            if fs::symlink_metadata(dst).is_err() {
                let _ = fs::rename(&old, dst);
            }
        });
    }
    // only Windows refuses to replace such files
    let was = if there && cfg!(windows) { get_attrs(dst) } else { [false; 4] };
    let locked = was[0] || was[2] || was[3];
    if locked {
        set_attrs(dst, [Some(false), None, Some(false), Some(false)])?;
    }
    f().inspect_err(|_| {
        if locked {
            let _ = set_attrs(dst, was.map(Some));
        }
    })
}

/// The original goes once its copy is made.
fn gone(src: &Path) -> Made {
    match unlink(src) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Made::Left(e),
        _ => Made::Done,
    }
}

/// Puts a file or folder into the recycle bin. Where that does not work it stays where it is.
pub(super) fn bin(p: &Path) -> io::Result<()> {
    trash::delete(p).map_err(|e| match e.to_string() {
        // the shell's reasons all name it: no bin on a network drive, the file is too big or lies too deep
        s if s.contains("Recycle Bin") => oe(NO_BIN),
        s => oe(s),
    })
}

/// Removes a file or a link (never what it points to), on Windows also a write-protected one.
pub(super) fn unlink(p: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        let md = fs::symlink_metadata(p)?;
        // a link to a folder is a folder to the system
        let kill = || if md.file_attributes() & 0x10 != 0 { fs::remove_dir(p) } else { fs::remove_file(p) };
        kill().or_else(|e| {
            if e.kind() != io::ErrorKind::PermissionDenied || !md.permissions().readonly() {
                return Err(e);
            }
            set_attrs(p, [Some(false), None, None, None])?;
            kill().inspect_err(|_| {
                let _ = set_attrs(p, [Some(true), None, None, None]);
            })
        })
    }
    #[cfg(not(windows))]
    fs::remove_file(p)
}

/// Removes an empty folder, on Windows also a write-protected one.
pub(super) fn rmdir(p: &Path) -> io::Result<()> {
    if cfg!(windows) && get_attrs(p)[0] {
        set_attrs(p, [Some(false), None, None, None])?;
    }
    fs::remove_dir(p)
}

// ---- what a file is besides its bytes ----

/// Times, and on Linux rights and owner. A file that is replaced keeps the rights of the old one.
/// Drives over the network and sticks may know none of it: the copy counts all the same.
fn looks(o: &Order, w: &fs::File, md: &fs::Metadata) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{fchown, MetadataExt, PermissionsExt};
        let old = fs::metadata(&o.dst).ok().filter(|_| o.replace);
        if let Some(m) = &old {
            let _ = fchown(w, Some(m.uid()), Some(m.gid()));
        }
        let mode = old.as_ref().unwrap_or(md).permissions().mode() & 0o777;
        let _ = w.set_permissions(fs::Permissions::from_mode(mode));
    }
    if o.add == APPEND {
        return;
    }
    let _ = w.set_times(times(md));
}

fn times(md: &fs::Metadata) -> fs::FileTimes {
    let mut t = fs::FileTimes::new();
    if let Ok(m) = md.modified() {
        t = t.set_modified(m);
    }
    #[cfg(windows)]
    if let Ok(c) = md.created() {
        t = std::os::windows::fs::FileTimesExt::set_created(t, c);
    }
    t
}

/// Windows: the new file is read-only, hidden, a system file and "changed" as its original is.
fn marks(md: &fs::Metadata, dst: &Path) {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        let a = md.file_attributes();
        let _ = set_attrs(dst, [1, 0x20, 2, 4].map(|bit| Some(a & bit != 0)));
    }
    #[cfg(not(windows))]
    let _ = (md, dst);
}

/// The data beside the data: streams on Windows, the user's extended attributes on Linux. True = the target drive
/// did not take a stream that counts. The mark "from the internet" does not.
fn extras(o: &Order, stage: &Path) -> bool {
    // the old part of a file that grows keeps its own
    let from = if o.add == 0 { &o.src } else { &o.dst };
    #[cfg(windows)]
    {
        if o.replace && o.add == 0 && !o.rights {
            // the file that takes the place of another one keeps the access rules of that one
            let _ = crate::sys::copy_acl(&o.dst, stage);
        }
        copy_streams(from, stage)
    }
    #[cfg(not(windows))]
    {
        copy_xattrs(from, stage, |n| n.starts_with(b"user."));
        if o.replace && !o.rights {
            // the access list goes on with the place, as the rights do
            copy_xattrs(&o.dst, stage, |n| n == b"system.posix_acl_access");
        }
        false
    }
}

/// Copies the extra streams; true = one that counts did not arrive.
#[cfg(windows)]
fn copy_streams(src: &Path, dst: &Path) -> bool {
    let mut lost = false;
    for name in streams(src) {
        let with = |p: &Path| {
            let mut s = p.as_os_str().to_owned();
            s.push(&name);
            PathBuf::from(s)
        };
        let copied = fs::File::open(with(src))
            .and_then(|mut r| fs::File::create(with(dst)).and_then(|mut w| io::copy(&mut r, &mut w)));
        lost |= copied.is_err() && name != ":Zone.Identifier";
    }
    lost
}

/// The names of the extra streams of a file or folder (":name").
#[cfg(windows)]
fn streams(p: &Path) -> Vec<OsString> {
    use std::os::windows::ffi::OsStringExt;
    #[repr(C)]
    struct Data {
        size: i64,
        name: [u16; 296],
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn FindFirstStreamW(path: *const u16, level: u32, data: *mut Data, flags: u32) -> isize;
        fn FindNextStreamW(find: isize, data: *mut Data) -> i32;
        fn FindClose(find: isize) -> i32;
    }
    let (path, mut out) = (wide_path(p), Vec::new());
    let mut d = Data { size: 0, name: [0; 296] };
    // SAFETY: the path ends with a zero, `Data` is laid out as the system writes it, the handle is closed once
    unsafe {
        let h = FindFirstStreamW(path.as_ptr(), 0, &mut d, 0);
        if h == -1 {
            return out;
        }
        loop {
            let end = d.name.iter().position(|c| *c == 0).unwrap_or(d.name.len());
            // ":name:$DATA"; the content of the file itself has no name
            if let Some(n) = String::from_utf16_lossy(&d.name[..end]).strip_suffix(":$DATA") {
                if n.len() > 1 {
                    out.push(OsString::from_wide(&d.name[..n.encode_utf16().count()]));
                }
            }
            if FindNextStreamW(h, &mut d) == 0 {
                break;
            }
        }
        FindClose(h);
    }
    out
}

/// The extended attributes of a file or folder whose names `which` picks.
#[cfg(target_os = "linux")]
fn copy_xattrs(src: &Path, dst: &Path, which: fn(&[u8]) -> bool) {
    use std::ffi::{c_char, c_int, c_void, CStr, CString};
    use std::os::unix::ffi::OsStrExt;
    extern "C" {
        fn listxattr(path: *const c_char, list: *mut c_char, size: usize) -> isize;
        fn getxattr(path: *const c_char, name: *const c_char, value: *mut c_void, size: usize) -> isize;
        fn setxattr(p: *const c_char, name: *const c_char, value: *const c_void, size: usize, flags: c_int) -> c_int;
    }
    let (Ok(s), Ok(d)) = (CString::new(src.as_os_str().as_bytes()), CString::new(dst.as_os_str().as_bytes())) else {
        return;
    };
    // the system's own limit for the list and for a value
    const MAX: usize = 64 << 10;
    // SAFETY: names and paths end with a zero, and each call is told the true size of its buffer
    unsafe {
        let n = listxattr(s.as_ptr(), std::ptr::null_mut(), 0);
        if n <= 0 {
            return;
        }
        let (mut list, mut value) = (vec![0u8; MAX], vec![0u8; MAX]);
        let n = listxattr(s.as_ptr(), list.as_mut_ptr().cast(), MAX);
        for name in list[..n.max(0) as usize].split_inclusive(|b| *b == 0) {
            let Ok(name) = CStr::from_bytes_with_nul(name) else { continue };
            if !which(name.to_bytes()) {
                continue;
            }
            let v = getxattr(s.as_ptr(), name.as_ptr(), value.as_mut_ptr().cast(), MAX);
            if v >= 0 {
                setxattr(d.as_ptr(), name.as_ptr(), value.as_ptr().cast(), v as usize, 0);
            }
        }
    }
}

#[cfg(all(unix, not(target_os = "linux")))]
fn copy_xattrs(_: &Path, _: &Path, _: fn(&[u8]) -> bool) {}

/// A new folder is finished: its marks or rights, its extra data and (`rights`) its owner and access rules.
pub(super) fn dress(src: &Path, dst: &Path, rights: bool) -> io::Result<()> {
    let md = fs::metadata(src)?;
    #[cfg(windows)]
    {
        copy_streams(src, dst);
        if let Ok(c) = md.created() {
            let t = std::os::windows::fs::FileTimesExt::set_created(fs::FileTimes::new(), c);
            let _ = super::open_for_times(dst).and_then(|f| f.set_times(t));
        }
        if rights {
            crate::sys::copy_acl(src, dst)?;
        }
        marks(&md, dst);
    }
    #[cfg(unix)]
    {
        copy_xattrs(src, dst, if rights { |_| true } else { |n| n.starts_with(b"user.") });
        if rights {
            use std::os::unix::fs::MetadataExt;
            // only the superuser may give things away
            let _ = std::os::unix::fs::chown(dst, Some(md.uid()), Some(md.gid()));
        }
        dir_mode(src, dst, false);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::{read, read_dir, write};

    const TURN: Duration = Duration::from_millis(50);

    /// Works until the job is done or asks something; the number of the question.
    fn run(j: &mut Job) -> Option<u8> {
        let t = Instant::now();
        j.conf.ask_errors = true;
        while !j.step(TURN) {
            assert!(t.elapsed() < Duration::from_secs(30), "the job hangs at {}", j.current);
            if j.ask.is_some() {
                return Some(j.why);
            }
        }
        None
    }

    fn names(d: &Path) -> Vec<String> {
        let mut v: Vec<String> =
            read_dir(d).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        v.sort();
        v
    }

    /// As a virus scanner does, or the small picture beside the overwrite question.
    #[test]
    fn a_target_that_is_being_read_is_replaced_all_the_same() {
        let t = tempfile::tempdir().unwrap();
        let p = |n: &str| t.path().join(n);
        write(p("a"), "new").unwrap();
        write(p("b"), "old").unwrap();
        let reader = std::fs::File::open(p("b")).unwrap();
        let mut j = Job::copy("t", vec![(p("a"), p("b"))], false);
        j.conf.ask_overwrite = false;
        assert_eq!(run(&mut j), None, "{}", j.err_text);
        drop(reader);
        assert_eq!((names(t.path()), read(p("b")).unwrap()), (vec!["a".to_string(), "b".into()], b"new".to_vec()));
    }

    /// The settings can change while it runs: a count that begins then must not take the place of the work.
    #[test]
    fn a_deletion_under_way_is_not_given_up_for_a_count() {
        let t = tempfile::tempdir().unwrap();
        let paths: Vec<PathBuf> = (0..100).map(|n| t.path().join(n.to_string())).collect();
        paths.iter().for_each(|p| write(p, "x").unwrap());
        let mut j = Job::delete("t", paths, false);
        // the first look has no time for work, then the thread gets some
        assert!(!j.step(Duration::ZERO));
        assert!(j.start_run() && j.work.busy());
        j.conf.precount = true;
        assert_eq!((run(&mut j), j.errors.len(), names(t.path()).len()), (None, 0, 0));
        assert!(j.found.is_none(), "it began to count");
    }

    #[test]
    fn a_failure_is_asked_about_and_can_be_tried_again() {
        let t = tempfile::tempdir().unwrap();
        let p = |n: &str| t.path().join(n);
        std::fs::create_dir(p("to")).unwrap();
        let items = || vec![(p("a"), p("to/a")), (p("b"), p("to/b")), (p("c"), p("to/c"))];
        write(p("c"), "c").unwrap();
        let mut j = Job::copy("t", items(), false);
        assert_eq!(run(&mut j), Some(7));
        assert!(!j.err_text.is_empty() && names(&p("to")).is_empty());
        // the file is there now: the same step works
        write(p("a"), "a").unwrap();
        j.answer(true, false);
        assert_eq!(run(&mut j), Some(7));
        assert_eq!(names(&p("to")), ["a"]);
        j.answer(false, false);
        assert_eq!((run(&mut j), j.errors.len()), (None, 1));
        assert_eq!(names(&p("to")), ["a", "c"]);
        // "skip all" asks no more, and the report names each one
        std::fs::remove_file(p("a")).unwrap();
        let mut j = Job::copy("t", items(), true);
        j.conf.ask_overwrite = false;
        assert_eq!(run(&mut j), Some(7));
        j.answer(false, true);
        assert_eq!((run(&mut j), j.errors.len()), (None, 2));
        assert!(!p("c").exists() && read(p("to/c")).unwrap() == b"c");
    }

    #[test]
    fn a_folder_that_cannot_be_made_takes_its_files_with_it() {
        let t = tempfile::tempdir().unwrap();
        let p = |n: &str| t.path().join(n);
        std::fs::create_dir_all(p("d/sub")).unwrap();
        write(p("d/sub/x"), "x").unwrap();
        write(p("d/y"), "y").unwrap();
        // a file is where the folder would go
        write(p("to"), "file").unwrap();
        let mut j = Job::copy("t", vec![(p("d"), p("to"))], true);
        assert_eq!(run(&mut j), Some(7));
        j.answer(false, false);
        assert_eq!((run(&mut j), j.errors.len()), (None, 1), "{:?}", j.errors);
        assert_eq!((read(p("to")).unwrap(), read(p("d/sub/x")).unwrap()), (b"file".to_vec(), b"x".to_vec()));
        // and a file never takes the place of a folder
        let mut j = Job::copy("t", vec![(p("to"), p("d/sub"))], true);
        j.conf.ask_overwrite = false;
        assert_eq!(run(&mut j), Some(7));
        j.answer(false, false);
        run(&mut j);
        assert!(p("to").exists() && p("d/sub/x").exists());
    }

    #[test]
    fn cancel_and_pause_leave_no_half_file() {
        let t = tempfile::tempdir().unwrap();
        let p = |n: &str| t.path().join(n);
        write(p("src"), vec![7; 64 << 10]).unwrap();
        write(p("dst"), "keep me").unwrap();
        // slow enough to be caught in the middle of the file
        let mut j = Job::copy("t", vec![(p("src"), p("dst"))], false);
        (j.conf.rate, j.conf.ask_overwrite) = (16, false);
        while j.work.ctl.bytes.load(Relaxed) == 0 {
            j.step(TURN);
        }
        j.paused = true;
        j.step(TURN);
        std::thread::sleep(TURN * 2);
        let at = j.work.ctl.bytes.load(Relaxed);
        std::thread::sleep(TURN * 8);
        assert_eq!(j.work.ctl.bytes.load(Relaxed), at, "it goes on in the pause");
        assert_eq!(names(t.path()).len(), 3);
        drop(j);
        assert_eq!(names(t.path()), ["dst", "src"]);
        assert_eq!(read(p("dst")).unwrap(), b"keep me");
    }

    /// The way of the page "Kopieren und Löschen" on which the system moves the data.
    fn by_system(items: Vec<(PathBuf, PathBuf)>, mv: bool) -> Job {
        let mut j = Job::copy("t", items, mv);
        (j.conf.method, j.conf.ask_overwrite) = (2, false);
        j
    }

    #[test]
    fn the_systems_copy_stops_and_waits_within_a_file() {
        let t = tempfile::tempdir().unwrap();
        let p = |n: &str| t.path().join(n);
        let data: Vec<u8> = (0..20 << 20).map(|i: u32| (i % 251) as u8).collect();
        write(p("src"), &data).unwrap();
        write(p("dst"), "keep me").unwrap();
        // the first piece is through, and the speed limit holds the rest back for minutes
        let mut j = by_system(vec![(p("src"), p("dst"))], false);
        j.conf.rate = 16;
        while j.work.ctl.bytes.load(Relaxed) == 0 {
            j.step(TURN);
        }
        let at = j.work.ctl.bytes.load(Relaxed);
        assert!(at < data.len() as u64, "it went in one piece");
        // held, and the limit gone: it still does not move
        (j.paused, j.conf.rate) = (true, 0);
        j.step(TURN);
        std::thread::sleep(TURN * 6);
        assert_eq!(j.work.ctl.bytes.load(Relaxed), at, "it goes on in the pause");
        let ctl = j.work.ctl.clone();
        drop(j);
        // a busy computer lets the thread come to its end only after a while
        let t0 = Instant::now();
        while names(t.path()) != ["dst", "src"] {
            assert!(t0.elapsed() < Duration::from_secs(20), "it stays: {:?}", names(t.path()));
            std::thread::sleep(TURN);
        }
        assert_eq!(
            (ctl.bytes.load(Relaxed), read(p("dst")).unwrap()),
            (0, b"keep me".to_vec()),
            "it went on to the end"
        );
        // and on to the end, with the bytes counted once
        let mut j = by_system(vec![(p("src"), p("dst"))], false);
        assert_eq!(run(&mut j), None);
        assert_eq!(j.work.ctl.bytes.load(Relaxed), data.len() as u64);
        assert!(read(p("dst")).unwrap() == data);
    }

    #[test]
    fn a_move_that_breaks_off_within_a_file_loses_nothing() {
        let t = tempfile::tempdir().unwrap();
        let p = |n: &str| t.path().join(n);
        let data = vec![7u8; 12 << 20];
        write(p("src"), &data).unwrap();
        write(p("dst"), "keep me").unwrap();
        let f = std::fs::File::options().read(true).write(true).open(p("src")).unwrap();
        // the tail of the file cannot be read: another program has locked it, or here a disk that is full
        #[cfg(windows)]
        {
            use std::os::windows::io::AsRawHandle;
            #[link(name = "kernel32")]
            extern "system" {
                fn LockFile(f: isize, low: u32, high: u32, n: u32, n_high: u32) -> i32;
            }
            // SAFETY: the file is open through the call, all else are numbers
            assert!(unsafe { LockFile(f.as_raw_handle() as isize, 9 << 20, 0, 1 << 20, 0) } != 0);
        }
        for whole in [false, true] {
            let o =
                Order { whole, ..Order::new((&p("src"), &p("dst")), true, 0, &JobConf::default(), &Plan::default()) };
            let o = Order { replace: true, ..o };
            let ctl = Ctl::default();
            // `copy`, not `make`: within one drive that one would only rename
            #[cfg(windows)]
            assert!(copy(&o, &ctl).is_err(), "{whole}");
            #[cfg(not(windows))]
            {
                ctl.stop.store(true, Relaxed);
                assert!(copy(&o, &ctl).is_err(), "{whole}");
            }
            assert_eq!(names(t.path()), ["dst", "src"], "{whole}");
            assert_eq!(read(p("dst")).unwrap(), b"keep me");
        }
        drop(f);
        assert!(read(p("src")).unwrap() == data);
    }

    /// The shared memory of the build container is a small drive of its own.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_full_drive_loses_nothing() {
        let _one = crate::e2e::SHM.lock().unwrap_or_else(|e| e.into_inner());
        let shm = Path::new("/dev/shm");
        let room = vol_info(shm).1;
        if room == 0 || room > 256 << 20 || same_dev(shm, &std::env::temp_dir()) {
            return;
        }
        let (t, to) = (tempfile::tempdir().unwrap(), tempfile::tempdir_in(shm).unwrap());
        let src = t.path().join("src");
        write(&src, vec![7; room as usize + (1 << 20)]).unwrap();
        for method in [0, 2] {
            let mut j = Job::copy("t", vec![(src.clone(), to.path().join("dst"))], true);
            j.conf.method = method;
            assert_eq!(run(&mut j), Some(6));
            j.answer(true, false);
            assert_eq!(run(&mut j), Some(7), "{method}");
            j.answer(false, false);
            assert_eq!(run(&mut j), None);
            assert!(names(to.path()).is_empty() && src.metadata().unwrap().len() > room, "{method}");
        }
    }

    #[test]
    fn holes_stay_holes() {
        use std::io::{Seek, SeekFrom};
        let t = tempfile::tempdir().unwrap();
        let p = |n: &str| t.path().join(n);
        const LEN: u64 = 64 << 20;
        let mut f = std::fs::File::create_new(p("src")).unwrap();
        #[cfg(windows)]
        crate::sys::ntfs_flag(&p("src"), 2, true).unwrap();
        for at in [5 << 20, 40 << 20] {
            f.seek(SeekFrom::Start(at)).unwrap();
            f.write_all(&[9; 100_000]).unwrap();
        }
        f.set_len(LEN).unwrap();
        drop(f);
        // how much of the file takes room on the drive
        let used = |p: &Path| {
            let f = std::fs::File::open(p).unwrap();
            let (mut at, mut sum) = (0, 0);
            while let Some((a, b)) = next_part(&f, at, LEN) {
                (at, sum) = (b, sum + b - a);
            }
            sum
        };
        assert!(used(&p("src")) < 1 << 20, "no holes on this drive");
        for method in [0, 2] {
            let mut j = by_system(vec![(p("src"), p("dst"))], false);
            (j.conf.method, j.conf.verify) = (method, true);
            assert_eq!(run(&mut j), None);
            assert!(j.errors.is_empty(), "{:?}", j.errors);
            assert_eq!(j.work.ctl.bytes.load(Relaxed), LEN);
            assert!(used(&p("dst")) < 1 << 20 && super::super::same_bytes(&p("src"), &p("dst")).unwrap(), "{method}");
        }
        // what was added after the look at its length comes along
        let mut r = std::fs::File::open(p("src")).unwrap();
        let mut w = std::fs::File::options().read(true).write(true).create_new(true).open(p("late")).unwrap();
        parts(&mut r, &mut w, 41 << 20, &mut |r, w| io::copy(r, w), &mut |_| {}).unwrap();
        io::copy(&mut r, &mut w).unwrap();
        assert!(super::super::same_bytes(&p("src"), &p("late")).unwrap());
    }

    #[test]
    fn an_encrypted_file_is_never_left_open_unasked() {
        let t = tempfile::tempdir().unwrap();
        let p = |n: &str| t.path().join(n);
        // see `encrypted`: these count as encrypted, and nothing here can store them so
        std::fs::create_dir(p("s")).unwrap();
        for n in ["a", "b.secret-in-tests", "c.secret-in-tests", "d"] {
            write(p("s").join(n), n).unwrap();
        }
        let open = |to: &str| names(&p(to)).iter().filter(|n| n.ends_with("-tests")).count();
        let copy = |to: &str, mv| {
            let mut j = by_system(vec![(p("s"), p(to))], mv);
            assert_eq!(run(&mut j), Some(8));
            assert!(j.current.ends_with(".secret-in-tests") && open(to) == 0, "{:?}", names(&p(to)));
            j
        };
        // one of them, and not the other
        let mut j = copy("one", false);
        j.answer(true, false);
        assert_eq!(run(&mut j), Some(8));
        j.answer(false, false);
        assert_eq!((run(&mut j), j.errors.len(), j.left_out), (None, 0, 1));
        assert_eq!((names(&p("one")).len(), open("one")), (3, 1));
        // a job that is given up leaves nothing
        drop(copy("two", false));
        assert_eq!(open("two"), 0);
        // appending would lay it open as well
        write(p("plain"), "x").unwrap();
        for add in [APPEND, RESUME] {
            let o = Order::new((&p("s/d"), &p("plain")), false, 1, &JobConf::default(), &Plan::default());
            let o = Order { src: p("s/b.secret-in-tests"), add, replace: true, ..o };
            assert!(make(&o, &Ctl::default()).is_err_and(|e| e.to_string() == BARE));
            assert_eq!(read(p("plain")).unwrap(), b"x");
        }
        // "all of them"
        let mut j = copy("three", false);
        j.answer(true, true);
        assert_eq!((run(&mut j), names(&p("three")).len()), (None, 4));
        // a folder of that kind: told at its end, its files are there
        std::fs::create_dir(p("d.secret-in-tests")).unwrap();
        write(p("d.secret-in-tests/x"), "x").unwrap();
        let mut j = by_system(vec![(p("d.secret-in-tests"), p("plain folder"))], false);
        assert_eq!((run(&mut j), names(&p("plain folder"))), (Some(7), vec!["x".to_string()]));
        assert!(say(true, &j.err_text).contains("verschlüsselt"));
    }

    #[cfg(windows)]
    #[test]
    fn compressed_files_and_folders_stay_so() {
        use std::os::windows::fs::MetadataExt;
        let t = tempfile::tempdir().unwrap();
        let p = |n: &str| t.path().join(n);
        std::fs::create_dir(p("s")).unwrap();
        write(p("s/plain"), "x".repeat(100_000)).unwrap();
        crate::sys::ntfs_flag(&p("s"), 0, true).unwrap();
        write(p("s/small"), "x".repeat(100_000)).unwrap();
        let packed = |p: &Path| std::fs::metadata(p).unwrap().file_attributes() & PACKED != 0;
        assert!(packed(&p("s/small")) && !packed(&p("s/plain")));
        for method in [0, 2] {
            let to = p(&format!("to{method}"));
            let mut j = by_system(vec![(p("s"), to.clone()), (p("s/small"), p(&format!("alone{method}")))], false);
            j.conf.method = method;
            assert_eq!(run(&mut j), None);
            assert!(packed(&to) && packed(&to.join("small")) && packed(&p(&format!("alone{method}"))), "{method}");
            assert_eq!(read(to.join("small")).unwrap().len(), 100_000);
        }
    }

    /// An access list that gives one more user the right to read; made without any program for it.
    #[cfg(target_os = "linux")]
    #[test]
    fn access_lists_go_along_or_stay_with_the_place() {
        use std::ffi::CString;
        let t = tempfile::tempdir().unwrap();
        let p = |n: &str| t.path().join(n);
        let c = |p: &Path| CString::new(p.to_str().unwrap()).unwrap();
        let name = c"system.posix_acl_access";
        let list: Vec<u8> =
            [(1u16, 6u16, u32::MAX), (2, 4, 1234), (4, 4, u32::MAX), (16, 4, u32::MAX), (32, 0, u32::MAX)]
                .iter()
                .flat_map(|(tag, perm, id)| [&tag.to_le_bytes()[..], &perm.to_le_bytes(), &id.to_le_bytes()].concat())
                .collect();
        let list = [&2u32.to_le_bytes()[..], &list].concat();
        // SAFETY: path and name end with a zero, and the length is that of the list
        let give = |p: &Path| unsafe {
            libc::setxattr(c(p).as_ptr(), name.as_ptr(), list.as_ptr().cast(), list.len(), 0) == 0
        };
        // SAFETY: path and name end with a zero; without room for the value the call only tells its length
        let has = |p: &Path| unsafe { libc::getxattr(c(p).as_ptr(), name.as_ptr(), std::ptr::null_mut(), 0) > 0 };
        write(p("src"), "s").unwrap();
        write(p("old"), "o").unwrap();
        if !give(&p("src")) {
            return; // a drive without access lists
        }
        // plain copy: as ever, not along. With "access rights": along
        for rights in [false, true] {
            let plan = Plan { ntfs: rights, over: 1, ..Default::default() };
            let mut j = Job::copy_plan("t", vec![(p("src"), p("new"))], false, plan);
            assert_eq!((run(&mut j), has(&p("new"))), (None, rights));
        }
        // the place keeps its own when only the content is replaced
        assert!(give(&p("old")));
        write(p("bare"), "b").unwrap();
        let mut j = by_system(vec![(p("bare"), p("old"))], false);
        assert_eq!((run(&mut j), has(&p("old")), read(p("old")).unwrap()), (None, true, b"b".to_vec()));
    }

    #[test]
    fn a_target_that_comes_late_is_asked_about() {
        let t = tempfile::tempdir().unwrap();
        let p = |n: &str| t.path().join(n);
        write(p("src"), vec![7; 16 << 10]).unwrap();
        let mut j = Job::copy("t", vec![(p("src"), p("dst"))], false);
        j.conf.rate = 16;
        while j.work.ctl.bytes.load(Relaxed) == 0 {
            j.step(TURN);
        }
        write(p("dst"), "late").unwrap();
        assert_eq!(run(&mut j), Some(7));
        j.answer(true, false);
        assert_eq!(run(&mut j), Some(0));
        j.answer(false, false);
        assert_eq!((run(&mut j), read(p("dst")).unwrap()), (None, b"late".to_vec()));
        assert_eq!(names(t.path()), ["dst", "src"]);
    }

    #[test]
    fn answers_for_one_target() {
        let t = tempfile::tempdir().unwrap();
        let p = |n: &str| t.path().join(n);
        let ask = |mv| {
            write(p("src"), "0123456789").unwrap();
            write(p("dst"), "01234").unwrap();
            let mut j = Job::copy("t", vec![(p("src"), p("dst"))], mv);
            assert_eq!(run(&mut j), Some(0));
            assert!(j.pair.is_some());
            j
        };
        let mut j = ask(false);
        j.answer_add(APPEND);
        assert_eq!((run(&mut j), read(p("dst")).unwrap()), (None, b"012340123456789".to_vec()));
        // the rest is added only to a file that begins like the new one
        let mut j = ask(true);
        j.answer_add(RESUME);
        assert_eq!((run(&mut j), read(p("dst")).unwrap()), (None, b"0123456789".to_vec()));
        assert!(!p("src").exists());
        let mut j = ask(true);
        write(p("dst"), "01x34").unwrap();
        j.answer_add(RESUME);
        assert_eq!(run(&mut j), Some(7));
        j.answer(false, false);
        run(&mut j);
        assert_eq!((read(p("dst")).unwrap(), read(p("src")).unwrap().len()), (b"01x34".to_vec(), 10));
        // another name; one that is taken is asked about again
        write(p("taken"), "taken").unwrap();
        let mut j = ask(true);
        j.answer_name("taken");
        assert_eq!((run(&mut j), j.ask.clone()), (Some(0), Some(p("taken"))));
        j.answer_name("free");
        assert_eq!(run(&mut j), None);
        assert_eq!(names(t.path()), ["dst", "free", "taken"]);
        assert_eq!(read(p("dst")).unwrap(), b"01234");
        // a rule holds for the rest of the job
        let mut j = ask(true);
        j.answer_rule(5);
        assert_eq!(run(&mut j), None);
        assert_eq!((read(p("dst")).unwrap().len(), read(p("dst (2)")).unwrap().len()), (10, 5));
    }

    #[test]
    fn two_sources_for_one_target_never_replace_each_other_unasked() {
        let t = tempfile::tempdir().unwrap();
        let p = |n: &str| t.path().join(n);
        for d in ["a", "b", "to"] {
            std::fs::create_dir(p(d)).unwrap();
            write(p(d).join("x"), d).unwrap();
        }
        let plan = Plan { over: 1, ..Default::default() };
        let items = vec![(p("a/x"), p("to/x")), (p("b/x"), p("to/x"))];
        let mut j = Job::copy_plan("t", items, true, plan);
        // what was there may go, but not what the first one has just brought: not even with "all"
        assert_eq!(run(&mut j), Some(0));
        assert_eq!(read(p("to/x")).unwrap(), b"a");
        j.answer_rule(4);
        assert_eq!(run(&mut j), None);
        assert_eq!((read(p("to/x")).unwrap(), read(p("to/x (2)")).unwrap()), (b"a".to_vec(), b"b".to_vec()));
    }

    #[test]
    fn nothing_goes_into_itself_or_onto_its_twin() {
        let t = tempfile::tempdir().unwrap();
        let p = |n: &str| t.path().join(n);
        std::fs::create_dir_all(p("d/sub")).unwrap();
        write(p("d/x"), "x").unwrap();
        for mv in [false, true] {
            let mut j = Job::copy("t", vec![(p("d"), p("d/sub/d"))], mv);
            assert_eq!((run(&mut j), j.errors.len()), (None, 1));
            assert!(p("d/x").exists() && !p("d/sub/d").exists());
        }
        std::fs::hard_link(p("d/x"), p("twin")).unwrap();
        let mut j = Job::copy("t", vec![(p("d/x"), p("twin"))], true);
        j.conf.ask_overwrite = false;
        assert_eq!(run(&mut j), Some(7));
        j.answer(false, false);
        run(&mut j);
        assert!(read(p("d/x")).unwrap() == b"x" && read(p("twin")).unwrap() == b"x");
        // the same place in other letters is a new name, not another file
        write(p("low"), "l").unwrap();
        let mut j = Job::copy("t", vec![(p("low"), p("LOW"))], true);
        assert_eq!(run(&mut j), None);
        assert!(names(t.path()).contains(&"LOW".to_string()));
        // a second one of itself
        let mut j = Job::copy_plan("t", vec![(p("LOW"), p("LOW"))], false, Plan { over: 4, ..Default::default() });
        assert_eq!(run(&mut j), None);
        assert_eq!(read(p("LOW (2)")).unwrap(), b"l");
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(p("d/sub"), p("way")).unwrap();
            let mut j = Job::copy("t", vec![(p("d"), p("way/d"))], false);
            assert_eq!((run(&mut j), j.errors.len()), (None, 1));
            assert!(!p("d/sub/d").exists());
        }
    }

    #[test]
    fn filters_leave_out_names_and_folders() {
        let t = tempfile::tempdir().unwrap();
        let p = |n: &str| t.path().join(n);
        for f in ["a.txt", "b.bak", "tmp/c.txt", "deep/tmp/d.txt", "deep/e.txt", "only/f.bin"] {
            std::fs::create_dir_all(p("s").join(f).parent().unwrap()).unwrap();
            write(p("s").join(f), "x").unwrap();
        }
        let go = |only: &str, to: &str| {
            let plan = Plan { only: only.into(), ..Default::default() };
            let mut j = Job::copy_plan("t", vec![(p("s"), p(to))], false, plan);
            assert_eq!(run(&mut j), None);
            assert!(j.errors.is_empty());
            let mut all = Vec::new();
            walk(&p(to), &mut |q, dir| {
                let q = q.strip_prefix(p(to)).unwrap().to_string_lossy().replace('\\', "/");
                all.push(if dir { q + "/" } else { q });
            })
            .unwrap();
            all.sort();
            all.join(" ")
        };
        assert_eq!(go("*.txt *.bin | b* tmp\\", "1"), "/ a.txt deep/ deep/e.txt only/ only/f.bin");
        assert_eq!(go("*.txt|**\\ tmp/", "2"), "/ a.txt deep/ deep/e.txt");
        assert_eq!(go("|*.txt", "3"), "/ b.bak deep/ deep/tmp/ only/ only/f.bin tmp/");
    }

    /// Makes `at` a link to the folder `dir`, on Windows one that needs no special rights.
    fn link_to(dir: &Path, at: &Path) {
        #[cfg(unix)]
        std::os::unix::fs::symlink(dir, at).unwrap();
        #[cfg(windows)]
        assert!(crate::sys::quiet(Command::new("cmd").args(["/c", "mklink", "/J"]).arg(at).arg(dir))
            .stdout(std::process::Stdio::null())
            .status()
            .unwrap()
            .success());
    }

    #[test]
    fn deleting_asks_about_what_is_protected_and_stops_at_links() {
        let t = tempfile::tempdir().unwrap();
        let p = |n: &str| t.path().join(n);
        let make = || {
            std::fs::create_dir_all(p("d/sub")).unwrap();
            write(p("d/free"), "1").unwrap();
            let _ = write(p("d/sub/ro"), "2"); // the second time it is there, and protected
            set_attrs(&p("d/sub/ro"), [Some(true), None, None, None]).unwrap();
        };
        make();
        let del = || Job::delete("t", vec![p("d")], false);
        let mut j = del();
        assert_eq!(run(&mut j), Some(3));
        j.answer(true, false);
        assert_eq!((run(&mut j), j.ask.clone()), (Some(4), Some(p("d/sub/ro"))));
        j.answer(false, false);
        // what was left out stays with its folders, and that is no error
        assert_eq!((run(&mut j), j.errors.len()), (None, 0), "{:?}", j.errors);
        assert!(p("d/sub/ro").exists() && !p("d/free").exists());
        make();
        let mut j = del();
        (j.conf.ask_nonempty, j.conf.ask_readonly) = (false, false);
        assert_eq!((run(&mut j), p("d").exists()), (None, false));
        // a link goes, never what it leads to
        std::fs::create_dir_all(p("d")).unwrap();
        std::fs::create_dir_all(p("out")).unwrap();
        write(p("out/keep"), "k").unwrap();
        link_to(&p("out"), &p("d").join("link"));
        let mut j = del();
        j.conf.ask_nonempty = false;
        assert_eq!((run(&mut j), p("d").exists(), p("out/keep").exists()), (None, false, true), "{:?}", j.err_text);
    }

    /// Looks at the job until the thread has a run of its tasks, then no more: the thread goes on by itself. It can be
    /// done with them within that very look; then only `run_len`, which the end of a run sets, tells of it.
    fn beside(j: &mut Job, ready: impl Fn() -> bool) {
        while j.ahead == 0 && j.run_len == 0 {
            let done = j.step(Duration::from_millis(1));
            assert!((!done || j.run_len > 0) && j.ask.is_none(), "the window did it all");
        }
        let t = Instant::now();
        while !ready() {
            assert!(t.elapsed() < Duration::from_secs(20), "nothing goes on beside the window");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn many_are_deleted_beside_the_window_and_protected_ones_asked_about() {
        let t = tempfile::tempdir().unwrap();
        let p = |n: &str| t.path().join(n);
        let make = |locked: &[&str]| {
            std::fs::create_dir_all(p("d/sub")).unwrap();
            (0..60).for_each(|i| write(p(&format!("d/sub/{i}")), "x").unwrap());
            for n in locked {
                write(p(n), "x").unwrap();
                set_attrs(&p(n), [Some(true), None, None, None]).unwrap();
            }
            let mut j = Job::delete("t", vec![p("d")], false);
            j.conf.ask_nonempty = false;
            j
        };
        let mut j = make(&[]);
        beside(&mut j, || !p("d").exists());
        assert_eq!((run(&mut j), j.errors.len(), j.done()), (None, 0, j.total));
        // a yes is for one file, "all" for every one that is protected in the same way
        let mut j = make(&["d/sub/ro1", "d/sub/ro2", "d/sub/ro3"]);
        assert_eq!(run(&mut j), Some(4));
        let first = j.ask.clone().unwrap();
        j.answer(true, false);
        assert_eq!(run(&mut j), Some(4));
        assert!(!first.exists() && j.ask.as_ref().is_some_and(|a| *a != first && a.exists()));
        j.answer(true, true);
        assert_eq!((run(&mut j), p("d").exists()), (None, false));
    }

    #[test]
    fn an_archive_is_unpacked_beside_the_window() {
        let t = tempfile::tempdir().unwrap();
        let p = |n: &str| t.path().join(n);
        std::fs::create_dir_all(p("s/sub")).unwrap();
        (0..60).for_each(|i| write(p(&format!("s/sub/{i}")), format!("text {i}")).unwrap());
        let old = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
        set_mtime(&p("s/sub"), old).unwrap();
        crate::fsops::zip_up(&[p("s")], &p("s.zip"), 6);
        let unpack = |to: &str| Job::unpack("t", &p("s.zip"), "", None, &p(to)).unwrap();
        let mut j = unpack("a");
        beside(&mut j, || read_dir(p("a/s/sub")).is_ok_and(|d| d.count() == 60));
        assert_eq!((run(&mut j), j.errors.len(), j.done()), (None, 0, j.total));
        assert!(j.size.is_some_and(|(done, all)| done == all && all > 0));
        // the folder gets its time once its files are in it
        assert_eq!(std::fs::metadata(p("a/s/sub")).unwrap().modified().unwrap(), old);
        // what is in the way is asked about, the others go on
        std::fs::create_dir_all(p("b/s/sub")).unwrap();
        write(p("b/s/sub/30"), "mine").unwrap();
        write(p("b/s/sub/40"), "mine").unwrap();
        let mut j = unpack("b");
        assert_eq!(run(&mut j), Some(0));
        let first = j.ask.clone().unwrap();
        j.answer(true, false);
        assert_eq!(run(&mut j), Some(0));
        let second = j.ask.clone().unwrap();
        assert!(first != second && read(&first).unwrap().starts_with(b"text"));
        j.answer(false, false);
        assert_eq!((run(&mut j), read(&second).unwrap(), j.left_out), (None, b"mine".to_vec(), 1));
        assert_eq!(names(&p("b/s/sub")).len(), 60);
    }

    /// Once it is settled what becomes of files that are there, no file gets a thread (or a look of the window) of
    /// its own any more.
    #[test]
    fn what_is_decided_goes_on_in_one_run() {
        let t = tempfile::tempdir().unwrap();
        let p = |n: &str| t.path().join(n);
        const N: usize = 60;
        std::fs::create_dir_all(p("s")).unwrap();
        (0..N).for_each(|i| write(p(&format!("s/{i:02}")), "from the archive").unwrap());
        crate::fsops::zip_up(&[p("s")], &p("s.zip"), 6);
        // the rule, the answer to the first question; how many are new, left out, and there in the end
        let cases = [
            (0, Some(true), N, 0, N),
            (0, Some(false), 0, N, N),
            (1, None, N, 0, N),
            (2, None, 0, N, N),
            (3, None, N / 2, N / 2, N),
            (4, None, N, 0, 2 * N),
            (5, None, N, 0, 2 * N),
        ];
        for (over, answer, new, left, there) in cases {
            let _ = std::fs::remove_dir_all(p("to"));
            std::fs::create_dir_all(p("to/s")).unwrap();
            for i in 0..N {
                let f = p(&format!("to/s/{i:02}"));
                write(&f, "mine").unwrap();
                // every other one is older than its entry
                let day = Duration::from_secs(86400);
                let now = SystemTime::now();
                set_mtime(&f, if i % 2 == 0 { now - day } else { now + day }).unwrap();
            }
            let plan = Plan { over, paths: true, ..Default::default() };
            let mut j = Job::unpack_plan("t", &p("s.zip"), "", None, &p("to"), plan).unwrap();
            if let Some(yes) = answer {
                assert_eq!(run(&mut j), Some(0));
                j.answer(yes, true);
            }
            assert_eq!((run(&mut j), &j.errors), (None, &vec![]));
            let all = names(&p("to/s"));
            let fresh = all.iter().filter(|n| read(p("to/s").join(n)).unwrap() == b"from the archive").count();
            assert_eq!((fresh, j.left_out, all.len()), (new, left, there), "rule {over}");
            assert!(j.work.started < 8, "rule {over}: {} threads", j.work.started);
        }
        // a protected one among them is still asked about, whatever the rule says
        let locked = p("to/s/30");
        write(&locked, "mine").unwrap();
        set_attrs(&locked, [Some(true), None, None, None]).unwrap();
        let plan = Plan { over: 1, paths: true, ..Default::default() };
        let mut j = Job::unpack_plan("t", &p("s.zip"), "", None, &p("to"), plan).unwrap();
        assert_eq!((run(&mut j), j.ask.as_ref()), (Some(1), Some(&locked)));
        assert!(read(&locked).unwrap() == b"mine" && get_attrs(&locked)[0]);
        j.answer(true, false);
        assert_eq!((run(&mut j), read(&locked).unwrap()), (None, b"from the archive".to_vec()));
        // protected files: one question, then all of them go or stay
        for yes in [false, true] {
            std::fs::create_dir_all(p("d")).unwrap();
            for i in 0..N {
                let _ = write(p(&format!("d/{i:02}")), "x"); // the second time they are there
                set_attrs(&p(&format!("d/{i:02}")), [Some(true), None, None, None]).unwrap();
            }
            let mut j = Job::delete("t", vec![p("d")], false);
            j.conf.ask_nonempty = false;
            assert_eq!(run(&mut j), Some(4));
            j.answer(yes, true);
            assert_eq!((run(&mut j), &j.errors), (None, &vec![]));
            assert_eq!((p("d").exists(), j.left_out), (!yes, if yes { 0 } else { N + 1 }));
            assert!(j.work.started < 8, "{} threads", j.work.started);
        }
    }

    /// A link in the target folder leads nothing of the archive out of it, neither to a free place nor over a file.
    #[test]
    fn unpacking_never_writes_through_a_link() {
        let t = tempfile::tempdir().unwrap();
        let p = |n: &str| t.path().join(n);
        for d in ["s/sub", "to", "out"] {
            std::fs::create_dir_all(p(d)).unwrap();
        }
        for n in ["s/new", "s/old", "s/sub/deep"] {
            write(p(n), "from the archive").unwrap();
        }
        crate::fsops::zip_up(&[p("s")], &p("s.zip"), 6);
        write(p("out/old"), "mine").unwrap();
        link_to(&p("out"), &p("to").join("s"));
        // rule 1: everything is replaced
        let plan = Plan { over: 1, paths: true, ..Default::default() };
        let mut j = Job::unpack_plan("t", &p("s.zip"), "", None, &p("to"), plan).unwrap();
        assert_eq!(run(&mut j), None);
        assert_eq!((names(&p("out")), read(p("out/old")).unwrap()), (vec!["old".to_string()], b"mine".to_vec()));
        assert!(j.errors.iter().all(|e| e.ends_with(LINKED)), "{:?}", j.errors);
        for n in ["new", "old", "sub"] {
            let at = p("to").join("s").join(n).display().to_string();
            assert!(j.errors.iter().any(|e| e.starts_with(&at)), "{n}: {:?}", j.errors);
        }
    }

    #[test]
    fn what_changed_or_differs_is_no_finished_move() {
        let t = tempfile::tempdir().unwrap();
        let p = |n: &str| t.path().join(n);
        write(p("a"), "12345").unwrap();
        let md = std::fs::metadata(p("a")).unwrap();
        assert!(unchanged(&p("a"), &md).is_ok());
        write(p("a"), "123456").unwrap();
        assert!(unchanged(&p("a"), &md).is_err());
        // a move that has to copy (as between two drives), checked before the original goes
        let order = Order {
            src: p("a"),
            dst: p("b"),
            mv: true,
            replace: false,
            aside: false,
            add: 0,
            verify: true,
            rights: false,
            whole: false,
            block: 4096,
            sync: false,
            bare: false,
        };
        assert!(matches!(copy(&order, &Ctl::default()), Ok(Made::Done)));
        assert_eq!((names(t.path()), read(p("b")).unwrap()), (vec!["b".to_string()], b"123456".to_vec()));
        assert_eq!(say(true, &format!("x: {DIFFERS}")), "x: die Kopie weicht vom Original ab");
        assert_eq!(say(false, DIFFERS), DIFFERS);
    }

    #[test]
    fn errors_are_said_in_the_language_of_the_window() {
        let zip = "c:\\a.zip\ninvalid Zip archive: Could not find EOCD";
        assert_eq!(say(true, zip), "c:\\a.zip\nDas Archiv ist beschädigt oder keine ZIP-Datei.");
        assert_eq!(say(false, zip), "c:\\a.zip\nThe archive is damaged or not a ZIP file.");
        assert_eq!(say(true, "nothing to decode"), "In der Datei ist nichts zum Dekodieren");
        assert_eq!(say(true, "c:\\a.tar: damaged archive"), "c:\\a.tar: das Archiv ist beschädigt");
        assert_eq!(say(true, "unexpected reply: 550 no"), "Unerwartete Antwort des Servers: 550 no");
        // a file's name that reads like a message stays as it is
        assert_eq!(say(true, "cancelled.txt: weg"), "cancelled.txt: weg");
    }

    /// A message changed at its place, but not here, would come in English again.
    #[test]
    fn the_program_still_says_what_is_translated_here() {
        let me = include_str!("filejob.rs");
        let (head, tail) = (me.split("const DE:").next().unwrap(), me.split("fn say_line").nth(1).unwrap());
        let code = [
            head,
            tail.split("mod tests").next().unwrap(),
            include_str!("arcedit.rs"),
            include_str!("arcfmt.rs"),
            include_str!("clip.rs"),
            include_str!("cmpdlg.rs"),
            include_str!("fsops.rs"),
            include_str!("ftp.rs"),
            include_str!("ftp_transport.rs"),
            include_str!("ftpdlg.rs"),
            include_str!("ftplink.rs"),
            include_str!("main.rs"),
            include_str!("pack.rs"),
            include_str!("renamer.rs"),
            include_str!("sys.rs"),
            include_str!("tools.rs"),
            include_str!("viewer.rs"),
        ]
        .concat();
        for (en, _) in DE.iter().chain(&DE_ON) {
            assert!(code.contains(en), "nobody says {en:?} any more");
        }
    }

    #[test]
    fn a_run_of_many_files_stops_clean_at_an_error_and_a_cancel() {
        let t = tempfile::tempdir().unwrap();
        let p = |n: &str| t.path().join(n);
        const N: usize = 150;
        for i in 0..N {
            std::fs::create_dir_all(p(&format!("s/{}", i / 50))).unwrap();
            write(p(&format!("s/{}/{i}", i / 50)), format!("text {i}")).unwrap();
        }
        // every file is whole on at least one side, and nothing else lies about
        let whole = |to: &str| {
            let mut there = 0;
            for i in 0..N {
                let (a, b) = (read(p(&format!("s/{}/{i}", i / 50))), read(p(&format!("{to}/{}/{i}", i / 50))));
                let text = format!("text {i}").into_bytes();
                assert!(a.as_ref().is_ok_and(|a| *a == text) || b.as_ref().is_ok_and(|b| *b == text), "{i}");
                assert!(b.as_ref().is_err() || *b.as_ref().unwrap() == text, "{i}");
                there += b.is_ok() as usize;
            }
            walk(t.path(), &mut |q, _| assert!(!q.to_string_lossy().contains(".twin-"), "{}", q.display())).unwrap();
            there
        };
        // a cancel in the midst of it
        let mut j = Job::copy("t", vec![(p("s"), p("one"))], false);
        while j.done() < 10 {
            j.step(Duration::from_micros(100));
        }
        drop(j);
        assert!(whole("one") >= 5);
        // things in the way and a source that is gone: each is asked about, the others go on
        std::fs::create_dir_all(p("two/1")).unwrap();
        write(p("two/1/70"), "mine").unwrap();
        let mut j = Job::copy("t", vec![], true);
        j.unfold(list(&[(p("s"), p("two"))], Way::Move, "", &Ctl::default()).unwrap());
        let gone = p("s/2/120");
        std::fs::remove_file(&gone).unwrap();
        assert_eq!((run(&mut j), j.ask.clone()), (Some(0), Some(p("two/1/70"))));
        j.answer(false, false);
        assert_eq!(run(&mut j), Some(7));
        assert!(j.current.ends_with("120"), "{}", j.current);
        j.answer(false, false);
        assert_eq!((run(&mut j), j.errors.len()), (None, 1));
        assert_eq!((read(p("two/1/70")).unwrap(), names(&p("s/1"))), (b"mine".to_vec(), vec!["70".to_string()]));
        assert!(!p("s/0").exists() && !p("s/2").exists() && names(&p("two/2")).len() == 49);
    }

    /// `cargo test -- --ignored --nocapture small_files`: the time per file beside that of the system's own program.
    /// The window is played: it looks at the job for 12 ms, and paints in between.
    #[ignore = "a measurement"]
    #[test]
    fn small_files_against_the_systems_program() {
        const N: u32 = 5000;
        let t = tempfile::tempdir().unwrap();
        let p = |n: &str| t.path().join(n);
        for i in 0..N {
            let d = p(&format!("s/{}", i / 500));
            std::fs::create_dir_all(&d).unwrap();
            write(d.join(format!("{i}.txt")), vec![7; 2000]).unwrap();
        }
        let each = |t: Instant| t.elapsed() / N;
        for round in 0..2 {
            let now = Instant::now();
            let mut j = Job::copy("t", vec![(p("s"), p(&format!("own{round}")))], false);
            while !j.step(Duration::from_millis(12)) {
                std::thread::sleep(Duration::from_millis(if j.slow() { 40 } else { 4 }));
            }
            assert!(j.errors.is_empty());
            let own = each(now);
            let now = Instant::now();
            let mut c = if cfg!(windows) { Command::new("robocopy") } else { Command::new("cp") };
            c.args(if cfg!(windows) { ["/E", "/NFL"] } else { ["-r", "-p"] })
                .arg(p("s"))
                .arg(p(&format!("sys{round}")));
            c.stdout(std::process::Stdio::null()).status().unwrap();
            eprintln!("per file: {own:?}, the system's program {:?}", each(now));
        }
    }

    #[cfg(windows)]
    #[test]
    fn marks_streams_and_times_come_along() {
        let t = tempfile::tempdir().unwrap();
        come_along(t.path());
        // a path longer than the 260 characters Windows takes as it is
        let deep = t.path().join("deep\\".repeat(60));
        std::fs::create_dir_all(&deep).unwrap();
        come_along(&deep);
    }

    #[cfg(windows)]
    fn come_along(dir: &Path) {
        use std::os::windows::fs::{FileTimesExt, OpenOptionsExt};
        let p = |n: &str| dir.join(n);
        std::fs::create_dir(p("d")).unwrap();
        write(p("d/a.txt"), "main").unwrap();
        write(p("d/a.txt:note"), "beside").unwrap();
        let old = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
        for n in ["d/a.txt", "d"] {
            let f = std::fs::File::options().access_mode(0x100).custom_flags(0x0200_0000).open(p(n)).unwrap();
            f.set_times(std::fs::FileTimes::new().set_created(old).set_modified(old)).unwrap();
        }
        set_attrs(&p("d/a.txt"), [Some(true), Some(false), Some(true), None]).unwrap();
        set_attrs(&p("d"), [None, None, Some(true), None]).unwrap();
        let mut j = Job::copy("t", vec![(p("d"), p("e"))], false);
        assert_eq!(run(&mut j), None);
        let md = std::fs::metadata(p("e/a.txt")).unwrap();
        assert_eq!((md.created().unwrap(), md.modified().unwrap()), (old, old));
        assert_eq!(get_attrs(&p("e/a.txt")), [true, false, true, false]);
        assert_eq!(read(p("e/a.txt:note")).unwrap(), b"beside");
        assert!(get_attrs(&p("e"))[2] && std::fs::metadata(p("e")).unwrap().created().unwrap() == old);
        // a protected target is asked about although everything else is replaced, and stays as it was
        let plan = || Plan { over: 1, ..Default::default() };
        write(p("n"), "new").unwrap();
        let mut j = Job::copy_plan("t", vec![(p("n"), p("e/a.txt"))], true, plan());
        assert_eq!(run(&mut j), Some(1));
        j.answer(false, false);
        run(&mut j);
        assert_eq!(get_attrs(&p("e/a.txt")), [true, false, true, false]);
        let mut j = Job::copy_plan("t", vec![(p("n"), p("e/a.txt"))], true, plan());
        run(&mut j);
        j.answer(true, false);
        assert_eq!((run(&mut j), read(p("e/a.txt")).unwrap(), p("n").exists()), (None, b"new".to_vec(), false));
        // a write-protected original of a move that copies goes as well
        assert!(unlink(&p("d/a.txt")).is_ok());
        for n in ["d", "e"] {
            set_attrs(&p(n), [Some(false), None, Some(false), None]).unwrap();
        }
    }

    /// A move between two real drives, where the build folder and the temp folder lie on different ones.
    #[cfg(windows)]
    #[test]
    fn a_move_to_another_drive_takes_everything_along() {
        let here = Path::new(env!("CARGO_MANIFEST_DIR")).join("target");
        let (Ok(a), b) = (tempfile::tempdir_in(here), tempfile::tempdir().unwrap()) else { return };
        if same_dev(a.path(), b.path()) {
            return;
        }
        let (s, d) = (a.path().join("s"), b.path().join("d"));
        std::fs::create_dir_all(s.join("sub")).unwrap();
        write(s.join("sub/x"), vec![1; 300 << 10]).unwrap();
        write(s.join("sub/x:note"), "beside").unwrap();
        set_attrs(&s.join("sub/x"), [Some(true), None, Some(true), None]).unwrap();
        let mut j = Job::copy("t", vec![(s.clone(), d.clone())], true);
        j.conf.verify = true;
        assert_eq!((run(&mut j), &j.errors), (None, &vec![]), "{}", j.err_text);
        assert!(!s.exists());
        assert_eq!(
            (read(d.join("sub/x")).unwrap().len(), read(d.join("sub/x:note")).unwrap()),
            (300 << 10, b"beside".to_vec())
        );
        assert_eq!(get_attrs(&d.join("sub/x")), [true, true, true, false]);
        set_attrs(&d.join("sub/x"), [Some(false), None, None, None]).unwrap();
    }

    /// A move between two real drives: the memory drive and the one with the temp folder.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_move_to_another_drive_takes_everything_along() {
        use std::ffi::{c_char, c_int, c_void, CString};
        use std::os::unix::{ffi::OsStrExt, fs::symlink, fs::PermissionsExt};
        extern "C" {
            fn setxattr(p: *const c_char, n: *const c_char, v: *const c_void, size: usize, flags: c_int) -> c_int;
            fn getxattr(p: *const c_char, n: *const c_char, v: *mut c_void, size: usize) -> isize;
        }
        let _one = crate::e2e::SHM.lock().unwrap_or_else(|e| e.into_inner());
        let (Ok(a), b) = (tempfile::tempdir_in("/dev/shm"), tempfile::tempdir().unwrap()) else { return };
        if same_dev(a.path(), b.path()) {
            return;
        }
        let (s, d) = (a.path().join("s"), b.path().join("d"));
        std::fs::create_dir_all(s.join("sub")).unwrap();
        write(s.join("sub/run.sh"), vec![1; 300 << 10]).unwrap();
        std::fs::set_permissions(s.join("sub/run.sh"), std::fs::Permissions::from_mode(0o750)).unwrap();
        symlink("run.sh", s.join("sub/link")).unwrap();
        symlink("nowhere", s.join("dead")).unwrap();
        let c = |p: &Path| CString::new(p.as_os_str().as_bytes()).unwrap();
        // SAFETY: all strings end with a zero, the sizes are those of the buffers
        let marked = unsafe {
            setxattr(c(&s.join("sub/run.sh")).as_ptr(), c"user.note".as_ptr(), b"hello".as_ptr().cast(), 5, 0) == 0
        };
        let mut j = Job::copy("t", vec![(s.clone(), d.clone())], true);
        j.conf.verify = true;
        assert_eq!((run(&mut j), &j.errors), (None, &vec![]), "{}", j.err_text);
        assert!(!s.exists() && names(a.path()).is_empty());
        assert_eq!(read(d.join("sub/link")).unwrap(), vec![1; 300 << 10]);
        assert_eq!(std::fs::metadata(d.join("sub/run.sh")).unwrap().permissions().mode() & 0o777, 0o750);
        assert_eq!(std::fs::read_link(d.join("dead")).unwrap(), Path::new("nowhere"));
        if marked {
            let mut v = [0u8; 5];
            // SAFETY: as above
            let n =
                unsafe { getxattr(c(&d.join("sub/run.sh")).as_ptr(), c"user.note".as_ptr(), v.as_mut_ptr().cast(), 5) };
            assert_eq!((n, &v), (5, b"hello"));
        } else {
            eprintln!("this drive takes no extended attributes");
        }
    }
}
