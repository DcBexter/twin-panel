//! Settings that reach outside the lists: the operation log, the ignore list, the system's
//! number and date format, environment variables in paths, and "only one running copy".
use super::{mech, Mutex, Path, PathBuf};
use crate::raw::{At, Raw};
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

/// Ignore list: an entry with a path separator is held against the whole path, any other against the name.
pub fn ignored(list: &[String], dir: &Path, name: &str) -> bool {
    let norm = |s: &str| s.replace('\\', "/");
    list.iter().map(|l| l.trim()).filter(|l| !l.is_empty()).any(|l| {
        if l.contains(['\\', '/']) {
            mech::wild_one(&norm(l), &norm(&dir.at(name).to_string_lossy()))
        } else {
            mech::wild_one(l, name)
        }
    })
}

/// "%NAME%" becomes the environment variable of that name; unknown names stay as they are.
pub fn expand(s: &str) -> String {
    let (mut out, mut rest) = (String::new(), s);
    while let Some((head, tail)) = rest.split_once('%') {
        out += head;
        let var = tail.split_once('%').and_then(|(name, after)| {
            let temp = name.eq_ignore_ascii_case("TEMP") || name.eq_ignore_ascii_case("TMP");
            std::env::var(name)
                .ok()
                .or_else(|| {
                    temp.then(|| std::env::temp_dir().to_string_lossy().trim_end_matches(['\\', '/']).to_string())
                })
                .map(|v| (v, after))
        });
        match var {
            Some((v, after)) => {
                out += &v;
                rest = after;
            }
            None => {
                out.push('%');
                rest = tail;
            }
        }
    }
    out + rest
}

/// How the system writes numbers and dates ("<Standard>" on the page "Formate").
#[cfg(all(windows, not(test)))]
pub fn sys_fmt() -> mech::Fmt {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetLocaleInfoEx(name: *const u16, kind: u32, out: *mut u16, len: i32) -> i32;
    }
    static F: std::sync::OnceLock<mech::Fmt> = std::sync::OnceLock::new();
    *F.get_or_init(|| {
        let get = |kind: u32| {
            let mut b = [0u16; 16];
            // SAFETY: null = the user's own locale, and the buffer has the 16 places given
            let n = unsafe { GetLocaleInfoEx(std::ptr::null(), kind, b.as_mut_ptr(), 16) };
            String::from_utf16_lossy(&b[..(n.clamp(1, 16) - 1) as usize])
        };
        // the list font has no narrow or fixed spaces
        let ch = |kind: u32, d: char| get(kind).chars().next().map_or(d, |c| if c.is_whitespace() { ' ' } else { c });
        let d = mech::Fmt::default();
        mech::Fmt {
            thousands: ch(0x0F, d.thousands),
            decimal: ch(0x0E, d.decimal),
            date_sep: ch(0x1D, d.date_sep),
            time_sep: ch(0x1E, d.time_sep),
            // LOCALE_IDATE: 0 month-day-year, 1 day-month-year, 2 year-month-day
            order: match get(0x21).as_str() {
                "0" => 1,
                "2" => 2,
                _ => 0,
            },
            ..d
        }
    })
}

/// Outside Windows the system's look comes from the locale variables: LC_NUMERIC for numbers, LC_TIME for dates.
#[cfg(not(all(windows, not(test))))]
pub fn sys_fmt() -> mech::Fmt {
    let loc = |cat: &str| {
        ["LC_ALL", cat, "LANG"].iter().find_map(|k| std::env::var(k).ok().filter(|v| !v.is_empty())).unwrap_or_default()
    };
    let (num, time) = (loc("LC_NUMERIC"), loc("LC_TIME"));
    let f = fmt_from_locale(&num, &time);
    #[cfg(all(unix, not(target_os = "macos")))]
    return fmt_from_system(&num, &time, f);
    #[cfg(any(windows, target_os = "macos"))]
    f
}

/// What the C library knows about the two locales; a locale that is not installed keeps the look `f`.
#[cfg(all(unix, not(target_os = "macos")))]
fn fmt_from_system(num: &str, time: &str, mut f: mech::Fmt) -> mech::Fmt {
    // the plain C locale is no wish for American dates
    let ask = |name: &str, items: [libc::nl_item; 2]| {
        let name =
            std::ffi::CString::new(name).ok().filter(|_| !["", "C", "POSIX", "C.UTF-8", "C.utf8"].contains(&name))?;
        // SAFETY: the texts belong to the locale and are copied before it is freed
        unsafe {
            let l = libc::newlocale(libc::LC_ALL_MASK, name.as_ptr(), std::ptr::null_mut());
            if l.is_null() {
                return None;
            }
            let text =
                items.map(|i| std::ffi::CStr::from_ptr(libc::nl_langinfo_l(i, l)).to_string_lossy().into_owned());
            libc::freelocale(l);
            Some(text)
        }
    };
    if let Some([dec, sep]) = ask(num, [libc::RADIXCHAR, libc::THOUSEP]) {
        // the list font has no narrow or fixed spaces
        let ch = |s: &str| s.chars().next().map(|c| if c.is_whitespace() { ' ' } else { c });
        f.decimal = ch(&dec).unwrap_or(f.decimal);
        f.thousands = ch(&sep).unwrap_or(' ');
    }
    if let Some([date, clock]) = ask(time, [libc::D_FMT, libc::T_FMT]) {
        (f.order, f.date_sep) = date_look(&date).unwrap_or((f.order, f.date_sep));
        f.h12 = clock.contains("%r") || clock.contains("%I");
    }
    f
}

