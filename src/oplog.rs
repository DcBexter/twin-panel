//! The log of file operations, as the settings page "Protokoll" asks for it, and how logs are opened.
use super::{Mutex, Path, PathBuf};
use crate::raw::Raw;
use std::fs;
use std::io::Write;

/// Settings page "Protokoll".
#[derive(Clone, PartialEq, Default, Debug)]
pub struct LogConf {
    pub file: PathBuf,
    /// copy/move, delete, folders made or removed, archives, what happens on a server
    pub kinds: [bool; 5],
    /// done, failed, skipped
    pub results: [bool; 3],
    /// 0 never, 1 a new file each day, 2 a new file above `max_kb`
    pub rotate: u8,
    pub max_kb: u64,
    /// old log files kept; 0 = all
    pub keep: usize,
}

static LOG: Mutex<Option<LogConf>> = Mutex::new(None);

pub fn log_set(c: Option<LogConf>) {
    if let Ok(mut g) = LOG.lock() {
        *g = c;
    }
}

/// One line for the log, when the settings ask for this kind (0 copy/move, 1 delete, 2 folders,
/// 3 archives, 4 servers) and result (0 done, 1 failed, 2 skipped).
pub fn log(kind: usize, result: usize, text: &str) {
    let Ok(g) = LOG.lock() else { return };
    if let Some(c) = g.as_ref().filter(|c| c.kinds[kind] && c.results[result]) {
        // a log that cannot be written must not stop the copy
        let _ = append(c, chrono::Local::now().naive_local(), result, text);
    }
}

/// The old log files next to `file`: "name_YYYYMMDD-hhmmss.ext", oldest first.
fn rotated(file: &Path) -> Vec<PathBuf> {
    let (stem, ext) = (
        file.file_stem().unwrap_or_default().to_string_lossy().to_string() + "_",
        file.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default(),
    );
    let mut v: Vec<PathBuf> = fs::read_dir(file.parent().unwrap_or(Path::new(".")))
        .map(|rd| rd.flatten().map(|e| e.path()).collect())
        .unwrap_or_default();
    v.retain(|p| {
        let n = p.file_name().unwrap_or_default().text();
        n.strip_prefix(&stem).and_then(|n| n.strip_suffix(&ext)).is_some_and(|mid| {
            // only names this program made itself are ever removed
            mid.len() == 15 && mid.bytes().enumerate().all(|(i, b)| if i == 8 { b == b'-' } else { b.is_ascii_digit() })
        })
    });
    v.sort();
    v
}

// estimated: the line layout ("date time: text") and the names of rotated files are this program's own.
fn append(c: &LogConf, now: chrono::NaiveDateTime, result: usize, text: &str) -> std::io::Result<()> {
    if let Ok(m) = fs::metadata(&c.file) {
        let day = |t: std::time::SystemTime| chrono::DateTime::<chrono::Local>::from(t).date_naive();
        let due = match c.rotate {
            1 => m.modified().is_ok_and(|t| day(t) != now.date()),
            2 => m.len() > c.max_kb * 1024,
            _ => false,
        };
        if due {
            let mut to = c.file.clone();
            let ext = c.file.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
            to.set_file_name(format!(
                "{}_{}{ext}",
                c.file.file_stem().unwrap_or_default().to_string_lossy(),
                now.format("%Y%m%d-%H%M%S")
            ));
            fs::rename(&c.file, to)?;
            let old = rotated(&c.file);
            if c.keep > 0 && old.len() > c.keep {
                for p in &old[..old.len() - c.keep] {
                    let _ = fs::remove_file(p);
                }
            }
        }
    }
    let mut f = open_log(&c.file)?;
    let mark = ["", "Error: ", "Skipped: "][result];
    writeln!(f, "{}: {mark}{text}", now.format("%d.%m.%Y %H:%M:%S"))
}

