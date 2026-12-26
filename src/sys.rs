//! What differs per system: special places, shortcuts, the system's own windows.
use std::io;
#[cfg(windows)]
use std::path::{Component, Prefix};
use std::path::{Path, PathBuf};
use std::process::Command;

#[cfg(windows)]
#[link(name = "shell32")]
extern "system" {
    pub(crate) fn ShellExecuteW(
        hwnd: isize,
        verb: *const u16,
        file: *const u16,
        params: *const u16,
        dir: *const u16,
        show: i32,
    ) -> isize;
    fn SHObjectProperties(hwnd: isize, kind: u32, name: *const u16, page: *const u16) -> i32;
    fn SHFileOperationW(op: *mut ShFileOp) -> i32;
    fn SHCreateItemFromParsingName(
        path: *const u16,
        ctx: *mut std::ffi::c_void,
        iid: *const Guid,
        out: *mut *mut std::ffi::c_void,
    ) -> i32;
}

#[cfg(windows)]
#[link(name = "ole32")]
extern "system" {
    fn CoInitializeEx(reserved: *mut std::ffi::c_void, kind: u32) -> i32;
}

#[cfg(windows)]
#[link(name = "gdi32")]
extern "system" {
    fn GetObjectW(h: isize, size: i32, out: *mut Bmp) -> i32;
    fn GetDIBits(dc: isize, bmp: isize, start: u32, lines: u32, bits: *mut u8, info: *mut BmpInfo, usage: u32) -> i32;
    fn DeleteObject(h: isize) -> i32;
}

#[cfg(windows)]
#[link(name = "user32")]
extern "system" {
    fn GetDC(hwnd: isize) -> isize;
    fn ReleaseDC(hwnd: isize, dc: isize) -> i32;
    fn MonitorFromPoint(at: Point, or: u32) -> isize;
}

#[cfg(windows)]
#[repr(C)]
struct Point(i32, i32);

#[cfg(windows)]
#[link(name = "user32")]
extern "system" {
    fn MapVirtualKeyW(code: u32, kind: u32) -> u32;
}

/// Libraries (DLLs) come only from Windows itself, not from beside the program: in the folder for downloads anybody could
/// have put one there. Call it first in `main`; `build.rs` does the same for those that are loaded before. Extensions of
/// other programs in the context menu still find what lies beside them: COM loads those with a search path of their own.
#[cfg(windows)]
pub fn libraries_only_from_the_system() {
    #[link(name = "kernel32")]
    extern "system" {
        fn SetDefaultDllDirectories(from: u32) -> i32;
    }
    const SYSTEM32: u32 = 0x800;
    // SAFETY: takes only a number. Should it fail, everything goes on as without it
    unsafe { SetDefaultDllDirectories(SYSTEM32) };
}

/// What the key with the virtual number `vk` types on the keyboard in use, and its place (scan code).
#[cfg(windows)]
pub fn key_place(vk: u32) -> (Option<char>, u32) {
    // SAFETY: plain numbers in and out; 2 = to the character (the highest bit marks an accent), 0 = to the scan code
    let (c, place) = unsafe { (MapVirtualKeyW(vk, 2), MapVirtualKeyW(vk, 0)) };
    (char::from_u32(c).filter(|c| *c != '\0'), place)
}

/// Elsewhere there is no such number: the key is taken for the one of a US keyboard.
#[cfg(not(windows))]
pub fn key_place(vk: u32) -> (Option<char>, u32) {
    let us = [
        (0xBA, ';'),
        (0xBB, '='),
        (0xBC, ','),
        (0xBD, '-'),
        (0xBE, '.'),
        (0xBF, '/'),
        (0xC0, '`'),
        (0xDB, '['),
        (0xDC, '\\'),
        (0xDD, ']'),
        (0xDE, '\''),
    ];
    (us.iter().find(|k| k.0 == vk).map(|k| k.1), 0)
}

/// Whether the title bar of a window at `x`, `y` (in points, `k` pixels each) can be reached on a screen that is there.
/// Elsewhere than on Windows the desktop itself brings a lost window back.
pub fn on_screen(x: f32, y: f32, k: f32) -> bool {
    #[cfg(windows)]
    {
        let at = Point(((x + 60.0) * k) as i32, ((y + 12.0) * k) as i32);
        // SAFETY: takes a point by value and only looks at the screens; 0 = none of them holds it
        unsafe { MonitorFromPoint(at, 0) != 0 }
    }
    #[cfg(not(windows))]
    {
        x.is_finite() && y.is_finite() && k > 0.0
    }
}

#[cfg(windows)]
#[repr(C)]
struct Guid(u32, u16, u16, [u8; 8]);

/// SIZE
#[cfg(windows)]
#[repr(C)]
struct Size {
    cx: i32,
    cy: i32,
}

/// BITMAP
#[cfg(windows)]
#[repr(C)]
struct Bmp {
    kind: i32,
    w: i32,
    h: i32,
    stride: i32,
    planes: u16,
    bits: u16,
    data: *mut std::ffi::c_void,
}

/// BITMAPINFOHEADER, with room for the three colour masks some drivers write behind it
#[cfg(windows)]
#[repr(C)]
struct BmpInfo {
    size: u32,
    w: i32,
    h: i32,
    planes: u16,
    bits: u16,
    compression: u32,
    image: u32,
    ppm: [i32; 2],
    colors: [u32; 2],
    masks: [u32; 3],
}

/// SHFILEOPSTRUCTW; the 32-bit system packs it.
#[cfg(windows)]
#[cfg_attr(target_pointer_width = "32", repr(C, packed))]
#[cfg_attr(not(target_pointer_width = "32"), repr(C))]
struct ShFileOp {
    hwnd: isize,
    func: u32,
    from: *const u16,
    to: *const u16,
    flags: u16,
    aborted: i32,
    map: *mut std::ffi::c_void,
    title: *const u16,
}

#[cfg(windows)]
#[link(name = "mpr")]
extern "system" {
    fn WNetGetConnectionW(local: *const u16, remote: *mut u16, len: *mut u32) -> u32;
}

#[cfg(windows)]
#[link(name = "kernel32")]
extern "system" {
    fn MultiByteToWideChar(cp: u32, flags: u32, src: *const u8, n: i32, dst: *mut u16, cap: i32) -> i32;
    fn WideCharToMultiByte(
        cp: u32,
        flags: u32,
        src: *const u16,
        n: i32,
        dst: *mut u8,
        cap: i32,
        def: *const u8,
        used: *mut i32,
    ) -> i32;
    fn GetACP() -> u32;
    #[cfg_attr(test, allow(dead_code))]
    fn GetOEMCP() -> u32;
    fn LocalFree(mem: *mut std::ffi::c_void) -> *mut std::ffi::c_void;
    fn GetDriveTypeW(root: *const u16) -> u32;
    fn GetShortPathNameW(long: *const u16, short: *mut u16, cap: u32) -> u32;
}

/// The text as the system reads it: UTF-16 with a 0 at its end.
#[cfg(windows)]
pub(crate) fn wide(s: impl AsRef<std::ffi::OsStr>) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    s.as_ref().encode_wide().chain([0]).collect()
}

/// A path for calls that work on files. Without `\\?\` in front they end at 260 characters, unless both Windows and the
/// program allow more; the standard library puts it there by itself. Not for the shell, which does not know it.
#[cfg(windows)]
pub(crate) fn long(p: &Path) -> PathBuf {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    // as the standard library: a folder has to leave room for a file name of the form 8.3
    if p.as_os_str().encode_wide().count() < 248 {
        return p.to_path_buf();
    }
    // behind `\\?\` nothing is resolved any more, neither `/` nor `..`; a path that has it already stays as it is
    let Ok(full) = std::path::absolute(p) else { return p.to_path_buf() };
    let (front, skip) = match full.components().next() {
        Some(Component::Prefix(x)) if matches!(x.kind(), Prefix::Disk(_)) => (r"\\?\", 0),
        Some(Component::Prefix(x)) if matches!(x.kind(), Prefix::UNC(..)) => (r"\\?\UNC\", 2),
        _ => return full,
    };
    let all: Vec<u16> = front.encode_utf16().chain(full.as_os_str().encode_wide().skip(skip)).collect();
    std::ffi::OsString::from_wide(&all).into()
}

/// `long` as the system reads it.
#[cfg(windows)]
pub(crate) fn wide_path(p: &Path) -> Vec<u16> {
    wide(long(p))
}

/// A window of Windows itself with an error or just a text, for when there is none of this program.
#[cfg(windows)]
pub fn message(title: &str, text: &str, error: bool) {
    #[link(name = "user32")]
    extern "system" {
        fn MessageBoxW(owner: isize, text: *const u16, title: *const u16, kind: u32) -> i32;
    }
    const ICON_ERROR: u32 = 0x10;
    const ICON_INFORMATION: u32 = 0x40;
    let icon = if error { ICON_ERROR } else { ICON_INFORMATION };
    // SAFETY: both texts end with 0 and live until the window is closed
    unsafe { MessageBoxW(0, wide(text).as_ptr(), wide(title).as_ptr(), icon) };
}

fn no() -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported, "not available on this system")
}

/// The system's file manager deletes for good: without questions and without windows of its own. Windows only.
pub fn shell_delete(path: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        // the shell reads only backslashes as separators, and a list of names ends with a second zero
        let list: Vec<u16> = wide(path).into_iter().map(|c| if c == 47 { 92 } else { c }).chain([0]).collect();
        let mut op = ShFileOp {
            hwnd: 0,
            func: 3,
            from: list.as_ptr(),
            to: std::ptr::null(),
            // silent, yes to all, folders made without asking, no error windows
            flags: 0x4 | 0x10 | 0x200 | 0x400,
            aborted: 0,
            map: std::ptr::null_mut(),
            title: std::ptr::null(),
        };
        // SAFETY: `list` ends with two zeros and lives as long as `op`, the pointers left null are optional
        let code = unsafe { SHFileOperationW(&mut op) };
        let aborted = op.aborted;
        if code != 0 || aborted != 0 {
            return Err(io::Error::other(format!("the system's file routine failed (code {code})")));
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        Err(no())
    }
}

