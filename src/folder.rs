//! The one folder with everything the program keeps: `%APPDATA%\TwinPanel`, on Linux `~/.config/twin-panel`.
//! Versions before 0.4.0 had their files in several places; those come over at the start.
use super::{conf_path, fsops, renamer, startargs, thumbs, Path, PathBuf};
use std::{fs, io, time::SystemTime};

const CONF: &str = "twin-panel.conf";
/// The first version that looks here.
pub const SINCE: &str = "0.4.0";

fn var(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).map(PathBuf::from).filter(|p| p.is_absolute())
}

/// Where the folder lies.
fn base() -> Option<PathBuf> {
    match var("APPDATA") {
        Some(a) => Some(a),
        None => var("XDG_CONFIG_HOME").or_else(|| Some(fsops::home()?.join(".config"))),
    }
}

/// The settings file, when the start named no other.
pub fn usual() -> Option<PathBuf> {
    Some(base()?.join(if cfg!(windows) { "TwinPanel" } else { "twin-panel" }).join(CONF))
}

/// A file named without a folder lies beside the settings; those of earlier versions may still be one folder above.
pub fn beside(name: impl AsRef<Path>) -> Option<PathBuf> {
    let here = conf_path()?.with_file_name(name.as_ref());
    let above = here.parent()?.parent().map(|p| p.join(name.as_ref()));
    Some(above.filter(|p| startargs::SETTINGS.get().is_none() && !here.exists() && p.is_file()).unwrap_or(here))
}

/// The files of the versions before, each with its place now; the settings come first.
fn pairs() -> Option<Vec<(PathBuf, PathBuf)>> {
    let new = usual()?;
    let home = fsops::home().unwrap_or_default();
    // they looked into ~/.config first, whatever the variable says
    let conf = [home.join(".config").join(CONF), base()?.join(CONF)];
    let conf = conf.into_iter().find(|p| cfg!(not(windows)) && p.exists()).or(Some(base()?.join(CONF)))?;
    let lists = var("LOCALAPPDATA").map_or(home.join(".local/share/twin-panel"), |l| l.join("TwinPanel"));
    let mut v = vec![(conf.clone(), new.clone())];
    let undo = conf.with_file_name(renamer::UNDO_FILE);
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
    let dir = to.parent().ok_or(io::ErrorKind::NotFound)?;
    make(dir)?;
    let part = tempfile::NamedTempFile::new_in(dir)?;
    io::copy(&mut fs::File::open(from)?, &mut part.as_file())?;
    if let Some(t) = time(from) {
        part.as_file().set_modified(t)?;
    }
    part.persist(to).map_err(|e| e.error)?;
    Ok(())
}

/// Writes the settings: a crash in between leaves those before, never half a file.
pub fn save(file: &Path, text: &str) -> io::Result<()> {
    // a link stays one
    let file = fs::canonicalize(file).unwrap_or_else(|_| file.to_path_buf());
    let whole = || -> io::Result<()> {
        let mut part = tempfile::NamedTempFile::new_in(file.parent().ok_or(io::ErrorKind::NotFound)?)?;
        io::Write::write_all(&mut part, text.as_bytes())?;
        part.persist(&file).map_err(|e| e.error)?;
        Ok(())
    };
    whole().or_else(|e| match e.kind() {
        // no new file is allowed there, but this one may be written
        io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem => fs::write(&file, text),
        // a full disk would leave an empty file
        _ => Err(e),
    })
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
    let settled = time(new).is_some_and(|n| time(old).is_none_or(|o| n > o));
    for (old, new) in pairs {
        // a version before ran in between: its file is the newer one
        if time(old).is_some_and(|o| time(new).is_none_or(|n| o > n)) {
            copy(old, new)?;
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
    if !take(&pairs).unwrap_or(false) {
        return;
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

/// Before a version from before `SINCE` starts: it finds its files where it looks for them.
pub fn leave() -> io::Result<()> {
    if startargs::SETTINGS.get().is_some() {
        return Ok(());
    }
    for (old, new) in pairs().unwrap_or_default() {
        if new.is_file() {
            copy(&new, &old)?;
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