/// Opens a log to write at its end. A new one is for this user's eyes only. In a folder that belongs to everybody
/// (`/tmp`) that goes for an old one too, and what somebody else put there under its name, file or link, is not touched.
pub fn open_log(file: &Path) -> std::io::Result<fs::File> {
    let mut how = fs::OpenOptions::new();
    how.create(true).append(true);
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
        how.mode(0o600);
        // the sticky bit marks the folders of everybody
        if file.parent().and_then(|d| fs::metadata(d).ok()).is_some_and(|m| m.mode() & 0o1000 != 0) {
            let f = how.custom_flags(libc::O_NOFOLLOW).open(file)?;
            let m = f.metadata()?;
            // SAFETY: the call takes nothing and cannot fail
            if m.uid() != unsafe { libc::geteuid() } {
                return Err(std::io::ErrorKind::PermissionDenied.into());
            }
            if m.mode() & 0o077 != 0 {
                f.set_permissions(fs::Permissions::from_mode(0o600))?;
            }
            return Ok(f);
        }
    }
    how.open(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logs_lie_in_the_temp_folder_from_the_start() {
        let s = crate::conf::Settings::default();
        for (key, name) in [("log.datei", "twinpanel.log"), ("ftp.logdatei", "twinpanel-ftp.log")] {
            let file = PathBuf::from(crate::address::expand(s.get(key)));
            assert!(file.file_name() == Some(name.as_ref()) && file.parent().unwrap().is_dir(), "{}", file.display());
        }
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn logs_are_for_this_user_only() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let t = tempfile::tempdir().unwrap();
        let p = |n: &str| t.path().join(n);
        let rights = |n: &str, m: u32| fs::set_permissions(p(n), fs::Permissions::from_mode(m)).unwrap();
        let mode = |n: &str| fs::metadata(p(n)).unwrap().permissions().mode() & 0o777;
        for d in ["mine", "all"] {
            fs::create_dir(p(d)).unwrap();
            open_log(&p(d).join("new")).unwrap();
            assert_eq!(mode(&format!("{d}/new")), 0o600);
            fs::write(p(d).join("old"), "x").unwrap();
            rights(&format!("{d}/old"), 0o644);
            symlink(p("mine/old"), p(d).join("link")).unwrap();
        }
        rights("all", 0o1777);
        // a folder for everybody: an old log is closed to the others, a link is not followed
        open_log(&p("all/old")).unwrap();
        assert_eq!((mode("all/old"), open_log(&p("all/link")).is_err()), (0o600, true));
        // anywhere else the person's own choice stands
        open_log(&p("mine/link")).unwrap();
        assert_eq!(mode("mine/old"), 0o644);
    }

    #[test]
    fn log_lines_and_rotation() {
        let dir = std::env::temp_dir().join(format!("twinpanel-log-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let c =
            LogConf { file: dir.join("ops.log"), kinds: [true; 5], results: [true; 3], rotate: 2, max_kb: 0, keep: 1 };
        let at = |s: u32| chrono::NaiveDate::from_ymd_opt(2026, 1, 2).unwrap().and_hms_opt(3, 4, s).unwrap();
        append(&c, at(1), 0, "Copy: a -> b").unwrap();
        assert_eq!(fs::read_to_string(&c.file).unwrap(), "02.01.2026 03:04:01: Copy: a -> b\n");
        // every further line finds a file above the limit: it is moved away, and only one old file stays
        fs::write(dir.join("ops_keep.log"), "x").unwrap();
        append(&c, at(2), 1, "Delete: a").unwrap();
        append(&c, at(3), 2, "Copy: c").unwrap();
        assert_eq!(fs::read_to_string(&c.file).unwrap(), "02.01.2026 03:04:03: Skipped: Copy: c\n");
        assert_eq!(rotated(&c.file), vec![dir.join("ops_20260102-030403.log")]);
        assert!(dir.join("ops_keep.log").exists());
        fs::remove_dir_all(&dir).unwrap();
    }
}
