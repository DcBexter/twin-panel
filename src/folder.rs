//! The one folder with everything the program keeps: `%APPDATA%\TwinPanel`, on Linux `~/.config/twin-panel`.
//! Versions before 0.4.0 had their files in several places, those before `JSON` kept the settings as lines in
//! `twin-panel.conf`; all of that comes over at the start.
use super::{conf_path, fsops, renamer, startargs, thumbs, Path, PathBuf};
use rust_bausteine::settings::{self, Problem};
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::sync::{Mutex, OnceLock, PoisonError};
use std::{fs, io, time::SystemTime};

/// The settings of the versions before `JSON`.
const LINES: &str = "twin-panel.conf";
/// The first version that keeps all its files in this folder.
const ONE_FOLDER: &str = "0.4.0";
/// The first version with `settings.json`: the feature release after 0.6.0.
pub const JSON: &str = "0.7.0";
/// Lines that stand once. All others, such as tabs and buttons, can repeat, and their order counts.
const ONCE: [&str; 17] = [
    "lang", "hidden", "left", "right", "mode0", "mode1", "cols0", "cols1", "vmode0", "vmode1", "sort0", "sort1",
    "focus0", "focus1", "vertical", "pos", "maxed",
];

/// Why the settings of the version before did not come over. They must not count as old once new ones are saved.
static STUCK: OnceLock<String> = OnceLock::new();
/// The lines of this window when it last read or wrote each file. What differs from them was changed in this window.
static OWN: Mutex<BTreeMap<PathBuf, String>> = Mutex::new(BTreeMap::new());

fn var(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).map(PathBuf::from).filter(|p| p.is_absolute())
}

/// The settings file, when the start named no other.
pub fn usual() -> Option<PathBuf> {
    Some(settings::folder("TwinPanel", "twin-panel")?.join("settings.json"))
}

/// The settings as JSON. The program itself works with lines, `key=value`.
fn to_json(lines: &str) -> Value {
    let (mut all, mut set, mut free, mut list) = (Map::new(), Map::new(), Map::new(), Vec::new());
    for (k, v) in lines.lines().filter_map(|l| l.split_once('=')) {
        if let Some(k) = k.strip_prefix("set.") {
            set.insert(k.into(), v.into());
        } else if let Some(k) = k.strip_prefix("free.") {
            free.insert(k.into(), v.into());
        } else if ONCE.contains(&k) {
            all.insert(k.into(), v.into());
        } else {
            list.push(Value::Object(Map::from_iter([(k.to_string(), v.into())])));
        }
    }
    for (k, v) in [("set", Value::Object(set)), ("free", Value::Object(free)), ("list", Value::Array(list))] {
        all.insert(k.into(), v);
    }
    Value::Object(all)
}

/// The lines in a settings file, be it JSON or from a version before. None: it is damaged.
fn to_lines(file: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(file).ok().filter(|t| !t.contains('\0'))?;
    if !text.trim_start().starts_with('{') {
        return Some(text.into());
    }
    let Value::Object(mut all) = serde_json::from_str(text).ok()? else { return None };
    let mut take = |k: &str| all.remove(k);
    let (set, free, list) = (take("set"), take("free"), take("list"));
    let mut out = String::new();
    let mut put = |head: &str, part: Option<Value>| {
        for (k, v) in part.iter().filter_map(Value::as_object).flatten() {
            // someone who edits the file may leave out the quotes
            let v = match v {
                Value::String(s) => s.replace(['\n', '\r'], " "),
                Value::Bool(on) => (*on as u8).to_string(),
                v => v.to_string(),
            };
            out += &format!("{head}{k}={v}\n");
        }
    };
    put("", Some(Value::Object(all)));
    put("set.", set);
    put("free.", free);
    if let Some(Value::Array(list)) = list {
        list.into_iter().for_each(|l| put("", Some(l)));
    }
    Some(out)
}

/// The lines of the settings, none at the first start.
pub fn read(file: &Path) -> Result<String, Problem> {
    if let Some(e) = STUCK.get().filter(|_| startargs::SETTINGS.get().is_none()) {
        return Err(Problem::Unreadable(io::Error::other(e.as_str())));
    }
    OWN.lock().unwrap_or_else(PoisonError::into_inner).remove(file);
    Ok(settings::load_with(file, to_lines)?.unwrap_or_default())
}