/// Whether the path lies on a drive that can be taken out (a USB stick).
/// ponytail: macOS does not tell; there a "*" in the list of drives covers them
pub fn removable(p: &Path) -> bool {
    #[cfg(windows)]
    {
        // SAFETY: the name ends with a zero and lives until the call is over
        p.ancestors().last().is_some_and(|root| unsafe { GetDriveTypeW(wide(root).as_ptr()) } == 2)
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    return crate::disks::device_kind(p).0;
    #[cfg(target_os = "macos")]
    {
        let _ = p;
        false
    }
}

/// Whether the drive with this root is a hard disk built in.
/// ponytail: Linux reads the removable flag of the disk, macOS counts every drive as fixed
pub fn fixed(root: &Path) -> bool {
    #[cfg(windows)]
    {
        // SAFETY: the name ends with a zero and lives until the call is over
        unsafe { GetDriveTypeW(wide(root).as_ptr()) == 3 }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    return !crate::disks::device_kind(root).0;
    #[cfg(target_os = "macos")]
    {
        let _ = root;
        true
    }
}

/// Whether the drive with this root is one for discs (CD, DVD).
/// ponytail: macOS does not tell
pub fn optical(root: &Path) -> bool {
    #[cfg(windows)]
    {
        // SAFETY: the name ends with a zero and lives until the call is over
        unsafe { GetDriveTypeW(wide(root).as_ptr()) == 5 }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    return crate::disks::device_kind(root).1;
    #[cfg(target_os = "macos")]
    {
        let _ = root;
        false
    }
}

/// The small picture the system's file manager shows for a file, at most `size` points wide and
/// high: width, height, and the points as red, green, blue, alpha. None when it has only an icon.
/// ponytail: a picture with see-through parts comes with its colours already dimmed by them
#[cfg(windows)]
pub fn shell_thumb(path: &Path, size: u32) -> Option<(u32, u32, Vec<u8>)> {
    // 8 = a thumbnail or nothing, never the icon of the file type
    shell_image(path, size, 8)
}

/// The same with the system's own choice: 4 = the icon only.
#[cfg(windows)]
pub fn shell_image(path: &Path, size: u32, kind: u32) -> Option<(u32, u32, Vec<u8>)> {
    use std::ffi::c_void;
    type GetImage = unsafe extern "system" fn(*mut c_void, Size, u32, *mut isize) -> i32;
    type Release = unsafe extern "system" fn(*mut c_void) -> u32;
    // once per thread; 0 = the kind that needs no message loop while a call waits
    thread_local!(static COM: i32 =
        // SAFETY: the reserved pointer has to be null; on a thread already set up otherwise the call only fails
        unsafe { CoInitializeEx(std::ptr::null_mut(), 0) });
    COM.with(|_| ());
    // IShellItemImageFactory
    let iid = Guid(0xbcc1_8b79, 0xba16, 0x442f, [0x80, 0xc4, 0x8a, 0x59, 0xc3, 0x0c, 0x46, 0x3b]);
    let name: Vec<u16> = wide(path).into_iter().map(|c| if c == 47 { 92 } else { c }).collect();
    let mut item: *mut c_void = std::ptr::null_mut();
    // SAFETY: the name ends with 0; the object's table of functions begins with QueryInterface,
    // AddRef, Release, GetImage; the bitmap is ours to delete; the buffer holds w * h points of 4 bytes
    unsafe {
        if SHCreateItemFromParsingName(name.as_ptr(), std::ptr::null_mut(), &iid, &mut item) < 0 || item.is_null() {
            return None;
        }
        let table = *(item as *const *const usize);
        let get: GetImage = std::mem::transmute(*table.add(3));
        let release: Release = std::mem::transmute(*table.add(2));
        let mut bmp = 0isize;
        let hr = get(item, Size { cx: size as i32, cy: size as i32 }, kind, &mut bmp);
        release(item);
        if hr < 0 || bmp == 0 {
            return None;
        }
        bitmap_px(bmp)
    }
}

/// Symbol `n` of a program or library, counted from 0; a negative number names the symbol by its own number.
#[cfg(windows)]
pub fn icon_at(path: &Path, n: i32, size: i32) -> Option<(u32, u32, Vec<u8>)> {
    let name: [u16; 260] = {
        let mut full = [0u16; 260];
        let w = wide(path);
        full.get_mut(..w.len())?.copy_from_slice(&w);
        full
    };
    let (mut icon, mut id) = (0isize, 0u32);
    // SAFETY: the name fills its 260 places and ends with 0; one symbol is asked for and destroyed again,
    // both bitmaps of its description are ours to delete (bitmap_px deletes the colours)
    unsafe {
        if PrivateExtractIconsW(name.as_ptr(), n, size, size, &mut icon, &mut id, 1, 0) != 1 || icon == 0 {
            return None;
        }
        let mut info: IconInfo = std::mem::zeroed();
        let ok = GetIconInfo(icon, &mut info) != 0;
        DestroyIcon(icon);
        if !ok || info.color == 0 {
            return None;
        }
        DeleteObject(info.mask);
        bitmap_px(info.color)
    }
}

/// ICONINFO
#[cfg(windows)]
#[repr(C)]
struct IconInfo {
    icon: i32,
    x: u32,
    y: u32,
    mask: isize,
    color: isize,
}

#[cfg(windows)]
#[link(name = "user32")]
extern "system" {
    fn PrivateExtractIconsW(
        file: *const u16,
        n: i32,
        cx: i32,
        cy: i32,
        icons: *mut isize,
        ids: *mut u32,
        count: u32,
        flags: u32,
    ) -> u32;
    fn GetIconInfo(icon: isize, info: *mut IconInfo) -> i32;
    fn DestroyIcon(icon: isize) -> i32;
}

/// The points of a bitmap as red-green-blue with the see-through part; the bitmap is deleted.
#[cfg(windows)]
unsafe fn bitmap_px(bmp: isize) -> Option<(u32, u32, Vec<u8>)> {
    // SAFETY: the caller hands over a bitmap that is its own; the buffer holds w * h points of 4 bytes
    unsafe {
        let mut b: Bmp = std::mem::zeroed();
        GetObjectW(bmp, std::mem::size_of::<Bmp>() as i32, &mut b);
        let (w, h) = (b.w.max(0) as u32, b.h.unsigned_abs());
        let mut px = vec![0u8; w as usize * h as usize * 4];
        // lines from the top, 32 bits a point
        let mut info = BmpInfo { size: 40, w: w as i32, h: -(h as i32), planes: 1, bits: 32, ..std::mem::zeroed() };
        let dc = GetDC(0);
        let lines = GetDIBits(dc, bmp, 0, h, px.as_mut_ptr(), &mut info, 0);
        ReleaseDC(0, dc);
        DeleteObject(bmp);
        if w == 0 || h == 0 || lines != h as i32 {
            return None;
        }
        // blue-green-red becomes red-green-blue; a picture without see-through parts may have zeros for them
        let clear = px.as_chunks::<4>().0.iter().all(|p| p[3] == 0);
        for p in px.as_chunks_mut::<4>().0 {
            p.swap(0, 2);
            if clear {
                p[3] = 255;
            }
        }
        Some((w, h, px))
    }
}

/// Lets the system open `file` with one of its verbs ("open", "runasuser", ...).
/// `show` 1 shows its window, 0 hides it.
#[cfg(windows)]
pub(crate) fn shell(verb: &str, file: impl AsRef<std::ffi::OsStr>, show: i32) -> io::Result<()> {
    let (v, f) = (wide(verb), wide(file));
    // SAFETY: both strings end with 0 and live through the call
    let r = unsafe { ShellExecuteW(0, v.as_ptr(), f.as_ptr(), std::ptr::null(), std::ptr::null(), show) };
    if r > 32 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// The way `verb` a file type offers ("print", "edit"); a verb the system does not have for it is an error.
/// ponytail: only Windows names such ways, elsewhere the file just opens
pub fn open_verb(p: &Path, verb: &str) -> io::Result<()> {
    #[cfg(windows)]
    return shell(verb, p, 1);
    #[cfg(not(windows))]
    {
        let _ = verb;
        open::that_detached(p)
    }
}

/// A program that runs unseen.
pub fn quiet(c: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000);
    }
    c
}

/// A program that runs unseen and hands back what it printed.
pub fn output(c: &mut Command) -> io::Result<String> {
    let o = quiet(c).output()?;
    #[cfg(unix)]
    let text = crate::raw::Raw::text(<std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(&o.stdout));
    #[cfg(windows)]
    let text = String::from_utf8_lossy(&o.stdout);
    let text = text.trim().to_string();
    if o.status.success() || !text.is_empty() {
        Ok(text)
    } else {
        Err(io::Error::other(String::from_utf8_lossy(&o.stderr).trim().to_string()))
    }
}

/// A file the system would run as a program.
pub fn is_program(p: &Path) -> bool {
    #[cfg(windows)]
    {
        let ext = p.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase);
        matches!(ext.as_deref(), Some("exe" | "com" | "bat" | "cmd" | "pif"))
    }
    #[cfg(not(windows))]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }
}

/// Special places: 0 control panel, 1 fonts, 2 network, 3 printers, 4 recycle bin, 6 computer management.
/// `Some` is a folder the panel can show; `None` means the system opened its own window.
pub fn place(kind: u8) -> io::Result<Option<PathBuf>> {
    #[cfg(windows)]
    {
        let explorer = |s: &str| Command::new("explorer.exe").arg(s).spawn().map(|_| None);
        match kind {
            0 => explorer("shell:ControlPanelFolder"),
            1 => Ok(Some(PathBuf::from(std::env::var_os("WINDIR").unwrap_or("C:\\Windows".into())).join("Fonts"))),
            2 => explorer("shell:NetworkPlacesFolder"),
            3 => explorer("shell:PrintersFolder"),
            4 => explorer("shell:RecycleBinFolder"),
            6 => shell("open", "compmgmt.msc", 1).map(|_| None),
            _ => Err(no()),
        }
    }
    #[cfg(target_os = "macos")]
    {
        let open = |a: &[&str]| Command::new("open").args(a).spawn().map(|_| None);
        let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
        match kind {
            0 => open(&["-b", "com.apple.systempreferences"]),
            1 => Ok(Some("/Library/Fonts".into())),
            2 => Ok(Some("/Volumes".into())),
            3 => open(&["http://localhost:631/printers"]),
            4 => Ok(Some(home.join(".Trash"))),
            6 => open(&["-a", "Activity Monitor"]),
            _ => Err(no()),
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        use crate::lnx::{on_path, start};
        let open = |s: &str| start(Command::new("xdg-open").arg(s)).map(|_| None);
        let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
        match kind {
            0 => ["gnome-control-center", "systemsettings", "xfce4-settings-manager"]
                .iter()
                .find_map(|p| on_path(p))
                .ok_or_else(no)
                .and_then(|p| start(&mut Command::new(p)))
                .map(|_| None),
            1 => Ok(Some("/usr/share/fonts".into())),
            3 => open("http://localhost:631/printers"),
            4 => Ok(Some(home.join(".local/share/Trash/files"))),
            _ => Err(no()),
        }
    }
}

/// Files of this computer that somebody on the network has open.
pub fn open_files() -> io::Result<String> {
    #[cfg(windows)]
    return output(Command::new("openfiles").args(["/query", "/fo", "table"]));
    #[cfg(not(windows))]
    return output(Command::new("sh").args(["-c", "smbstatus -L 2>&1 || lsof -i 2>&1"]));
}

/// A link to `target` at the path `link`: 0 symbolic with the full path, 1 symbolic with the path from the link on,
/// 2 a hard link. Never replaces a file.
#[cfg(not(windows))]
pub fn link(target: &Path, link: &Path, how: usize) -> io::Result<()> {
    match how {
        0 => std::os::unix::fs::symlink(target, link),
        1 => std::os::unix::fs::symlink(relative(target, link)?, link),
        _ => std::fs::hard_link(target, link),
    }
}

/// The path that leads from the folder of `link` to `target`. Links in both paths are followed first: ".." goes up
/// from the real folder, not from the one a link stands for.
#[cfg(not(windows))]
fn relative(target: &Path, link: &Path) -> io::Result<PathBuf> {
    let real = |p: &Path| p.parent().unwrap_or(p).canonicalize();
    let (to, from) = (real(target)?.join(target.file_name().unwrap_or_default()), real(link)?);
    let same = to.components().zip(from.components()).take_while(|(a, b)| a == b).count();
    let up = from.components().skip(same).map(|_| std::path::Component::ParentDir);
    Ok(up.chain(to.components().skip(same)).collect())
}

/// A shortcut (a .lnk file) to `target` at the path `link`. Never replaces a file.
#[cfg(windows)]
pub fn shortcut(target: &Path, link: &Path) -> io::Result<()> {
    if link.exists() {
        return Err(io::Error::new(io::ErrorKind::AlreadyExists, link.display().to_string()));
    }
    // the two paths travel in the environment, never inside the command text
    output(
        Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command"])
            .arg("$s=(New-Object -ComObject WScript.Shell).CreateShortcut($env:TP_LINK);$s.TargetPath=$env:TP_TARGET;$s.Save()")
            .env("TP_LINK", link)
            .env("TP_TARGET", target),
    )?;
    if link.exists() {
        Ok(())
    } else {
        Err(io::Error::other(link.display().to_string()))
    }
}

/// Starts a file as another user; the system asks for the name and password. (Linux: `runas::linux`)
#[cfg(any(windows, target_os = "macos"))]
pub fn open_as(path: &Path) -> io::Result<()> {
    #[cfg(windows)]
    return shell("runasuser", path, 1);
    #[cfg(not(windows))]
    {
        let _ = path;
        Err(no())
    }
}

/// The system's own properties window, on the page called `page` where it has one.
pub fn props(path: &Path, page: Option<&str>) -> io::Result<()> {
    #[cfg(windows)]
    {
        let (p, pg) = (wide(path), page.map(wide));
        // SAFETY: the strings end with 0 and live through the call; kind 2 = a file path
        let ok = unsafe { SHObjectProperties(0, 2, p.as_ptr(), pg.as_ref().map_or(std::ptr::null(), |v| v.as_ptr())) };
        if ok != 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (path, page);
        Err(no())
    }
}

/// Owner and rights as text, where the system has no window for them.
pub fn rights(path: &Path) -> io::Result<String> {
    #[cfg(windows)]
    return output(Command::new("icacls").arg(path));
    #[cfg(not(windows))]
    return output(Command::new("ls").arg("-ld").arg(path));
}

/// The name of `path` as other computers see it (\\server\share\...), or the path itself.
pub fn net_name(path: &Path) -> String {
    #[cfg(windows)]
    {
        let s = path.display().to_string();
        if s.as_bytes().get(1) == Some(&b':') {
            let drive = wide(&s[..2]);
            let mut buf = [0u16; 1024];
            let mut len = buf.len() as u32;
            // SAFETY: `drive` ends with 0, `buf` is as long as `len` says
            if unsafe { WNetGetConnectionW(drive.as_ptr(), buf.as_mut_ptr(), &mut len) } == 0 {
                let end = buf.iter().position(|c| *c == 0).unwrap_or(0);
                return String::from_utf16_lossy(&buf[..end]) + &s[2..];
            }
        }
        s
    }
    #[cfg(not(windows))]
    crate::raw::Raw::text(path)
}

/// The text fields of a program file's version block as (name, text): versions, product, copyright,
/// original name and the language. Empty where the file carries none. Windows only.
#[cfg(windows)]
pub fn version_strings(path: &Path) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let Some(block) = ver_block(path) else { return out };
    let Some((code, page)) = ver_language(&block) else { return out };
    for key in [
        "FileDescription",
        "FileVersion",
        "ProductName",
        "ProductVersion",
        "LegalCopyright",
        "LegalTrademarks",
        "OriginalFilename",
    ] {
        if let Some(v) = ver_string(&block, &format!("\\StringFileInfo\\{code:04x}{page:04x}\\{key}")) {
            out.push((key.to_string(), v));
        }
    }
    let mut name = [0u16; 128];
    // SAFETY: the buffer has the size given
    let got = unsafe { VerLanguageNameW(code as u32, name.as_mut_ptr(), name.len() as u32) };
    if got > 0 {
        out.push((
            "Language".to_string(),
            String::from_utf16_lossy(&name[..got as usize]).trim_end_matches('\0').to_string(),
        ));
    }
    out
}

/// The version block of a program file; None where it carries none.
#[cfg(windows)]
fn ver_block(path: &Path) -> Option<Vec<u8>> {
    let w = wide_path(path);
    let mut h = 0u32;
    // SAFETY: the name ends with a zero
    let n = unsafe { GetFileVersionInfoSizeW(w.as_ptr(), &mut h) };
    let mut block = vec![0u8; n as usize];
    // SAFETY: the name ends with a zero, the buffer has the length given
    (n > 0 && unsafe { GetFileVersionInfoW(w.as_ptr(), 0, n, block.as_mut_ptr()) } != 0).then_some(block)
}

/// One value of a version block, whose length counts units of `unit` bytes. The length comes out of the file: the
/// value ends with the block at the latest.
#[cfg(windows)]
fn ver_value<'a>(block: &'a [u8], sub: &str, unit: usize) -> Option<&'a [u8]> {
    let (mut p, mut len) = (std::ptr::null::<u8>(), 0u32);
    // SAFETY: `block` was filled by GetFileVersionInfoW, the name ends with a zero, and `p` is not read through
    if unsafe { VerQueryValueW(block.as_ptr(), wide(sub).as_ptr(), &mut p, &mut len) } == 0 {
        return None;
    }
    let rest = block.get((p as usize).checked_sub(block.as_ptr() as usize)?..)?;
    Some(&rest[..rest.len().min((len as usize).saturating_mul(unit))])
}

