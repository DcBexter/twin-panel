//! The icon in the notification area of Windows. A minimized window leaves the task bar and waits behind the icon; a click
//! there brings it back. All of it runs in a thread of its own, which looks at the window a few times a second: the hidden
//! window itself would not be told to draw, so it could not look after its own return.
use crate::sys::wide;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering::Relaxed};

// what the system reads from these records, the program itself never reads back
#[allow(dead_code)]
#[repr(C)]
pub struct IconData {
    size: u32,
    hwnd: isize,
    id: u32,
    flags: u32,
    message: u32,
    icon: isize,
    tip: [u16; 128],
    state: u32,
    state_mask: u32,
    info: [u16; 256],
    version: u32,
    info_title: [u16; 64],
    info_flags: u32,
    guid: [u32; 4],
    balloon_icon: isize,
}

#[allow(dead_code)]
#[repr(C)]
struct Class {
    style: u32,
    proc: unsafe extern "system" fn(isize, u32, usize, isize) -> isize,
    cls_extra: i32,
    wnd_extra: i32,
    instance: isize,
    icon: isize,
    cursor: isize,
    background: isize,
    menu: *const u16,
    name: *const u16,
}

#[allow(dead_code)]
#[repr(C)]
struct Msg {
    hwnd: isize,
    message: u32,
    w: usize,
    l: isize,
    time: u32,
    pt: [i32; 2],
}

#[link(name = "shell32")]
extern "system" {
    fn Shell_NotifyIconW(what: u32, data: *const IconData) -> i32;
}

#[link(name = "kernel32")]
extern "system" {
    fn GetCurrentThreadId() -> u32;
    fn GetModuleHandleW(name: *const u16) -> isize;
}

#[link(name = "user32")]
extern "system" {
    fn RegisterClassW(class: *const Class) -> u16;
    fn CreateWindowExW(
        ex: u32,
        class: *const u16,
        name: *const u16,
        style: u32,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        parent: isize,
        menu: isize,
        instance: isize,
        param: isize,
    ) -> isize;
    fn DefWindowProcW(hwnd: isize, msg: u32, w: usize, l: isize) -> isize;
    fn GetMessageW(msg: *mut Msg, hwnd: isize, min: u32, max: u32) -> i32;
    fn DispatchMessageW(msg: *const Msg) -> isize;
    fn SetTimer(hwnd: isize, id: usize, ms: u32, f: isize) -> usize;
    fn RegisterWindowMessageW(name: *const u16) -> u32;
    fn EnumThreadWindows(thread: u32, f: unsafe extern "system" fn(isize, isize) -> i32, l: isize) -> i32;
    fn IsWindowVisible(hwnd: isize) -> i32;
    fn IsIconic(hwnd: isize) -> i32;
    fn GetWindow(hwnd: isize, what: u32) -> isize;
    fn ShowWindow(hwnd: isize, how: i32) -> i32;
    fn SetForegroundWindow(hwnd: isize) -> i32;
    fn SendMessageW(hwnd: isize, msg: u32, w: usize, l: isize) -> isize;
    fn LoadIconW(instance: isize, name: usize) -> isize;
}

/// the thread that owns the program's window; 0 until the icon was first asked for
static MAIN: AtomicU32 = AtomicU32::new(0);
static ON: AtomicBool = AtomicBool::new(false);
/// the window that waits behind the icon, or 0
static HIDDEN: AtomicIsize = AtomicIsize::new(0);
/// the message the task bar sends when it was started anew
static REBORN: AtomicU32 = AtomicU32::new(0);
const CLICK: u32 = 0x8000 + 1;
pub const CLASS: &str = "TwinPanelTray";

/// Called from the thread that owns the window.
pub fn set(on: bool, _de: bool) {
    ON.store(on, Relaxed);
    // SAFETY: no arguments, no state
    let me = unsafe { GetCurrentThreadId() };
    if on && MAIN.swap(me, Relaxed) == 0 {
        std::thread::spawn(run);
    }
}