/// The same before there is a window that could tell of a problem: `read` finds it again.
pub fn peek(file: &Path) -> String {
    fs::read(file).ok().and_then(|b| to_lines(&b)).unwrap_or_default()
}

/// A file named without a folder lies beside the settings; those of earlier versions may still be one folder above.
pub fn beside(name: impl AsRef<Path>) -> Option<PathBuf> {
    let here = conf_path()?.with_file_name(name.as_ref());
    let above = here.parent()?.parent().map(|p| p.join(name.as_ref()));
    Some(above.filter(|p| startargs::SETTINGS.get().is_none() && !here.exists() && p.is_file()).unwrap_or(here))
}

/// Where the versions before 0.4.0 have their settings.
fn scattered() -> Option<PathBuf> {
    // they looked into ~/.config first, whatever the variable says
    let home = fsops::home().unwrap_or_default().join(".config").join(LINES);
    let base = usual()?.parent()?.with_file_name(LINES);
    Some(if cfg!(not(windows)) && home.exists() { home } else { base })
}

/// The files of the versions before, each with its place now; the settings come first.
fn pairs() -> Option<Vec<(PathBuf, PathBuf)>> {
    let new = usual()?;
    let (conf, lines) = (scattered()?, new.with_file_name(LINES));
    let home = fsops::home().unwrap_or_default();
    let lists = var("LOCALAPPDATA").map_or(home.join(".local/share/twin-panel"), |l| l.join("TwinPanel"));
    let undo = conf.with_file_name(renamer::UNDO_FILE);
    let mut v = vec![(if lines.exists() { lines } else { conf }, new.clone())];
    // another program could have a file of this name there
    if fs::read_to_string(&undo).map_or(!undo.exists(), |t| t.starts_with(renamer::UNDO_HEAD)) {
        v.push((undo, new.with_file_name(renamer::UNDO_FILE)));
    }
    v.push((lists.join("twin-panel.often"), new.with_file_name("twin-panel.often")));
    Some(v)
}

fn time(p: &Path) -> Option<SystemTime> {
    fs::metadata(p).ok()?.modified().ok()
}

/// A complete copy, or none at all; it keeps the time of the file.
fn copy(from: &Path, to: &Path) -> io::Result<()> {
    make(to.parent().ok_or(io::ErrorKind::NotFound)?)?;
    let bytes = settings::load_with(from, |b| Some(b.to_vec())).map_err(io::Error::other)?;
    settings::write(to, &bytes.ok_or(io::ErrorKind::NotFound)?)?;
    if let Some(t) = time(from) {
        fs::File::options().write(true).open(to)?.set_modified(t)?;
    }
    Ok(())
}

/// Lines that only make sense together: the tabs, a button bar, the records "name.0", "name.1" of a list.
fn part(line: &str) -> &str {
    let key = line.split('=').next().unwrap_or_default();
    match key.rsplit_once('.') {
        _ if key.starts_with("tab") => "tab",
        _ if matches!(key, "barset" | "btn") => "bar",
        Some((list, n)) if key.starts_with("free.") && n.parse::<u32>().is_ok() => list,
        _ => key,
    }
}

/// The lines of this window, and those of the file wherever this window changed nothing since `before`.
// ponytail: the servers count as one part, so of two windows that both add one the last wins; merge them line by line
// if that ever hurts
fn merge(before: &str, own: &str, file: &str) -> String {
    let [before, own, file] = [before, own, file].map(|lines| {
        let mut parts = BTreeMap::<&str, Vec<&str>>::new();
        lines.lines().for_each(|l| parts.entry(part(l)).or_default().push(l));
        parts
    });
    let changed = |k: &str| own.get(k) != before.get(k);
    let mine = own.iter().filter(|(k, _)| changed(k));
    let theirs = file.iter().filter(|(k, _)| !changed(k));
    mine.chain(theirs).flat_map(|(_, lines)| lines).map(|l| format!("{l}\n")).collect()
}