/// The first language of a version block and its code page.
#[cfg(windows)]
fn ver_language(block: &[u8]) -> Option<(u16, u16)> {
    let v = ver_value(block, "\\VarFileInfo\\Translation", 1)?.first_chunk::<4>()?;
    Some((u16::from_le_bytes([v[0], v[1]]), u16::from_le_bytes([v[2], v[3]])))
}

/// One string of a version block; None when the block has no such string.
#[cfg(windows)]
fn ver_string(block: &[u8], sub: &str) -> Option<String> {
    let v: Vec<u16> = ver_value(block, sub, 2)?.as_chunks().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
    (!v.is_empty()).then(|| String::from_utf16_lossy(&v).trim_end_matches('\0').to_string())
}

#[cfg(not(windows))]
pub fn version_strings(path: &Path) -> Vec<(String, String)> {
    let _ = path;
    Vec::new()
}

/// The bytes a file takes on its disk (compressed files take less than their size).
#[cfg(windows)]
pub fn size_on_disk(path: &Path) -> Option<u64> {
    let w = wide_path(path);
    let mut high = 0u32;
    // SAFETY: the name ends with a zero; the high part goes into `high`
    let low = unsafe { GetCompressedFileSizeW(w.as_ptr(), &mut high) };
    // ponytail: a file of exactly 4 GB less one byte counts as unknown, the system's own failure value
    (low != u32::MAX).then_some(((high as u64) << 32) | low as u64)
}

#[cfg(not(windows))]
pub fn size_on_disk(path: &Path) -> Option<u64> {
    // counted in blocks of 512 bytes, whatever the disk uses
    std::fs::metadata(path).ok().map(|m| std::os::unix::fs::MetadataExt::blocks(&m) * 512)
}

/// Milliseconds since Windows started. Windows only.
#[cfg(windows)]
pub fn uptime_ms() -> Option<u64> {
    // SAFETY: the call takes nothing
    Some(unsafe { GetTickCount64() })
}

/// GDI and USER object counts of this program. Windows only.
#[cfg(windows)]
pub fn gui_objects() -> Option<(u32, u32)> {
    // SAFETY: the pseudo handle needs no close; flag 0 counts GDI objects, 1 USER objects
    Some(unsafe { (GetGuiResources(GetCurrentProcess(), 0), GetGuiResources(GetCurrentProcess(), 1)) })
}

/// A path as one word of a command line. None = it carries something the command line would act on.
pub fn quoted(path: &Path) -> Option<String> {
    let s = path.to_str()?;
    if cfg!(windows) {
        crate::names::shell_safe(s).then(|| format!("\"{s}\""))
    } else {
        Some(format!("'{}'", s.replace('\'', "'\\''")))
    }
}

/// Runs a command line in a terminal window that stays open afterwards.
pub fn run_keep(dir: &Path, line: &str) -> io::Result<()> {
    #[cfg(windows)]
    let mut c = {
        use std::os::windows::process::CommandExt;
        let mut c = Command::new("cmd");
        c.raw_arg(format!("/C start \"\" cmd /K {line}")).creation_flags(0x0800_0000);
        c
    };
    #[cfg(target_os = "macos")]
    let mut c = {
        let shell = format!("cd '{}'; {line}", dir.display().to_string().replace('\'', "'\\''"));
        let script = format!(
            "tell application \"Terminal\" to do script \"{}\"",
            shell.replace('\\', "\\\\").replace('"', "\\\"")
        );
        let mut c = Command::new("osascript");
        c.arg("-e").arg(script);
        c
    };
    #[cfg(all(unix, not(target_os = "macos")))]
    return crate::lnx::start(crate::lnx::terminal_keep(line)?.current_dir(dir));
    #[cfg(any(windows, target_os = "macos"))]
    c.current_dir(dir).spawn().map(|_| ())
}

/// The number of the code page behind 0 and 1, the system's Windows and DOS sets.
pub fn page(cp: u32) -> u32 {
    #[cfg(all(windows, not(test)))]
    return match cp {
        // SAFETY: the call takes nothing
        0 => unsafe { GetACP() },
        // SAFETY: the call takes nothing
        1 => unsafe { GetOEMCP() },
        n => n,
    };
    #[cfg(any(not(windows), test))]
    cp
}

/// Like `decode`, for bytes some of which may be no letters: those are left out or come as a sign for "unknown".
pub fn decode_loose(cp: u32, b: &[u8]) -> Option<String> {
    #[cfg(windows)]
    return decode(cp, b);
    #[cfg(not(windows))]
    iconv(&format!("CP{cp}"), "UTF-8", b, true).map(|o| String::from_utf8_lossy(&o).into_owned())
}

/// Bytes of code page `cp` as text; 0, 1 and 2 are the system's Windows, DOS and Mac sets.
/// None = the system cannot tell; for 0 and 1 the callers then use the Western tables of their own.
pub fn decode(cp: u32, b: &[u8]) -> Option<String> {
    // the tests read the same letters on every system
    if cp < 2 && cfg!(test) {
        return None;
    }
    #[cfg(windows)]
    {
        // SAFETY: the call takes nothing; a system set to UTF-8 has no 8-bit Windows set of its own
        if cp == 0 && unsafe { GetACP() } == 65001 {
            return None;
        }
        let n = i32::try_from(b.len()).ok().filter(|n| *n > 0)?;
        // SAFETY: the source is `n` bytes long; without a target the call only counts
        let len = unsafe { MultiByteToWideChar(cp, 0, b.as_ptr(), n, std::ptr::null_mut(), 0) };
        let mut w = vec![0u16; usize::try_from(len).ok().filter(|l| *l > 0)?];
        // SAFETY: the target has room for the `len` units counted above
        let len = unsafe { MultiByteToWideChar(cp, 0, b.as_ptr(), n, w.as_mut_ptr(), len) };
        (len > 0).then(|| String::from_utf16_lossy(&w[..len as usize]))
    }
    #[cfg(not(windows))]
    {
        let name = match cp {
            0 | 1 => return None,
            2 => "MACINTOSH".to_string(),
            437 | 850 => return Some(crate::tools::dos_dec(b, cp)),
            20866 => "KOI8-R".to_string(),
            n => format!("CP{n}"),
        };
        iconv(&name, "UTF-8", b, false).map(|o| String::from_utf8_lossy(&o).into_owned())
    }
}