unsafe extern "system" fn first(hwnd: isize, out: isize) -> i32 {
    // the program's own window: shown, minimized and owned by no other
    if IsWindowVisible(hwnd) != 0 && IsIconic(hwnd) != 0 && GetWindow(hwnd, 4) == 0 {
        *(out as *mut isize) = hwnd;
        return 0;
    }
    1
}

fn data(owner: isize, main: isize) -> IconData {
    // SAFETY: plain calls; the window handles come from the system
    let icon = unsafe {
        match SendMessageW(main, 0x7F, 0, 0) {
            0 => LoadIconW(0, 32512),
            i => i,
        }
    };
    let mut tip = [0u16; 128];
    for (t, c) in tip.iter_mut().zip("Twin Panel".encode_utf16()) {
        *t = c;
    }
    // message, icon and tip are set
    IconData {
        size: std::mem::size_of::<IconData>() as u32,
        hwnd: owner,
        id: 1,
        flags: 1 | 2 | 4,
        message: CLICK,
        icon,
        tip,
        state: 0,
        state_mask: 0,
        info: [0; 256],
        version: 0,
        info_title: [0; 64],
        info_flags: 0,
        guid: [0; 4],
        balloon_icon: 0,
    }
}

unsafe fn back(owner: isize) {
    let main = HIDDEN.swap(0, Relaxed);
    if main != 0 {
        Shell_NotifyIconW(2, &data(owner, 0));
        ShowWindow(main, 9);
        SetForegroundWindow(main);
    }
}

unsafe extern "system" fn proc(hwnd: isize, msg: u32, w: usize, l: isize) -> isize {
    match msg {
        // the timer: a minimized window goes behind the icon, but only when the icon could be shown
        0x0113 if HIDDEN.load(Relaxed) == 0 && ON.load(Relaxed) => {
            let mut main = 0isize;
            EnumThreadWindows(MAIN.load(Relaxed), first, &mut main as *mut isize as isize);
            if main != 0 && Shell_NotifyIconW(0, &data(hwnd, main)) != 0 {
                HIDDEN.store(main, Relaxed);
                ShowWindow(main, 0);
            }
        }
        0x0113 if !ON.load(Relaxed) => back(hwnd),
        // a click or a double click on the icon
        CLICK if matches!(l as u32 & 0xFFFF, 0x0202 | 0x0203) => back(hwnd),
        // the task bar was started anew and has forgotten the icon
        m if m != 0 && m == REBORN.load(Relaxed) => {
            let main = HIDDEN.load(Relaxed);
            if main != 0 && Shell_NotifyIconW(0, &data(hwnd, main)) == 0 {
                back(hwnd);
            }
        }
        _ => return DefWindowProcW(hwnd, msg, w, l),
    }
    0
}

fn run() {
    let (class, task_bar) = (wide(CLASS), wide("TaskbarCreated"));
    // SAFETY: the strings end with 0 and outlive the calls; the window lives and dies with this thread
    unsafe {
        let instance = GetModuleHandleW(std::ptr::null());
        let c = Class {
            style: 0,
            proc,
            cls_extra: 0,
            wnd_extra: 0,
            instance,
            icon: 0,
            cursor: 0,
            background: 0,
            menu: std::ptr::null(),
            name: class.as_ptr(),
        };
        RegisterClassW(&c);
        // an ordinary window that is never shown: one for messages only would not hear of a new task bar
        let hwnd = CreateWindowExW(0, class.as_ptr(), class.as_ptr(), 0, 0, 0, 0, 0, 0, 0, instance, 0);
        if hwnd == 0 {
            return;
        }
        REBORN.store(RegisterWindowMessageW(task_bar.as_ptr()), Relaxed);
        SetTimer(hwnd, 1, 300, 0);
        let mut m = std::mem::zeroed::<Msg>();
        while GetMessageW(&mut m, 0, 0, 0) > 0 {
            DispatchMessageW(&m);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_icon_record_has_the_size_the_system_expects() {
        assert_eq!(std::mem::size_of::<IconData>(), if cfg!(target_pointer_width = "64") { 976 } else { 956 });
    }
}