/// The window starts with these lines of the file.
pub fn started(file: &Path, lines: String) {
    OWN.lock().unwrap_or_else(PoisonError::into_inner).insert(file.into(), lines);
}

/// Writes the lines of the settings: a crash in between leaves those before, never half a file. What another window has
/// saved in the meantime stays, unless it was changed here too.
pub fn save(file: &Path, lines: &str) -> io::Result<()> {
    if let Some(e) = STUCK.get().filter(|_| startargs::SETTINGS.get().is_none()) {
        return Err(io::Error::other(e.as_str()));
    }
    let mut own = OWN.lock().unwrap_or_else(PoisonError::into_inner);
    let now = own.get(file).zip(fs::read(file).ok().and_then(|b| to_lines(&b)));
    let all = now.map(|(before, now)| merge(before, lines, &now));
    settings::save(file, &to_json(all.as_deref().unwrap_or(lines)))?;
    own.insert(file.into(), lines.into());
    Ok(())
}

/// The folder belongs to the person alone.
fn make(dir: &Path) -> io::Result<()> {
    let mut b = fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
    b.recursive(true).create(dir)
}

/// Brings the files over. The old ones stay until this version has saved its settings once: until then the version
/// before can come back and must find them. True = they are gone, and what is left of the old places can go too.
fn take(pairs: &[(PathBuf, PathBuf)]) -> io::Result<bool> {
    let Some((old, new)) = pairs.first() else { return Ok(false) };
    let mut settled = time(new).is_some_and(|n| time(old).is_none_or(|o| n > o));
    for (n, (old, new)) in pairs.iter().enumerate() {
        // a version before ran in between: its file is the newer one
        if time(old).is_some_and(|o| time(new).is_none_or(|n| o > n)) {
            match copy(old, new) {
                Err(e) if n == 0 => return Err(e),
                // the next start tries again
                Err(_) => settled = false,
                Ok(()) => {}
            }
        }
    }
    if settled {
        for (old, _) in pairs.iter().filter(|p| p.0.is_file()) {
            fs::remove_file(old)?;
        }
    }
    Ok(settled)
}

/// Once at the start, before the settings are read. Whatever fails leaves the old files where they are.
pub fn arrive() {
    if startargs::SETTINGS.get().is_some() {
        return;
    }
    let (Some(pairs), Some(dir)) = (pairs(), usual().and_then(|p| p.parent().map(Path::to_path_buf))) else { return };
    let _ = make(&dir);
    match take(&pairs) {
        Ok(true) => {}
        Ok(false) => return,
        Err(e) => {
            let _ = STUCK.set(format!("{}: {e}", pairs[0].0.display()));
            return;
        }
    }
    backups(pairs[0].0.parent(), &dir);
    // where the often used folders and the thumbnails were
    let mut old: Vec<_> = pairs.last().and_then(|p| p.0.parent()).map(Path::to_path_buf).into_iter().collect();
    if cfg!(not(windows)) {
        let cache = var("XDG_CACHE_HOME").or_else(|| Some(fsops::home()?.join(".cache")));
        old.extend(cache.iter().flat_map(|c| [c.join("TwinPanel"), c.join("twin-panel")]));
    }
    std::thread::spawn(move || old.iter().for_each(|d| thumbs::clear_store(d)));
}

/// The copies made before an import: "twin-panel_2026-12-23_170000.conf".
fn backups(from: Option<&Path>, to: &Path) {
    let ours = |n: &str| n.starts_with("twin-panel_") && (n.ends_with(".conf") || n.ends_with(".ftp"));
    for e in from.and_then(|d| fs::read_dir(d).ok()).into_iter().flatten().flatten() {
        let new = to.join(e.file_name());
        if ours(&e.file_name().to_string_lossy()) && !new.exists() {
            let _ = fs::rename(e.path(), new);
        }
    }
}

