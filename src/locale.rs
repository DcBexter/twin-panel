//! How the system writes numbers and dates.
use super::mech;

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