/// Text in code page `cp` as bytes: the reverse of `decode`. None = the system cannot tell.
pub fn encode(cp: u32, s: &str) -> Option<Vec<u8>> {
    #[cfg(windows)]
    {
        // SAFETY: the call takes nothing; a system set to UTF-8 has no 8-bit Windows set of its own
        if cp == 0 && unsafe { GetACP() } == 65001 {
            return None;
        }
        let w: Vec<u16> = s.encode_utf16().collect();
        let n = i32::try_from(w.len()).ok().filter(|n| *n > 0)?;
        // SAFETY: the source is `n` units long; without a target the call only counts
        let len = unsafe {
            WideCharToMultiByte(cp, 0, w.as_ptr(), n, std::ptr::null_mut(), 0, std::ptr::null(), std::ptr::null_mut())
        };
        let mut out = vec![0u8; usize::try_from(len).ok().filter(|l| *l > 0)?];
        // SAFETY: the target has room for the `len` bytes counted above
        let len = unsafe {
            WideCharToMultiByte(cp, 0, w.as_ptr(), n, out.as_mut_ptr(), len, std::ptr::null(), std::ptr::null_mut())
        };
        (len > 0).then(|| {
            out.truncate(len as usize);
            out
        })
    }
    #[cfg(not(windows))]
    {
        let name = match cp {
            0 | 1 => return None,
            2 => "MACINTOSH".to_string(),
            20866 => "KOI8-R".to_string(),
            n => format!("CP{n}"),
        };
        iconv("UTF-8", &name, s.as_bytes(), false)
    }
}

/// Runs the system's iconv from one set to another; None when it is missing or fails.
/// `loose`: it leaves out what is no letter, and says at the end that it did.
#[cfg(not(windows))]
fn iconv(from: &str, to: &str, data: &[u8], loose: bool) -> Option<Vec<u8>> {
    use std::process::Stdio;
    let mut child = Command::new("iconv")
        .args(loose.then_some("-c"))
        .args(["-f", from, "-t", to])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut stdin = child.stdin.take()?;
    let data = data.to_vec();
    // written from a thread: iconv may fill its output before it has read everything
    let t = std::thread::spawn(move || {
        use io::Write;
        let _ = stdin.write_all(&data);
    });
    let o = child.wait_with_output().ok()?;
    let _ = t.join();
    (o.status.success() || loose && !o.stdout.is_empty()).then_some(o.stdout)
}

#[cfg(windows)]
#[repr(C)]
struct Blob {
    len: u32,
    data: *mut u8,
}

#[cfg(windows)]
#[link(name = "crypt32")]
extern "system" {
    fn CryptProtectData(
        input: *const Blob,
        descr: *const u16,
        entropy: *const Blob,
        reserved: *mut std::ffi::c_void,
        prompt: *mut std::ffi::c_void,
        flags: u32,
        out: *mut Blob,
    ) -> i32;
    fn CryptUnprotectData(
        input: *const Blob,
        descr: *mut *mut u16,
        entropy: *const Blob,
        reserved: *mut std::ffi::c_void,
        prompt: *mut std::ffi::c_void,
        flags: u32,
        out: *mut Blob,
    ) -> i32;
}

/// Bytes that only the Windows user account that made them can read again (DPAPI, no prompt).
#[cfg(windows)]
pub fn protect(b: &[u8]) -> io::Result<Vec<u8>> {
    dpapi(b, true)
}

/// The bytes `protect` made; fails for anything else and for another account.
#[cfg(windows)]
pub fn unprotect(b: &[u8]) -> io::Result<Vec<u8>> {
    dpapi(b, false)
}

#[cfg(windows)]
fn dpapi(b: &[u8], seal: bool) -> io::Result<Vec<u8>> {
    let len = u32::try_from(b.len()).map_err(|_| io::Error::other("too long for the system's protection"))?;
    let input = Blob { len, data: b.as_ptr() as *mut u8 };
    let mut out = Blob { len: 0, data: std::ptr::null_mut() };
    const UI_FORBIDDEN: u32 = 0x1;
    // SAFETY: input points to `b` for the call; the system fills `out` and it is freed below
    let ok = unsafe {
        if seal {
            CryptProtectData(
                &input,
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                UI_FORBIDDEN,
                &mut out,
            )
        } else {
            CryptUnprotectData(
                &input,
                std::ptr::null_mut(),
                std::ptr::null(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                UI_FORBIDDEN,
                &mut out,
            )
        }
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: on success `out` holds `len` bytes that the system allocated
    let v = unsafe { std::slice::from_raw_parts(out.data, out.len as usize) }.to_vec();
    // SAFETY: the buffer came from the system and is not used after this
    unsafe { LocalFree(out.data.cast()) };
    Ok(v)
}

/// Bytes that only the Windows user account that made them can read again: not available elsewhere.
#[cfg(not(windows))]
pub fn protect(_: &[u8]) -> io::Result<Vec<u8>> {
    Err(io::Error::other("not available on this system"))
}

/// The bytes `protect` made: not available on this system.
#[cfg(not(windows))]
pub fn unprotect(_: &[u8]) -> io::Result<Vec<u8>> {
    Err(io::Error::other("not available on this system"))
}

/// The short (8.3) form of a path, where the drive keeps such names; else the path itself.
pub fn short_path(p: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStringExt;
        let w = wide_path(p);
        // no path is longer than 32767
        let mut buf = vec![0u16; if w.len() < 260 { 1024 } else { 1 << 15 }];
        // SAFETY: the source ends with a zero; the target has room for the units named
        let n = unsafe { GetShortPathNameW(w.as_ptr(), buf.as_mut_ptr(), buf.len() as u32) } as usize;
        if n > 0 && n < buf.len() {
            let short = PathBuf::from(std::ffi::OsString::from_wide(&buf[..n]));
            // what `wide_path` put in front goes again: other programs get this path
            return match short.to_str().and_then(|s| s.strip_prefix(r"\\?\")) {
                Some(s) if !p.starts_with(r"\\?\") => match s.strip_prefix(r"UNC\") {
                    Some(share) => format!(r"\\{share}").into(),
                    None => s.into(),
                },
                _ => short,
            };
        }
    }
    p.to_path_buf()
}

/// Text in the 8-bit Western code page; what does not fit becomes "?".
pub fn ansi(s: &str) -> Vec<u8> {
    // ponytail: Latin-1 only; other code pages need a table per system language
    s.chars().map(|c| if (c as u32) < 256 { c as u8 } else { b'?' }).collect()
}

/// Text as UTF-16 with its mark in front.
pub fn utf16(s: &str) -> Vec<u8> {
    std::iter::once(0xFEFF).chain(s.encode_utf16()).flat_map(u16::to_le_bytes).collect()
}

#[cfg(windows)]
#[link(name = "version")]
extern "system" {
    fn GetFileVersionInfoSizeW(file: *const u16, handle: *mut u32) -> u32;
    fn GetFileVersionInfoW(file: *const u16, handle: u32, len: u32, data: *mut u8) -> i32;
    fn VerQueryValueW(block: *const u8, sub: *const u16, out: *mut *const u8, len: *mut u32) -> i32;
}

#[cfg(windows)]
#[link(name = "kernel32")]
extern "system" {
    fn DeviceIoControl(
        h: isize,
        code: u32,
        input: *const u8,
        in_len: u32,
        out: *mut u8,
        out_len: u32,
        got: *mut u32,
        overlapped: *mut std::ffi::c_void,
    ) -> i32;
    fn GetCompressedFileSizeW(file: *const u16, high: *mut u32) -> u32;
    fn GetTickCount64() -> u64;
    fn GetCurrentProcess() -> isize;
    fn VerLanguageNameW(lang: u32, buf: *mut u16, size: u32) -> u32;
}

#[cfg(windows)]
#[link(name = "user32")]
extern "system" {
    fn GetGuiResources(process: isize, flags: u32) -> u32;
}

#[cfg(windows)]
#[link(name = "advapi32")]
extern "system" {
    fn EncryptFileW(file: *const u16) -> i32;
    fn DecryptFileW(file: *const u16, reserved: u32) -> i32;
    fn GetNamedSecurityInfoW(
        name: *const u16,
        kind: u32,
        info: u32,
        owner: *mut *mut std::ffi::c_void,
        group: *mut *mut std::ffi::c_void,
        dacl: *mut *mut std::ffi::c_void,
        sacl: *mut *mut std::ffi::c_void,
        sd: *mut *mut std::ffi::c_void,
    ) -> u32;
    fn SetNamedSecurityInfoW(
        name: *const u16,
        kind: u32,
        info: u32,
        owner: *mut std::ffi::c_void,
        group: *mut std::ffi::c_void,
        dacl: *mut std::ffi::c_void,
        sacl: *mut std::ffi::c_void,
    ) -> u32;
}

/// The access rules of `src` put on `dst` as well. Windows: the DACL, the owner of `dst` stays.
/// Linux: rights, extended attributes and access lists, and the owner where this user may set it.
pub fn copy_acl(src: &Path, dst: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        use std::ffi::c_void;
        use std::ptr::null_mut;
        let (s, d) = (wide_path(src), wide_path(dst));
        let (mut dacl, mut sd) = (null_mut::<c_void>(), null_mut::<c_void>());
        // SAFETY: both names end with a zero; SE_FILE_OBJECT = 1 and DACL_SECURITY_INFORMATION = 4; the
        // descriptor the first call returns owns the DACL, so it is freed only after the second call
        unsafe {
            let e = GetNamedSecurityInfoW(s.as_ptr(), 1, 4, null_mut(), null_mut(), &mut dacl, null_mut(), &mut sd);
            if e != 0 {
                return Err(io::Error::from_raw_os_error(e as i32));
            }
            let e = SetNamedSecurityInfoW(d.as_ptr(), 1, 4, null_mut(), null_mut(), dacl, null_mut());
            LocalFree(sd);
            if e != 0 {
                return Err(io::Error::from_raw_os_error(e as i32));
            }
        }
        Ok(())
    }
    #[cfg(target_os = "linux")]
    {
        let mut c = Command::new("cp");
        output(c.args(["--attributes-only", "--no-dereference", "--preserve=all", "--"]).arg(src).arg(dst)).map(drop)
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = (src, dst);
        Err(no())
    }
}

#[cfg(windows)]
#[link(name = "shell32")]
extern "system" {
    fn SHGetFileInfoW(path: *const u16, attrs: u32, info: *mut u8, size: u32, flags: u32) -> usize;
}

/// The version of a program file as written in it: (the four numbers "1.2.3.4", the version text).
/// Windows only; None where the file carries none.
pub fn version_info(path: &Path) -> Option<(String, String)> {
    #[cfg(windows)]
    {
        let block = ver_block(path)?;
        // VS_FIXEDFILEINFO: signature, structure version, file version high and low
        let nums = ver_value(&block, "\\", 1).and_then(|v| v.first_chunk::<16>()).map_or(String::new(), |v| {
            let n = |i: usize| u16::from_le_bytes([v[i], v[i + 1]]);
            format!("{}.{}.{}.{}", n(10), n(8), n(14), n(12))
        });
        let text = ver_language(&block)
            .and_then(|(code, page)| {
                ver_string(&block, &format!("\\StringFileInfo\\{code:04x}{page:04x}\\FileVersion"))
            })
            .unwrap_or_default();
        (!nums.is_empty() || !text.is_empty()).then_some((nums, text))
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        None
    }
}

/// What the system calls a file of this kind ("Textdokument"); elsewhere the extension says it.
pub fn type_name(path: &Path) -> String {
    #[cfg(windows)]
    {
        // SHFILEINFOW: icon handle, icon index, attributes, display name (260), type name (80)
        let mut info = vec![0u8; 8 + 4 + 4 + 260 * 2 + 80 * 2];
        // SAFETY: the name ends with a zero, the structure has its full size; with "use the
        // attributes" (0x10) the file is not opened, "type name" is 0x400
        let ok = unsafe {
            SHGetFileInfoW(
                wide(path).as_ptr(),
                if path.is_dir() { 0x10 } else { 0x80 },
                info.as_mut_ptr(),
                info.len() as u32,
                0x410,
            )
        };
        if ok != 0 {
            let w: Vec<u16> = info[16 + 520..]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .take_while(|c| *c != 0)
                .collect();
            return String::from_utf16_lossy(&w);
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        use std::collections::HashMap;
        // the lists ask for every row again and again; the names lie in files of their own
        static NAMES: std::sync::Mutex<Option<HashMap<String, Option<String>>>> = std::sync::Mutex::new(None);
        let mime = crate::apps::mime_of(path);
        let de = ["LC_ALL", "LC_MESSAGES", "LANG"].iter().find_map(|k| std::env::var(k).ok().filter(|v| !v.is_empty()));
        let de = de.is_some_and(|l| l.starts_with("de"));
        let mut all = NAMES.lock().unwrap_or_else(|e| e.into_inner());
        let name = all.get_or_insert_default().entry(mime).or_insert_with_key(|m| crate::apps::mime_name(m, de));
        if let Some(n) = name {
            return n.clone();
        }
    }
    path.extension().map(|e| e.to_string_lossy().to_uppercase()).unwrap_or_default()
}

/// Switches an NTFS property of a file: 0 compressed, 1 encrypted, 2 sparse. Windows only.
pub fn ntfs_flag(path: &Path, kind: u8, on: bool) -> io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        if kind == 1 {
            let w = wide_path(path);
            // SAFETY: the name ends with a zero
            let ok = unsafe {
                if on {
                    EncryptFileW(w.as_ptr())
                } else {
                    DecryptFileW(w.as_ptr(), 0)
                }
            };
            return if ok != 0 { Ok(()) } else { Err(io::Error::last_os_error()) };
        }
        // read and write access, folders too
        let f = std::fs::File::options().read(true).write(true).custom_flags(0x0200_0000).open(path)?;
        ntfs_file_flag(&f, kind, on)
    }
    #[cfg(not(windows))]
    {
        let _ = (path, kind, on);
        Err(no())
    }
}