/// Before `version`, one without `settings.json`, starts: it finds its files where and how it looks for them.
pub fn leave(version: &str) -> io::Result<()> {
    let back = |new: &Path, old: &Path| match fs::read(new) {
        Ok(b) => settings::write(old, to_lines(&b).ok_or(io::ErrorKind::InvalidData)?.as_bytes()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    };
    if let Some(f) = startargs::SERVERS.get() {
        back(f, f)?;
    }
    if let Some(f) = startargs::SETTINGS.get() {
        return back(f, f);
    }
    let new = usual().ok_or(io::ErrorKind::NotFound)?;
    let lines = new.with_file_name(LINES);
    if !rust_bausteine::update::is_newer(ONE_FOLDER, version) {
        return back(&new, &lines);
    }
    back(&new, &scattered().ok_or(io::ErrorKind::NotFound)?)?;
    // the version writes to the old place: what lies here would come over in its stead later
    if lines.exists() {
        fs::remove_file(lines)?;
    }
    for (old, new) in pairs().unwrap_or_default().iter().skip(1) {
        if new.is_file() {
            copy(new, old)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn the_files_come_over_and_the_old_ones_go_after_the_first_save() {
        let t = tempfile::tempdir().unwrap();
        let p = |n: &str| t.path().join(n);
        let pairs = [(p("a.conf"), p("in/a.conf")), (p("undo"), p("in/undo")), (p("none"), p("in/none"))];
        let at = |f: &Path, secs: u64| {
            let when = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000 + secs);
            fs::File::options().write(true).open(f).unwrap().set_modified(when).unwrap();
        };
        let read = |n: &str| fs::read_to_string(p(n)).unwrap();
        assert!(!take(&pairs).unwrap());
        for (n, text) in [("a.conf", "one"), ("undo", "u")] {
            fs::write(p(n), text).unwrap();
            at(&p(n), 0);
        }
        // the first start, and a second one without a save between them: the old ones stay
        for _ in 0..2 {
            assert!(!take(&pairs).unwrap());
            assert!(read("in/a.conf") == "one" && read("in/undo") == "u" && read("a.conf") == "one");
        }
        // the version before ran again
        fs::write(p("a.conf"), "two").unwrap();
        at(&p("a.conf"), 10);
        assert!(!take(&pairs).unwrap() && read("in/a.conf") == "two");
        // saved here
        fs::write(p("in/a.conf"), "three").unwrap();
        at(&p("in/a.conf"), 20);
        assert!(take(&pairs).unwrap());
        assert!(read("in/a.conf") == "three" && read("in/undo") == "u");
        assert!(!p("a.conf").exists() && !p("undo").exists() && !p("in/none").exists());
    }

    #[test]
    fn json_holds_every_line_and_the_order_of_those_that_repeat() {
        let lines = "lang=en\nleft=C:\\a=b\npos=1,2,3,4\nset.a.b=\"x\"\nset.c=1\nfree.k=v=w\ntab0=C:\\\ntabx0=1\tA\ntab0=D:\\\nftp=T\th\t21\nbtn=0\nbtn=0\n";
        let json = serde_json::to_vec_pretty(&to_json(lines)).unwrap();
        assert_eq!(to_lines(&json).unwrap(), lines);
        // from a version before, and written by hand
        assert_eq!(to_lines(lines.as_bytes()).unwrap(), lines);
        assert_eq!(to_lines(br#" {"hidden": true, "set": {"n": 7}, "list": 3}"#).unwrap(), "hidden=1\nset.n=7\n");
        for bad in [&b"{\"lang\": "[..], b"lang=\xff", b"\0\0\0"] {
            assert_eq!(to_lines(bad), None);
        }
    }

    #[test]
    fn two_windows_keep_what_the_other_one_saved() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        let start = "lang=de\npos=1\nset.a=1\nfree.cols.0=x\ntab0=A\ntabx0=1\nftp=one\nftp=two\n";
        fs::write(&file, serde_json::to_vec(&to_json(start)).unwrap()).unwrap();
        started(&file, start.into());
        // the other window: a server more and one less, a setting changed, one new, one back to its default
        let other = "lang=de\npos=1\nset.b=2\nfree.cols.0=x\nfree.cols.1=y\ntab0=A\ntabx0=1\nftp=two\nftp=three\n";
        fs::write(&file, serde_json::to_vec(&to_json(other)).unwrap()).unwrap();
        // this one moved its window, opened a tab, dropped the columns
        let here = "lang=de\npos=2\nset.a=1\ntab0=A\ntabx0=1\ntab0=B\nftp=one\nftp=two\n";
        let want = "lang=de\npos=2\nset.b=2\nftp=two\nftp=three\ntab0=A\ntabx0=1\ntab0=B\n";
        let sorted = |lines: &str| {
            let mut all: Vec<_> = lines.lines().map(String::from).collect();
            all.sort_by_key(|l| part(l).to_string());
            all
        };
        for _ in 0..2 {
            save(&file, here).unwrap();
            assert_eq!(sorted(&to_lines(&fs::read(&file).unwrap()).unwrap()), sorted(want));
        }
    }

    /// Forth and back between the versions, in a process with folders of its own.
    #[test]
    fn settings_come_over_from_every_version_and_go_back() {
        const HERE: &str = "TWIN_PANEL_FOLDER_TEST";
        let Some(root) = var(HERE) else {
            let root = tempfile::tempdir().unwrap();
            let mut again = std::process::Command::new(std::env::current_exe().unwrap());
            again.args(["--exact", "folder::tests::settings_come_over_from_every_version_and_go_back", "--nocapture"]);
            for v in ["APPDATA", "XDG_CONFIG_HOME", "HOME", "USERPROFILE", HERE] {
                again.env(v, root.path());
            }
            // the old thumbnails there are cleared away
            for v in ["LOCALAPPDATA", "XDG_CACHE_HOME"] {
                again.env(v, root.path().join("local"));
            }
            let out = again.output().unwrap();
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
            return;
        };
        let new = usual().unwrap();
        assert!(new.starts_with(&root));
        let (lines, old) = (new.with_file_name(LINES), root.join(LINES));
        // files written one right after the other can have the same time
        let write = |f: &Path, text: &str, secs: u64| {
            fs::write(f, text).unwrap();
            let when = SystemTime::now() - Duration::from_secs(1000 - secs);
            fs::File::options().write(true).open(f).unwrap().set_modified(when).unwrap();
        };
        let now = || read(&new).unwrap();
        for (n, from) in [(0, &old), (100, &lines)] {
            write(from, &format!("lang=en\ntab0={n}\n"), n);
            arrive();
            assert_eq!((now(), from.exists()), (format!("lang=en\ntab0={n}\n"), true));
            save(&new, "lang=de\n").unwrap();
            assert!(fs::read_to_string(&new).unwrap().starts_with('{'));
            arrive();
            assert_eq!((now().as_str(), from.exists()), ("lang=de\n", false));
            fs::remove_file(&new).unwrap();
        }
        save(&new, "lang=en\nset.a=1\n").unwrap();
        leave("0.6.0").unwrap();
        assert_eq!((fs::read_to_string(&lines).unwrap().as_str(), old.exists()), ("lang=en\nset.a=1\n", false));
        leave("0.3.0").unwrap();
        assert_eq!((fs::read_to_string(&old).unwrap().as_str(), lines.exists()), ("lang=en\nset.a=1\n", false));
        // what cannot come over is neither forgotten nor replaced
        fs::remove_file(&old).unwrap();
        fs::remove_file(&new).unwrap();
        fs::create_dir(&lines).unwrap();
        arrive();
        assert!(matches!(read(&new), Err(Problem::Unreadable(_))));
        assert!(save(&new, "lang=de\n").is_err() && !new.exists());
    }

    #[test]
    fn copies_of_an_import_move_and_nothing_else() {
        let t = tempfile::tempdir().unwrap();
        let p = |n: &str| t.path().join(n);
        fs::create_dir(p("in")).unwrap();
        for n in ["twin-panel_2026-12-23_170000.conf", "twin-panel_x.txt", "other.conf"] {
            fs::write(p(n), "").unwrap();
        }
        backups(Some(t.path()), &p("in"));
        assert!(p("in/twin-panel_2026-12-23_170000.conf").exists() && p("twin-panel_x.txt").exists());
        assert!(p("other.conf").exists() && !p("twin-panel_2026-12-23_170000.conf").exists());
    }
}