/// Order and separator of a C date format: "%d.%m.%Y", "%m/%d/%y", "%F".
#[cfg(all(unix, not(target_os = "macos")))]
fn date_look(fmt: &str) -> Option<(u8, char)> {
    let fmt = fmt.replace("%F", "%Y-%m-%d").replace("%D", "%m/%d/%y").replace(['-', '_'], "-");
    let at = |c: [&str; 2]| c.iter().find_map(|c| fmt.find(c));
    let (d, m, y) = (at(["%d", "%e"])?, at(["%m", "%b"])?, at(["%Y", "%y"])?);
    let order = if y < m { 2 } else { (m < d) as u8 };
    let sep = fmt[d.min(m).min(y) + 2..].chars().next().filter(|c| "./- ".contains(*c))?;
    Some((order, sep))
}

/// The look for a numbers locale and a time locale ("de_DE.UTF-8" style). C, POSIX and unknown ones keep the default.
// ponytail: a few languages and the US and UK date orders; the rest keeps the German look
#[cfg(not(all(windows, not(test))))]
fn fmt_from_locale(num: &str, time: &str) -> mech::Fmt {
    let mut f = mech::Fmt::default();
    match num.get(..2).unwrap_or_default().to_ascii_lowercase().as_str() {
        "en" | "ja" | "zh" | "ko" => (f.thousands, f.decimal) = (',', '.'),
        "fr" => (f.thousands, f.decimal) = (' ', ','),
        _ => {}
    }
    match time.get(..5).unwrap_or_default().to_ascii_lowercase().as_str() {
        "en_us" => (f.order, f.date_sep, f.h12) = (1, '/', true),
        "en_gb" => (f.order, f.date_sep) = (0, '/'),
        _ => {}
    }
    f
}

#[cfg(all(test, not(all(windows, not(test)))))]
mod locale_tests {
    use super::*;

    #[test]
    fn us_english_numbers_and_dates() {
        let f = fmt_from_locale("en_US.UTF-8", "en_US.UTF-8");
        assert_eq!((f.thousands, f.decimal, f.order, f.date_sep, f.h12), (',', '.', 1, '/', true));
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            let looks = ["%d.%m.%Y", "%m/%d/%Y", "%F", "%d/%m/%y", "%Y年%m月%d日"].map(date_look);
            assert_eq!(looks, [Some((0, '.')), Some((1, '/')), Some((2, '-')), Some((0, '/')), None]);
        }
        // C and unknown locales keep the German look
        assert_eq!(fmt_from_locale("C", "POSIX"), mech::Fmt::default());
    }
}

/// Takes the "one running copy" lock. `Err(true)`: another copy holds it; `Err(false)`: there is no lock
/// to take here, which stands in nobody's way. The file must stay open.
pub fn only_copy() -> Result<fs::File, bool> {
    let f = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(std::env::temp_dir().join("twinpanel.lock"))
        .map_err(|_| false)?;
    match f.try_lock() {
        Ok(()) => Ok(f),
        Err(e) => Err(matches!(e, fs::TryLockError::WouldBlock)),
    }
}

/// Brings the window of the copy that is already running to the front.
#[cfg(any(windows, target_os = "macos"))]
pub fn show_other() {
    // ponytail: Windows only; on macOS the second copy just ends
    #[cfg(windows)]
    {
        #[link(name = "user32")]
        extern "system" {
            fn FindWindowW(class: *const u16, title: *const u16) -> isize;
            fn IsIconic(w: isize) -> i32;
            fn ShowWindow(w: isize, how: i32) -> i32;
            fn SetForegroundWindow(w: isize) -> i32;
        }
        let title: Vec<u16> = "Twin Panel\0".encode_utf16().collect();
        // SAFETY: the title ends with 0; a window closed in between makes the calls after it fail, no more
        unsafe {
            let w = FindWindowW(std::ptr::null(), title.as_ptr());
            if w != 0 {
                if IsIconic(w) != 0 {
                    ShowWindow(w, 9);
                }
                SetForegroundWindow(w);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ignore_list_names_and_paths() {
        let list = vec!["*.bak".to_string(), "".into(), "c:/work/secret*".into()];
        assert!(ignored(&list, Path::new("c:/x"), "a.BAK"));
        assert!(ignored(&list, Path::new("c:/work"), "Secret.txt"));
        assert!(!ignored(&list, Path::new("c:/else"), "secret.txt"));
        assert!(!ignored(&[], Path::new("c:/x"), "a.bak"));
    }

    #[test]
    fn variables_in_paths() {
        std::env::set_var("TWIN_PANEL_T", "v");
        assert_eq!(expand("a%TWIN_PANEL_T%b%"), "avb%");
        assert_eq!(expand("100% %NO_SUCH_VAR_HERE%"), "100% %NO_SUCH_VAR_HERE%");
        assert!(!expand("%TEMP%").contains('%'));
    }

    #[test]
    fn logs_lie_in_the_temp_folder_from_the_start() {
        let s = crate::conf::Settings::default();
        for (key, name) in [("log.datei", "twinpanel.log"), ("ftp.logdatei", "twinpanel-ftp.log")] {
            let file = PathBuf::from(expand(s.get(key)));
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