/// As `ntfs_flag`, for a file that is open with read and write access: 0 compressed, 2 sparse.
#[cfg(windows)]
pub fn ntfs_file_flag(f: &std::fs::File, kind: u8, on: bool) -> io::Result<()> {
    // FSCTL_SET_COMPRESSION takes the format (0 none, 1 default), FSCTL_SET_SPARSE a yes or no
    match kind {
        0 => fsctl(f, 0x9C040, &[on as u8, 0], &mut []),
        _ => fsctl(f, 0x900C4, &[on as u8], &mut []),
    }
    .map(drop)
}

/// The next piece of an open file from `at` on that takes room on the drive, before `len`: (start, length).
#[cfg(windows)]
pub fn allocated(f: &std::fs::File, at: u64, len: u64) -> io::Result<Option<(u64, u64)>> {
    let ask: Vec<u8> = [at, len - at].iter().flat_map(|n| n.to_le_bytes()).collect();
    let mut out = [0u8; 16];
    // FSCTL_QUERY_ALLOCATED_RANGES; 234 = there are more than this one
    match fsctl(f, 0x940CF, &ask, &mut out) {
        Err(e) if e.raw_os_error() != Some(234) => return Err(e),
        Ok(n) if n < 16 => return Ok(None),
        _ => {}
    }
    let [a, n] = [0, 8].map(|i| u64::from_le_bytes(std::array::from_fn(|k| out[i + k])));
    Ok(Some((a, n)))
}

/// Sends a control code to the driver of an open file; the number of bytes that came back.
#[cfg(windows)]
fn fsctl(f: &std::fs::File, code: u32, input: &[u8], out: &mut [u8]) -> io::Result<u32> {
    use std::os::windows::io::AsRawHandle;
    let mut got = 0u32;
    // SAFETY: the handle is open for the call, both buffers have the lengths named
    let ok = unsafe {
        DeviceIoControl(
            f.as_raw_handle() as isize,
            code,
            input.as_ptr(),
            input.len() as u32,
            out.as_mut_ptr().cast(),
            out.len() as u32,
            &mut got,
            std::ptr::null_mut(),
        )
    };
    if ok != 0 {
        Ok(got)
    } else {
        Err(io::Error::last_os_error())
    }
}

// ----- the system's file types (assoc.rs): read from the classes root, written only to the per-user classes -----

/// Registry value of a file type. `user` = HKEY_CURRENT_USER\Software\Classes, else the classes root
/// (HKEY_CLASSES_ROOT); `path` is relative to that. None when the key or the value is missing.
#[cfg(windows)]
pub fn reg_value(user: bool, path: &str, name: &str) -> Option<String> {
    let key = class_key(user, path)?;
    let n = wide(name);
    let (mut kind, mut len) = (0u32, 0u32);
    // SAFETY: a null buffer asks for the size of the value only
    if unsafe { RegQueryValueExW(key.0, n.as_ptr(), std::ptr::null_mut(), &mut kind, std::ptr::null_mut(), &mut len) }
        != 0
        || !matches!(kind, 1 | 2)
    {
        return None;
    }
    let mut buf = vec![0u16; (len as usize).div_ceil(2) + 1];
    let mut bytes = (buf.len() * 2) as u32;
    // SAFETY: the buffer is `bytes` bytes long
    if unsafe {
        RegQueryValueExW(key.0, n.as_ptr(), std::ptr::null_mut(), &mut kind, buf.as_mut_ptr().cast(), &mut bytes)
    } != 0
    {
        return None;
    }
    // the stored text ends with a 0 (or more): the first one ends it
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(String::from_utf16_lossy(&buf[..end]))
}

/// The names of the subkeys of a file type key (same rules as `reg_value`).
#[cfg(windows)]
pub fn reg_names(user: bool, path: &str) -> Vec<String> {
    let Some(key) = class_key(user, path) else {
        return vec![];
    };
    let mut out = vec![];
    for i in 0u32.. {
        let mut buf = [0u16; 256];
        let mut len = buf.len() as u32;
        // SAFETY: the buffer and its length are passed; the outputs not wanted are null
        if unsafe {
            RegEnumKeyExW(
                key.0,
                i,
                buf.as_mut_ptr(),
                &mut len,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        } != 0
        {
            break;
        }
        out.push(String::from_utf16_lossy(&buf[..len as usize]));
    }
    out
}

/// Whether the key exists (same rules as `reg_value`).
#[cfg(windows)]
pub fn reg_has(user: bool, path: &str) -> bool {
    class_key(user, path).is_some()
}

/// The key `path` below the per-user classes. An empty path is refused: it would be all associations of the user.
#[cfg(windows)]
fn user_class(path: &str) -> io::Result<Vec<u16>> {
    let p = path.trim_matches('\\');
    if p.is_empty() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(wide(format!("Software\\Classes\\{p}")))
}

/// Writes a string value of a key below the per-user classes, creating the key. Nothing else is ever written.
#[cfg(windows)]
pub fn reg_set(path: &str, name: &str, value: &str) -> io::Result<()> {
    let sub = user_class(path)?;
    let (mut key, mut disp) = (0isize, 0u32);
    // SAFETY: the name ends with 0 and lives through the call; the handle is closed by RegKey
    let r = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            sub.as_ptr(),
            0,
            std::ptr::null_mut(),
            0,
            KEY_READ | KEY_WRITE,
            std::ptr::null_mut(),
            &mut key,
            &mut disp,
        )
    };
    if r != 0 {
        return Err(io::Error::from_raw_os_error(r));
    }
    let key = RegKey(key);
    let (n, v) = (wide(name), wide(value));
    // SAFETY: the data is the text with its 0, `len` bytes long
    let r = unsafe { RegSetValueExW(key.0, n.as_ptr(), 0, 1, v.as_ptr().cast(), (v.len() * 2) as u32) };
    if r != 0 {
        return Err(io::Error::from_raw_os_error(r));
    }
    Ok(())
}

/// Deletes a key with everything below it, but only in the per-user classes. An empty path is refused:
/// it would delete every association of the user.
#[cfg(windows)]
pub fn reg_remove(path: &str) -> io::Result<()> {
    let sub = user_class(path)?;
    // SAFETY: the name ends with 0; a missing key (2) is not an error
    match unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, sub.as_ptr()) } {
        0 | 2 => Ok(()),
        r => Err(io::Error::from_raw_os_error(r)),
    }
}

/// Deletes one value of a key below the per-user classes (the default value when `name` is empty).
/// The rest of the key stays; a missing key or value is not an error. An empty path is refused.
#[cfg(windows)]
pub fn reg_unset(path: &str, name: &str) -> io::Result<()> {
    let sub = user_class(path)?;
    let n = wide(name);
    // SAFETY: both names end with 0 and live through the call; a missing key or value (2) is not an error
    match unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, sub.as_ptr(), n.as_ptr()) } {
        0 | 2 => Ok(()),
        r => Err(io::Error::from_raw_os_error(r)),
    }
}

/// Tells the shell that the file associations changed.
#[cfg(windows)]
pub fn assoc_changed() {
    // SAFETY: no items are passed; SHCNE_ASSOCCHANGED takes no items
    unsafe { SHChangeNotify(0x0800_0000, 0, std::ptr::null(), std::ptr::null()) }
}

/// The system's window for choosing a program file; None when it is cancelled. Blocks until it closes,
/// so the caller runs it on a thread of its own.
pub fn choose_program(title: &str) -> io::Result<Option<PathBuf>> {
    #[cfg(windows)]
    {
        // SAFETY: COM for this thread (apartment); an init that is already there is harmless
        unsafe { CoInitializeEx(std::ptr::null_mut(), 2) };
        // label and pattern of the one filter: program files, then everything
        let filter: Vec<u16> =
            "*.exe;*.com;*.bat;*.pif;*.lnk\0*.exe;*.com;*.bat;*.pif;*.lnk\0*.*\0*.*\0\0".encode_utf16().collect();
        let t = wide(title);
        let mut file = vec![0u16; 1024];
        // SAFETY: a zeroed OPENFILENAMEW is valid; the fields used are set below
        let mut o: OpenFileName = unsafe { std::mem::zeroed() };
        o.l_struct_size = std::mem::size_of::<OpenFileName>() as u32;
        o.lpstr_filter = filter.as_ptr();
        o.lpstr_file = file.as_mut_ptr();
        o.n_max_file = file.len() as u32;
        o.lpstr_title = t.as_ptr();
        // OFN_EXPLORER | OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR | OFN_HIDEREADONLY
        o.flags = 0x0008_0000 | 0x1000 | 0x800 | 0x8 | 0x4;
        // SAFETY: the structure and the buffers it points to live through the call
        if unsafe { GetOpenFileNameW(&mut o) } == 0 {
            // SAFETY: reads the error code of the call above
            return match unsafe { CommDlgExtendedError() } {
                0 => Ok(None),
                e => Err(io::Error::other(format!("dialog error {e:#x}"))),
            };
        }
        let end = file.iter().position(|&c| c == 0).unwrap_or(file.len());
        Ok(Some(PathBuf::from(String::from_utf16_lossy(&file[..end]))))
    }
    #[cfg(target_os = "macos")]
    {
        let _ = title;
        Err(no())
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        // the window of the desktop: that of GNOME and most others, else that of KDE
        let gtk = Command::new("zenity").args(["--file-selection", "--title", title]).output();
        let out =
            gtk.or_else(|_| Command::new("kdialog").args(["--title", title, "--getopenfilename", "/usr/bin"]).output());
        let text = out.map_err(|_| no())?.stdout;
        let path = String::from_utf8_lossy(&text).trim_end_matches('\n').to_string();
        Ok(Some(PathBuf::from(path)).filter(|p| p.is_absolute()))
    }
}

#[cfg(windows)]
const HKEY_CURRENT_USER: isize = 0x8000_0001u32 as i32 as isize;
#[cfg(windows)]
const HKEY_CLASSES_ROOT: isize = 0x8000_0000u32 as i32 as isize;
/// KEY_READ and KEY_WRITE together
#[cfg(windows)]
const KEY_READ: u32 = 0x2_0019;
#[cfg(windows)]
const KEY_WRITE: u32 = 0x2_0006;

/// An open registry key, closed when dropped.
#[cfg(windows)]
struct RegKey(isize);

#[cfg(windows)]
impl Drop for RegKey {
    fn drop(&mut self) {
        // SAFETY: the handle came from a successful open
        unsafe { RegCloseKey(self.0) };
    }
}

/// The key `path` below the per-user classes (`user`) or the classes root; None when it is missing.
#[cfg(windows)]
fn class_key(user: bool, path: &str) -> Option<RegKey> {
    let (root, sub) = if user {
        (HKEY_CURRENT_USER, format!("Software\\Classes\\{path}"))
    } else {
        (HKEY_CLASSES_ROOT, path.to_string())
    };
    let sub = wide(sub.trim_end_matches('\\'));
    let mut key = 0isize;
    // SAFETY: the name ends with 0 and lives through the call; read access only
    (unsafe { RegOpenKeyExW(root, sub.as_ptr(), 0, KEY_READ, &mut key) } == 0).then_some(RegKey(key))
}

#[cfg(windows)]
#[link(name = "advapi32")]
extern "system" {
    fn RegOpenKeyExW(key: isize, sub: *const u16, opt: u32, sam: u32, out: *mut isize) -> i32;
    fn RegCloseKey(key: isize) -> i32;
    fn RegEnumKeyExW(
        key: isize,
        idx: u32,
        name: *mut u16,
        len: *mut u32,
        reserved: *mut u32,
        class: *mut u16,
        class_len: *mut u32,
        time: *mut std::ffi::c_void,
    ) -> i32;
    fn RegQueryValueExW(
        key: isize,
        name: *const u16,
        reserved: *mut u32,
        kind: *mut u32,
        data: *mut u8,
        len: *mut u32,
    ) -> i32;
    fn RegSetValueExW(key: isize, name: *const u16, reserved: u32, kind: u32, data: *const u8, len: u32) -> i32;
    fn RegCreateKeyExW(
        key: isize,
        sub: *const u16,
        reserved: u32,
        class: *mut u16,
        opt: u32,
        sam: u32,
        sec: *mut std::ffi::c_void,
        out: *mut isize,
        disp: *mut u32,
    ) -> i32;
    fn RegDeleteTreeW(key: isize, sub: *const u16) -> i32;
    fn RegDeleteKeyValueW(key: isize, sub: *const u16, name: *const u16) -> i32;
}

#[cfg(windows)]
#[link(name = "shell32")]
extern "system" {
    fn SHChangeNotify(event: i32, flags: u32, a: *const std::ffi::c_void, b: *const std::ffi::c_void);
}

#[cfg(windows)]
#[link(name = "comdlg32")]
extern "system" {
    fn GetOpenFileNameW(o: *mut OpenFileName) -> i32;
    fn CommDlgExtendedError() -> u32;
}

/// OPENFILENAMEW of the common file dialog.
#[cfg(windows)]
#[repr(C)]
struct OpenFileName {
    l_struct_size: u32,
    hwnd_owner: isize,
    h_instance: isize,
    lpstr_filter: *const u16,
    lpstr_custom_filter: *mut u16,
    n_max_custom_filter: u32,
    n_filter_index: u32,
    lpstr_file: *mut u16,
    n_max_file: u32,
    lpstr_file_title: *mut u16,
    n_max_file_title: u32,
    lpstr_initial_dir: *const u16,
    lpstr_title: *const u16,
    flags: u32,
    n_file_offset: u16,
    n_file_extension: u16,
    lpstr_def_ext: *const u16,
    l_cust_data: isize,
    lpfn_hook: *const std::ffi::c_void,
    lpstr_template_name: *const u16,
    pv_reserved: *mut std::ffi::c_void,
    dw_reserved: u32,
    flags_ex: u32,
}

// ----- the system's own menu for files, and its kinds of new files -----

#[cfg(windows)]
#[link(name = "shell32")]
extern "system" {
    fn SHParseDisplayName(
        name: *const u16,
        ctx: *mut std::ffi::c_void,
        pidl: *mut *mut std::ffi::c_void,
        want: u32,
        got: *mut u32,
    ) -> i32;
    fn SHBindToParent(
        pidl: *const std::ffi::c_void,
        iid: *const Guid,
        out: *mut *mut std::ffi::c_void,
        last: *mut *const std::ffi::c_void,
    ) -> i32;
    fn ILFindLastID(pidl: *const std::ffi::c_void) -> *const std::ffi::c_void;
}

#[cfg(windows)]
#[link(name = "ole32")]
extern "system" {
    fn CoTaskMemFree(mem: *mut std::ffi::c_void);
}

#[cfg(windows)]
#[link(name = "user32")]
extern "system" {
    fn CreatePopupMenu() -> isize;
    fn DestroyMenu(menu: isize) -> i32;
    fn TrackPopupMenuEx(menu: isize, flags: u32, x: i32, y: i32, hwnd: isize, params: *const std::ffi::c_void) -> i32;
    fn GetCursorPos(at: *mut [i32; 2]) -> i32;
    fn GetActiveWindow() -> isize;
    fn GetMenuItemCount(menu: isize) -> i32;
}

#[cfg(windows)]
#[link(name = "comctl32")]
extern "system" {
    fn SetWindowSubclass(hwnd: isize, f: MenuProc, id: usize, data: usize) -> i32;
    fn RemoveWindowSubclass(hwnd: isize, f: MenuProc, id: usize) -> i32;
    fn DefSubclassProc(hwnd: isize, msg: u32, wp: usize, lp: isize) -> isize;
}

#[cfg(windows)]
type MenuProc = unsafe extern "system" fn(isize, u32, usize, isize, usize, usize) -> isize;

/// The function number `n` of a COM object.
/// SAFETY: for the caller: `obj` is a live COM object whose table has such a function of the type `T`.
#[cfg(windows)]
unsafe fn slot<T: Copy>(obj: *mut std::ffi::c_void, n: usize) -> T {
    std::mem::transmute_copy(&*(*(obj as *const *const usize)).add(n))
}

/// While the menu is open the window hands the menu's own messages on: its lower menus ("Send to",
/// "New") are filled and drawn by the object that made them (`data`, an IContextMenu2).
#[cfg(windows)]
unsafe extern "system" fn menu_proc(hwnd: isize, msg: u32, wp: usize, lp: isize, _id: usize, data: usize) -> isize {
    // WM_DRAWITEM, WM_MEASUREITEM, WM_INITMENUPOPUP
    if matches!(msg, 0x2B | 0x2C | 0x117) && data != 0 {
        let handle: unsafe extern "system" fn(*mut std::ffi::c_void, u32, usize, isize) -> i32 =
            slot(data as *mut _, 6);
        handle(data as *mut _, msg, wp, lp);
        return (msg != 0x117) as isize;
    }
    DefSubclassProc(hwnd, msg, wp, lp)
}

/// The release function of an object: slot 2 of every COM interface.
#[cfg(windows)]
type Release = unsafe extern "system" fn(*mut std::ffi::c_void) -> u32;
/// IUnknown::QueryInterface of the context menu (slot 0), for the helper of the owner-drawn entries.
#[cfg(windows)]
type Ask = unsafe extern "system" fn(*mut std::ffi::c_void, *const Guid, *mut *mut std::ffi::c_void) -> i32;
/// IShellFolder::GetUIObjectOf (slot 10).
#[cfg(windows)]
type UiObject = unsafe extern "system" fn(
    *mut std::ffi::c_void,
    isize,
    u32,
    *const *const std::ffi::c_void,
    *const Guid,
    *mut u32,
    *mut *mut std::ffi::c_void,
) -> i32;
/// IContextMenu::QueryContextMenu (slot 3).
#[cfg(windows)]
type Fill = unsafe extern "system" fn(*mut std::ffi::c_void, isize, u32, u32, u32, u32) -> i32;
/// IContextMenu::InvokeCommand (slot 4).
#[cfg(windows)]
type Invoke = unsafe extern "system" fn(*mut std::ffi::c_void, *const Invoked) -> i32;
/// CMINVOKECOMMANDINFO
#[cfg(windows)]
#[repr(C)]
struct Invoked {
    size: u32,
    mask: u32,
    hwnd: isize,
    verb: *const u8,
    params: *const u8,
    dir: *const u8,
    show: i32,
    hotkey: u32,
    icon: isize,
}
/// IID_IContextMenu2 (the helper that handles the owner-drawn entries)
#[cfg(windows)]
const MENU2_ID: Guid = Guid(0x0002_14F4, 0, 0, [0xC0, 0, 0, 0, 0, 0, 0, 0x46]);

/// The menu the system's file manager has for these files (all in one folder), at the mouse pointer;
/// what is chosen there the system does. With `verb` nothing is shown: that entry is run by its name.
/// False: nothing was chosen. Blocks until the menu closes. An error: the system has no such menu, or
/// this program's window is not the one in front.
pub fn shell_menu(paths: &[PathBuf], verb: Option<&str>, more: bool) -> io::Result<bool> {
    shell_menu_do(paths, verb, more, false)
}

/// `probe`: the menu is built and not shown; true = it has entries.
fn shell_menu_do(paths: &[PathBuf], verb: Option<&str>, more: bool, probe: bool) -> io::Result<bool> {
    #[cfg(windows)]
    {
        use std::ptr::null_mut;
        if paths.is_empty() {
            return Ok(false);
        }
        // SAFETY: every name ends with 0; each id list is freed once; the tables of functions are those of
        // IShellFolder (GetUIObjectOf is number 10) and IContextMenu (3 QueryContextMenu, 4 InvokeCommand);
        // every object is released once; the window's helper is taken off again before the objects go
        unsafe {
            // a menu needs the window it belongs to
            let hwnd = GetActiveWindow();
            if hwnd == 0 && !probe {
                return Err(no());
            }
            // an apartment for this thread; one that is there already is fine
            CoInitializeEx(null_mut(), 2);
            let ids = item_ids(paths)?;
            let cm = match context_menu(&ids, hwnd) {
                Ok(cm) => cm,
                Err(e) => {
                    free_ids(&ids);
                    return Err(e);
                }
            };
            let menu = CreatePopupMenu();
            // CMF_EXTENDEDVERBS: the entries that show with Shift held
            let hr = slot::<Fill>(cm, 3)(cm, menu, 0, 1, 0x7FFF, if more { 0x100 } else { 0 });
            let chosen = if hr < 0 {
                Err(io::Error::from_raw_os_error(hr))
            } else if probe {
                Ok(GetMenuItemCount(menu) > 0)
            } else {
                run_entry(cm, menu, hwnd, verb)
            };
            DestroyMenu(menu);
            slot::<Release>(cm, 2)(cm);
            free_ids(&ids);
            chosen
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (paths, verb, more, probe);
        Err(no())
    }
}

/// The item ids of the paths as the shell parses them; on failure the ids made so far are freed.
///
/// # Safety
/// Calls the shell; the ids returned are freed with `free_ids`.
#[cfg(windows)]
unsafe fn item_ids(paths: &[PathBuf]) -> io::Result<Vec<*mut std::ffi::c_void>> {
    use std::ptr::null_mut;
    let mut ids = Vec::new();
    for p in paths {
        let name: Vec<u16> = wide(p).into_iter().map(|c| if c == 47 { 92 } else { c }).collect();
        let mut id = null_mut();
        let hr = SHParseDisplayName(name.as_ptr(), null_mut(), &mut id, 0, null_mut());
        if hr < 0 || id.is_null() {
            free_ids(&ids);
            return Err(io::Error::from_raw_os_error(hr));
        }
        ids.push(id);
    }
    Ok(ids)
}

/// Frees the ids made by `item_ids`.
///
/// # Safety
/// Each id is a shell allocation that is freed once here.
#[cfg(windows)]
unsafe fn free_ids(ids: &[*mut std::ffi::c_void]) {
    ids.iter().for_each(|&p| CoTaskMemFree(p));
}

/// The context menu of the items `ids` (all in one folder), from the folder's own interface.
///
/// # Safety
/// `ids` are the live ids of `item_ids`; the folder object is released here.
#[cfg(windows)]
unsafe fn context_menu(ids: &[*mut std::ffi::c_void], hwnd: isize) -> io::Result<*mut std::ffi::c_void> {
    use std::ffi::c_void;
    use std::ptr::{null, null_mut};
    let folder_id = Guid(0x0002_14E6, 0, 0, [0xC0, 0, 0, 0, 0, 0, 0, 0x46]);
    let menu_id = Guid(0x0002_14E4, 0, 0, [0xC0, 0, 0, 0, 0, 0, 0, 0x46]);
    let (mut folder, mut first) = (null_mut(), null());
    let hr = SHBindToParent(ids[0], &folder_id, &mut folder, &mut first);
    if hr < 0 || folder.is_null() {
        return Err(io::Error::from_raw_os_error(hr));
    }
    let last: Vec<*const c_void> = ids.iter().map(|&p| ILFindLastID(p)).collect();
    let mut cm = null_mut();
    let hr =
        slot::<UiObject>(folder, 10)(folder, hwnd, last.len() as u32, last.as_ptr(), &menu_id, null_mut(), &mut cm);
    slot::<Release>(folder, 2)(folder);
    if hr < 0 || cm.is_null() {
        return Err(io::Error::from_raw_os_error(hr));
    }
    Ok(cm)
}

/// Runs the entry named `verb`, or the one picked from the menu with the mouse. Ok(false) when none is run.
///
/// # Safety
/// `cm` is the live context menu and `menu` its popup, both made by `shell_menu_do`.
#[cfg(windows)]
unsafe fn run_entry(cm: *mut std::ffi::c_void, menu: isize, hwnd: isize, verb: Option<&str>) -> io::Result<bool> {
    let name = verb.map(|v| v.bytes().chain([0]).collect::<Vec<u8>>());
    let what = match &name {
        Some(n) => n.as_ptr(),
        None => popup_verb(cm, menu, hwnd),
    };
    if name.is_none() && what.is_null() {
        return Ok(false);
    }
    let info = Invoked {
        size: std::mem::size_of::<Invoked>() as u32,
        mask: 0,
        hwnd,
        verb: what,
        params: std::ptr::null(),
        dir: std::ptr::null(),
        show: 1,
        hotkey: 0,
        icon: 0,
    };
    let hr = slot::<Invoke>(cm, 4)(cm, &info);
    if hr < 0 {
        Err(io::Error::from_raw_os_error(hr))
    } else {
        Ok(true)
    }
}

/// The menu shown at the mouse pointer: the entry picked there, as its verb; null when none was picked.
///
/// # Safety
/// As for `run_entry`; the window `hwnd` gets its helper for the time of the menu only.
#[cfg(windows)]
unsafe fn popup_verb(cm: *mut std::ffi::c_void, menu: isize, hwnd: isize) -> *const u8 {
    use std::ptr::{null, null_mut};
    let mut cm2 = null_mut();
    slot::<Ask>(cm, 0)(cm, &MENU2_ID, &mut cm2);
    SetWindowSubclass(hwnd, menu_proc, 0x7470, cm2 as usize);
    let mut at = [0i32; 2];
    GetCursorPos(&mut at);
    // TPM_RETURNCMD | TPM_RIGHTBUTTON
    let n = TrackPopupMenuEx(menu, 0x100 | 0x2, at[0], at[1], hwnd, null());
    RemoveWindowSubclass(hwnd, menu_proc, 0x7470);
    if !cm2.is_null() {
        slot::<Release>(cm2, 2)(cm2);
    }
    // an entry is named by its number less the first one
    if n > 0 {
        (n - 1) as usize as *const u8
    } else {
        null()
    }
}

// ----- files dragged to other programs -----

#[cfg(windows)]
#[link(name = "shell32")]
extern "system" {
    fn SHCreateDataObject(
        folder: *const std::ffi::c_void,
        count: u32,
        items: *const *mut std::ffi::c_void,
        inner: *mut std::ffi::c_void,
        iid: *const Guid,
        out: *mut *mut std::ffi::c_void,
    ) -> i32;
    fn SHDoDragDrop(
        hwnd: isize,
        data: *mut std::ffi::c_void,
        source: *mut std::ffi::c_void,
        allowed: u32,
        done: *mut u32,
    ) -> i32;
}

#[cfg(windows)]
#[link(name = "user32")]
extern "system" {
    fn RegisterClipboardFormatW(name: *const u16) -> u32;
    fn ScreenToClient(hwnd: isize, at: *mut [i32; 2]) -> i32;
    fn PostMessageW(hwnd: isize, msg: u32, wp: usize, lp: isize) -> i32;
}

#[cfg(windows)]
#[link(name = "kernel32")]
extern "system" {
    fn GlobalAlloc(flags: u32, len: usize) -> *mut std::ffi::c_void;
    fn GlobalFree(mem: *mut std::ffi::c_void) -> *mut std::ffi::c_void;
}

/// FORMATETC
#[cfg(windows)]
#[repr(C)]
struct Format {
    kind: u16,
    device: *const std::ffi::c_void,
    aspect: u32,
    index: i32,
    medium: u32,
}

/// STGMEDIUM
#[cfg(windows)]
#[repr(C)]
struct Medium {
    medium: u32,
    mem: *mut std::ffi::c_void,
    owner: *mut std::ffi::c_void,
}

/// IDataObject::SetData (slot 7).
#[cfg(windows)]
type SetData = unsafe extern "system" fn(*mut std::ffi::c_void, *const Format, *const Medium, i32) -> i32;

/// The files as the shell itself offers them to other programs. Without a key held they are to be copied, as
/// inside the window; the shell alone would move them within a drive.
///
/// # Safety
/// The caller releases the object.
#[cfg(windows)]
unsafe fn data_object(paths: &[PathBuf]) -> io::Result<*mut std::ffi::c_void> {
    use std::ptr::{null, null_mut};
    const DATA_ID: Guid = Guid(0x0000_010E, 0, 0, [0xC0, 0, 0, 0, 0, 0, 0, 0x46]);
    let ids = item_ids(paths)?;
    let mut data = null_mut();
    // the desktop, from which the ids count: an empty list
    let desktop = 0u16;
    let hr = SHCreateDataObject(
        (&raw const desktop).cast(),
        ids.len() as u32,
        ids.as_ptr(),
        null_mut(),
        &DATA_ID,
        &mut data,
    );
    free_ids(&ids);
    if hr < 0 || data.is_null() {
        return Err(io::Error::from_raw_os_error(hr));
    }
    let kind = RegisterClipboardFormatW(wide(Path::new("Preferred DropEffect")).as_ptr()) as u16;
    // GPTR: memory that needs no lock
    let mem = GlobalAlloc(0x40, 4);
    if !mem.is_null() {
        mem.cast::<u32>().write(COPY);
        let (format, medium) = (
            Format { kind, device: null(), aspect: 1, index: -1, medium: 1 },
            Medium { medium: 1, mem, owner: null_mut() },
        );
        // the object owns the memory once it took it
        if slot::<SetData>(data, 7)(data, &format, &medium, 1) < 0 {
            GlobalFree(mem);
        }
    }
    Ok(data)
}

/// DROPEFFECT_COPY; 2 is a move and 4 a link
#[cfg(windows)]
const COPY: u32 = 1;

/// Drags the files with the left mouse button, which is held, until they are dropped anywhere or Escape is pressed.
/// Shift moves, Ctrl copies, both link, as everywhere; the program that takes the files does the work.
/// What it says it did is not listened to: programs answer "moved" that have not touched the files.
#[cfg(windows)]
pub fn drag_files(paths: &[PathBuf]) -> io::Result<()> {
    // SAFETY: the object lives until its release; a null source stands for the one of the shell; OLE was started for
    // this thread by the window library, and without it the call just fails; the messages go to the own window
    unsafe {
        let hwnd = GetActiveWindow();
        if hwnd == 0 {
            return Err(no());
        }
        let data = data_object(paths)?;
        let mut done = 0;
        let hr = SHDoDragDrop(hwnd, data, std::ptr::null_mut(), COPY | 2 | 4, &mut done);
        slot::<Release>(data, 2)(data);
        // the drag kept the mouse to itself: the window hears where it is now and that the button is up
        let mut at = [0i32; 2];
        GetCursorPos(&mut at);
        ScreenToClient(hwnd, &mut at);
        let at = (at[1] as u16 as u32) << 16 | at[0] as u16 as u32;
        // WM_MOUSEMOVE, WM_LBUTTONUP
        PostMessageW(hwnd, 0x200, 0, at as isize);
        PostMessageW(hwnd, 0x202, 0, at as isize);
        if hr < 0 {
            return Err(io::Error::from_raw_os_error(hr));
        }
    }
    Ok(())
}

/// Registry value of a file type as its bytes, whatever its kind (same rules as `reg_value`).
#[cfg(windows)]
fn reg_raw(user: bool, path: &str, name: &str) -> Option<Vec<u8>> {
    let key = class_key(user, path)?;
    let n = wide(name);
    let (mut kind, mut len) = (0u32, 0u32);
    // SAFETY: a null buffer asks for the size only; then the buffer is `len` bytes long
    unsafe {
        if RegQueryValueExW(key.0, n.as_ptr(), std::ptr::null_mut(), &mut kind, std::ptr::null_mut(), &mut len) != 0 {
            return None;
        }
        let mut buf = vec![0u8; len as usize];
        (RegQueryValueExW(key.0, n.as_ptr(), std::ptr::null_mut(), &mut kind, buf.as_mut_ptr(), &mut len) == 0).then(
            || {
                buf.truncate(len as usize);
                buf
            },
        )
    }
}

/// The kinds of files the system offers under "New": the name of the type, the ending with its dot,
/// and what a new file of it holds. Sorted by name.
/// ponytail: kinds that a helper program of their own makes (shortcuts, libraries) are left out
pub fn new_kinds() -> Vec<(String, String, Vec<u8>)> {
    let mut out: Vec<(String, String, Vec<u8>)> = Vec::new();
    #[cfg(windows)]
    {
        let var = |v: &str, sub: &str| std::env::var_os(v).map(|d| PathBuf::from(d).join(sub));
        let dirs: Vec<PathBuf> = [
            var("WINDIR", "ShellNew"),
            var("APPDATA", "Microsoft\\Windows\\Templates"),
            var("ProgramData", "Microsoft\\Windows\\Templates"),
        ]
        .into_iter()
        .flatten()
        .collect();
        for ext in reg_names(false, "").into_iter().filter(|n| n.starts_with('.') && n.len() > 1) {
            let id = reg_value(false, &ext, "").unwrap_or_default();
            let Some(key) =
                [format!("{ext}\\ShellNew"), format!("{ext}\\{id}\\ShellNew")].into_iter().find(|k| reg_has(false, k))
            else {
                continue;
            };
            let data = if let Some(f) = reg_value(false, &key, "FileName") {
                // a name alone lies in one of the folders for such files
                let Some(b) = std::iter::once(PathBuf::from(&f))
                    .chain(dirs.iter().map(|d| d.join(&f)))
                    .find_map(|p| std::fs::read(p).ok())
                else {
                    continue;
                };
                b
            } else if let Some(b) = reg_raw(false, &key, "Data") {
                b
            } else if reg_raw(false, &key, "NullFile").is_some() {
                Vec::new()
            } else {
                continue;
            };
            let name = Some(&id)
                .filter(|i| !i.is_empty())
                .and_then(|i| reg_value(false, i, ""))
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| ext[1..].to_uppercase());
            out.push((name, ext, data));
        }
    }
    #[cfg(not(windows))]
    {
        // the folder for templates: every file in it is a kind
        let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
        let dir = output(Command::new("xdg-user-dir").arg("TEMPLATES"))
            .map(PathBuf::from)
            .ok()
            .filter(|d| *d != home && d.is_dir())
            .unwrap_or(home.join("Templates"));
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let p = e.path();
            if let (true, Some(stem), Ok(data)) = (p.is_file(), p.file_stem(), std::fs::read(&p)) {
                let ext = p.extension().map(|x| format!(".{}", x.to_string_lossy())).unwrap_or_default();
                out.push((stem.to_string_lossy().to_string(), ext, data));
            }
        }
    }
    out.sort_by_key(|k| (k.0.to_lowercase(), k.1.to_lowercase()));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_far_away_from_every_screen_is_lost() {
        assert!(!cfg!(windows) || !on_screen(-90000.0, -90000.0, 1.0));
        // a computer without a screen has no place at all
        assert!(cfg!(windows) || on_screen(10.0, 10.0, 1.0));
    }

    /// Whatever length a file gives for a value, nothing is read behind the end of the block.
    #[cfg(windows)]
    #[test]
    fn version_fields_end_with_their_block() {
        let file = Path::new(&std::env::var_os("SystemRoot").unwrap()).join("System32\\kernel32.dll");
        let block = ver_block(&file).unwrap();
        let (code, page) = ver_language(&block).unwrap();
        let sub = format!("\\StringFileInfo\\{code:04x}{page:04x}\\FileVersion");
        let whole = ver_value(&block, &sub, 2).unwrap();
        let at = whole.as_ptr() as usize - block.as_ptr() as usize;
        // a block taken for shorter than its own lengths say, cut within the value and before it
        assert_eq!(ver_value(&block[..at + 5], &sub, 2), Some(&whole[..5]));
        assert_eq!(ver_string(&block[..at + 5], &sub).unwrap().len(), 2);
        assert_eq!(ver_value(&block[..at - 1], &sub, 2), None);
        let (nums, text) = version_info(&file).unwrap();
        // Windows may tell an older system by the first two numbers; the build is the same in both
        let build = |s: &str| s.split('.').nth(2).map(String::from);
        assert!(nums.split('.').count() == 4 && build(&nums) == build(&text), "{nums} {text}");
        assert!(version_strings(&file).contains(&("FileVersion".into(), text)));
    }

    /// Windows takes more than 260 characters only with `\\?\` in front.
    #[cfg(windows)]
    #[test]
    fn long_paths_reach_the_system() {
        let deep = "d\\".repeat(150);
        let sent = |p: &str| String::from_utf16(&wide_path(Path::new(p))).unwrap();
        assert_eq!(sent("C:/a/../b"), "C:/a/../b\0");
        assert_eq!(sent(&format!("C:/a/../{deep}b")), format!("\\\\?\\C:\\{deep}b\0"));
        assert_eq!(sent(&format!("//server/share/{deep}b")), format!("\\\\?\\UNC\\server\\share\\{deep}b\0"));
        assert_eq!(sent(&format!("\\\\?\\C:\\{deep}b")), format!("\\\\?\\C:\\{deep}b\0"));

        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join(&deep);
        std::fs::create_dir_all(&dir).unwrap();
        let (file, other) = (dir.join("a long name.dll"), dir.join("other"));
        let dll = Path::new(&std::env::var_os("SystemRoot").unwrap()).join("System32\\version.dll");
        std::fs::write(&file, std::fs::read(dll).unwrap()).unwrap();
        std::fs::write(&other, "x").unwrap();
        copy_acl(&file, &other).unwrap();
        assert!(size_on_disk(&file).is_some_and(|n| n > 0));
        assert!(version_info(&file).is_some());
        // whether the drive keeps short names or not, it is the same file, written as a user would
        let short = short_path(&file);
        assert!(!short.starts_with(r"\\?\") && std::fs::read(&short).unwrap() == std::fs::read(&file).unwrap());
        // not every Windows encrypts, but each finds the file
        for on in [true, false] {
            let e = ntfs_flag(&other, 1, on).err();
            assert!(e.as_ref().is_none_or(|e| e.kind() != io::ErrorKind::NotFound), "{e:?}");
        }
    }

    /// The system's menu is built for a file and for a drive, without being shown.
    #[cfg(windows)]
    #[test]
    fn system_menu_is_built() {
        let f = std::env::temp_dir().join(format!("twin-panel-menu-{}.txt", std::process::id()));
        std::fs::write(&f, "x").unwrap();
        let got = shell_menu_do(std::slice::from_ref(&f), None, false, true);
        let _ = std::fs::remove_file(&f);
        assert!(matches!(got, Ok(true)), "{got:?}");
        let root: PathBuf = f.ancestors().last().unwrap().into();
        assert!(matches!(shell_menu_do(&[root], None, false, true), Ok(true)));
        // without a window in front nothing is shown
        assert!(shell_menu(&[f], None, false).is_err());
        // the kinds of new files have a name and an ending
        let kinds = new_kinds();
        assert!(
            kinds.iter().all(|k| !k.0.is_empty() && k.1.starts_with('.')),
            "{:?}",
            kinds.iter().map(|k| (&k.0, &k.1)).collect::<Vec<_>>()
        );
    }

    /// The files the shell's object carries are asked for as any program does, and a folder of the Explorer says what
    /// it would do with them, all without a mouse.
    #[cfg(windows)]
    #[test]
    fn dragged_files_are_offered_and_copied_by_default() {
        use std::ffi::c_void;
        use std::ptr::{null, null_mut};
        type Get = unsafe extern "system" fn(*mut c_void, *const Format, *mut Medium) -> i32;
        type Enter = unsafe extern "system" fn(*mut c_void, *mut c_void, u32, i64, *mut u32) -> i32;
        type View = unsafe extern "system" fn(*mut c_void, isize, *const Guid, *mut *mut c_void) -> i32;
        type Bind =
            unsafe extern "system" fn(*mut c_void, *const c_void, *mut c_void, *const Guid, *mut *mut c_void) -> i32;
        #[link(name = "shell32")]
        extern "system" {
            fn DragQueryFileW(drop: *mut c_void, n: u32, name: *mut u16, len: u32) -> u32;
        }
        #[link(name = "ole32")]
        extern "system" {
            fn OleInitialize(reserved: *mut c_void) -> i32;
            fn ReleaseStgMedium(m: *mut Medium);
        }
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        // the shell knows no \\?\ in front
        let root = PathBuf::from(root.to_str().unwrap().trim_start_matches(r"\\?\"));
        let paths = [root.join("a b.txt"), root.join("sub").join("ü.txt")];
        let target = root.join("target");
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::create_dir_all(&target).unwrap();
        paths.iter().for_each(|p| std::fs::write(p, "x").unwrap());
        let folder_id = Guid(0x0002_14E6, 0, 0, [0xC0, 0, 0, 0, 0, 0, 0, 0x46]);
        let target_id = Guid(0x0000_0122, 0, 0, [0xC0, 0, 0, 0, 0, 0, 0, 0x46]);
        // SAFETY: every object is released once; the tables are those of IDataObject (3 GetData), IShellFolder
        // (5 BindToObject, 8 CreateViewObject) and IDropTarget (3 DragEnter, 5 DragLeave)
        unsafe {
            assert!(OleInitialize(null_mut()) >= 0);
            let data = data_object(&paths).unwrap();
            let format = Format { kind: 15, device: null(), aspect: 1, index: -1, medium: 1 };
            let mut m = Medium { medium: 0, mem: null_mut(), owner: null_mut() };
            assert!(slot::<Get>(data, 3)(data, &format, &mut m) >= 0);
            let name = |n| {
                let mut b = [0u16; 512];
                let len = DragQueryFileW(m.mem, n, b.as_mut_ptr(), 512) as usize;
                PathBuf::from(String::from_utf16(&b[..len]).unwrap())
            };
            assert_eq!(DragQueryFileW(m.mem, u32::MAX, null_mut(), 0), 2);
            assert_eq!([name(0), name(1)], paths);
            ReleaseStgMedium(&mut m);

            let ids = item_ids(std::slice::from_ref(&target)).unwrap();
            let (mut parent, mut last, mut folder, mut drop) = (null_mut(), null(), null_mut(), null_mut());
            assert!(SHBindToParent(ids[0], &folder_id, &mut parent, &mut last) >= 0);
            assert!(slot::<Bind>(parent, 5)(parent, last, null_mut(), &folder_id, &mut folder) >= 0);
            assert!(slot::<View>(folder, 8)(folder, 0, &target_id, &mut drop) >= 0);
            // the left button alone, and with Shift, Ctrl, and both
            for (keys, want) in [(1, COPY), (1 | 4, 2), (1 | 8, COPY), (1 | 4 | 8, 4)] {
                let mut effect = COPY | 2 | 4;
                assert!(slot::<Enter>(drop, 3)(drop, data, keys, 0, &mut effect) >= 0);
                assert_eq!(effect, want, "keys {keys}");
                slot::<unsafe extern "system" fn(*mut c_void) -> i32>(drop, 5)(drop);
            }
            [drop, folder, parent, data].into_iter().for_each(|o| {
                slot::<Release>(o, 2)(o);
            });
            free_ids(&ids);
        }
        // without a window in front nothing is dragged
        assert!(drag_files(&paths).is_err());
        assert!(data_missing());
    }

    /// A file that is gone makes no object.
    #[cfg(windows)]
    fn data_missing() -> bool {
        // SAFETY: there is no object to release
        unsafe { data_object(&[std::env::temp_dir().join("twin-panel-no-such-file")]).is_err() }
    }

    #[test]
    fn text_encodings() {
        assert_eq!(ansi("aä€"), [b'a', 0xE4, b'?']);
        assert_eq!(utf16("a"), [0xFF, 0xFE, b'a', 0]);
    }
}
