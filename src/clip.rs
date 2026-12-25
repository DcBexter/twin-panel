//! Files on the clipboard of the system, in both directions and with "cut", as other file managers read and write
//! them; and files other programs drop on the window.
use super::{copydlg, egui, fsops, tr, App, Job, Key, PathBuf};
#[cfg(any(test, all(unix, not(target_os = "macos"))))]
use std::path::Path;
use std::time::{Duration, Instant};

/// Files on the clipboard; `cut` = they are to be moved.
#[derive(Clone, Debug, PartialEq)]
pub struct Files {
    pub paths: Vec<PathBuf>,
    pub cut: bool,
}

/// What is remembered from one frame to the next.
#[derive(Default)]
pub struct State {
    /// the paste key is down and was reported
    seen: bool,
    /// dropped files, and when; the place of the mouse is known a moment later
    drop: Option<(Vec<PathBuf>, Instant)>,
}

#[cfg(test)]
impl State {
    /// Takes the files of another program that wait for the mouse; left there they would ask a moment later.
    pub fn take_waiting(&mut self) -> Option<Vec<PathBuf>> {
        self.drop.take().map(|d| d.0)
    }
}

/// A path as a file:// address.
#[cfg(any(test, all(unix, not(target_os = "macos"))))]
pub fn uri(p: &Path) -> String {
    use std::fmt::Write;
    p.as_os_str().as_encoded_bytes().iter().fold("file://".to_string(), |mut s, &b| {
        if b.is_ascii_alphanumeric() || b"/-._~".contains(&b) {
            s.push(b as char);
        } else {
            let _ = write!(s, "%{b:02X}");
        }
        s
    })
}

/// The name of this computer.
fn host() -> String {
    #[cfg(windows)]
    return std::env::var("COMPUTERNAME").unwrap_or_default();
    #[cfg(not(windows))]
    {
        let name = std::fs::read_to_string("/proc/sys/kernel/hostname").ok();
        name.or_else(|| super::sys::output(&mut std::process::Command::new("hostname")).ok())
            .unwrap_or_default()
            .trim()
            .to_string()
    }
}

/// The path a file:// address names; None for other addresses and for files of another computer.
pub fn from_uri(s: &str) -> Option<PathBuf> {
    let rest = s.trim().strip_prefix("file://")?;
    // the name of this computer may stand in front
    let (at, b) = rest.split_at(rest.find('/')?);
    if !at.is_empty() && !at.eq_ignore_ascii_case("localhost") && !at.eq_ignore_ascii_case(&host()) {
        return None;
    }
    let b = b.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = b.get(i + 1..i + 3).and_then(|h| std::str::from_utf8(h).ok());
        match hex.filter(|_| b[i] == b'%').and_then(|h| u8::from_str_radix(h, 16).ok()) {
            Some(v) => {
                out.push(v);
                i += 3;
            }
            None => {
                out.push(b[i]);
                i += 1;
            }
        }
    }
    // no file has such a name
    if out.contains(&0) {
        return None;
    }
    #[cfg(unix)]
    return Some(std::os::unix::ffi::OsStringExt::from_vec(out)).map(|s: std::ffi::OsString| s.into());
    // "/C:/folder" on Windows
    #[cfg(not(unix))]
    return Some(String::from_utf8_lossy(&out).trim_start_matches('/').into());
}

/// The paths of a list of addresses, as "text/uri-list" and the file managers write it.
#[cfg(any(test, all(unix, not(target_os = "macos"))))]
pub fn from_list(text: &str) -> Vec<PathBuf> {
    text.lines().filter_map(from_uri).collect()
}

/// The paths as such a list.
#[cfg(any(test, all(unix, not(target_os = "macos"))))]
pub fn to_list(paths: &[PathBuf]) -> Vec<u8> {
    paths.iter().flat_map(|p| format!("{}\r\n", uri(p)).into_bytes()).collect()
}

#[cfg(test)]
thread_local! {
    /// The clipboard of the tests: the one of the person is never touched.
    pub static FAKE: std::cell::RefCell<Option<Files>> = const { std::cell::RefCell::new(None) };
}

/// Puts files on the clipboard. False = this system takes none; then the paths go there as text.
pub fn write(f: &Files) -> bool {
    #[cfg(test)]
    {
        FAKE.with(|c| c.borrow_mut().as_mut().map(|c| *c = f.clone())).is_some()
    }
    #[cfg(not(test))]
    real::write(f)
}

/// The files on the clipboard.
pub fn read() -> Option<Files> {
    #[cfg(test)]
    let got = FAKE.with(|c| c.borrow().clone());
    #[cfg(not(test))]
    let got = real::read();
    got.filter(|f| !f.paths.is_empty())
}

/// The text on the clipboard when one of the masks asks for it with [X] or [X+], else empty: another program
/// may have to be waited for.
pub fn text_for(masks: &[&str]) -> String {
    if !masks.iter().any(|m| m.contains("[X]") || m.contains("[X+]")) {
        return String::new();
    }
    // the tests have the paths of their own files there, as the systems do
    #[cfg(test)]
    let got = FAKE.with(|c| {
        let c = c.borrow();
        let paths = c.as_ref()?.paths.iter().map(|p| p.display().to_string());
        Some(paths.collect::<Vec<_>>().join("\r\n"))
    });
    #[cfg(not(test))]
    let got = real::text();
    got.unwrap_or_default()
}

/// Files that were cut and moved are gone from where the clipboard says.
fn clear() {
    #[cfg(test)]
    FAKE.with(|c| *c.borrow_mut() = None);
    #[cfg(not(test))]
    real::clear();
}

#[cfg(all(target_os = "macos", not(test)))]
mod real {
    // ponytail: the paths travel as text on macOS; files and the text of [X] need the pasteboard of the system
    pub fn write(_: &super::Files) -> bool {
        false
    }
    pub fn read() -> Option<super::Files> {
        None
    }
    pub fn clear() {}
    pub fn text() -> Option<String> {
        None
    }
}

#[cfg(all(windows, not(test)))]
mod real {
    use super::{Files, PathBuf};
    use std::ffi::c_void;

    const CF_UNICODETEXT: u32 = 13;
    const CF_HDROP: u32 = 15;

    #[link(name = "user32")]
    extern "system" {
        fn OpenClipboard(owner: isize) -> i32;
        fn CloseClipboard() -> i32;
        fn EmptyClipboard() -> i32;
        fn SetClipboardData(format: u32, mem: *mut c_void) -> *mut c_void;
        fn GetClipboardData(format: u32) -> *mut c_void;
        fn RegisterClipboardFormatW(name: *const u16) -> u32;
        fn GetActiveWindow() -> isize;
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GlobalAlloc(flags: u32, len: usize) -> *mut c_void;
        fn GlobalLock(mem: *mut c_void) -> *mut u8;
        fn GlobalUnlock(mem: *mut c_void) -> i32;
        fn GlobalSize(mem: *mut c_void) -> usize;
        fn GlobalFree(mem: *mut c_void) -> *mut c_void;
    }
    #[link(name = "shell32")]
    extern "system" {
        fn DragQueryFileW(drop: *mut c_void, n: u32, name: *mut u16, len: u32) -> u32;
    }

    /// The clipboard while it is open; other programs wait until this is dropped.
    struct Open;

    impl Open {
        fn new() -> Option<Open> {
            // another program may hold it for a moment
            (0..10).find_map(|n| {
                if n > 0 {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                // SAFETY: both calls take and give plain numbers
                (unsafe { OpenClipboard(GetActiveWindow()) } != 0).then_some(Open)
            })
        }
    }

    impl Drop for Open {
        fn drop(&mut self) {
            // SAFETY: the clipboard was opened by this value
            unsafe { CloseClipboard() };
        }
    }

    /// The format in which the Explorer says whether files are copied or cut.
    fn effect() -> u32 {
        let name: Vec<u16> = "Preferred DropEffect\0".encode_utf16().collect();
        // SAFETY: the name ends with a zero
        unsafe { RegisterClipboardFormatW(name.as_ptr()) }
    }

    fn put(_open: &Open, format: u32, data: &[u8]) -> bool {
        // SAFETY: the block has the length of `data`; the clipboard owns it once it took it, else it is freed
        unsafe {
            let mem = GlobalAlloc(2, data.len());
            let at = if mem.is_null() { std::ptr::null_mut() } else { GlobalLock(mem) };
            if at.is_null() {
                return false;
            }
            std::ptr::copy_nonoverlapping(data.as_ptr(), at, data.len());
            GlobalUnlock(mem);
            let ok = !SetClipboardData(format, mem).is_null();
            if !ok {
                GlobalFree(mem);
            }
            ok
        }
    }

    pub fn write(f: &Files) -> bool {
        use std::os::windows::ffi::OsStrExt;
        // DROPFILES: where the names begin, a point, two switches (the last: names in UTF-16)
        let mut drop: Vec<u8> = [20u32, 0, 0, 0, 1].iter().flat_map(|n| n.to_le_bytes()).collect();
        for p in &f.paths {
            drop.extend(p.as_os_str().encode_wide().chain([0]).flat_map(u16::to_le_bytes));
        }
        drop.extend([0, 0]);
        let text = f.paths.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join("\r\n");
        let text: Vec<u8> = text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect();
        let Some(open) = Open::new() else { return false };
        // SAFETY: the clipboard is open
        unsafe { EmptyClipboard() };
        // 2 = move, 5 = copy or link
        let how = if f.cut { 2u32 } else { 5 }.to_le_bytes();
        put(&open, CF_HDROP, &drop) && put(&open, effect(), &how) && put(&open, CF_UNICODETEXT, &text)
    }

    pub fn read() -> Option<Files> {
        let _open = Open::new()?;
        // SAFETY: the clipboard is open; the names are read with the lengths the system gives
        unsafe {
            let drop = GetClipboardData(CF_HDROP);
            if drop.is_null() {
                return None;
            }
            let count = DragQueryFileW(drop, u32::MAX, std::ptr::null_mut(), 0);
            let name = |n: u32| {
                let len = DragQueryFileW(drop, n, std::ptr::null_mut(), 0);
                let mut buf = vec![0u16; len as usize + 1];
                let got = DragQueryFileW(drop, n, buf.as_mut_ptr(), len + 1) as usize;
                let s: std::ffi::OsString = std::os::windows::ffi::OsStringExt::from_wide(&buf[..got.min(buf.len())]);
                PathBuf::from(s)
            };
            let paths = (0..count).map(name).collect();
            let mem = GetClipboardData(effect());
            let mut cut = false;
            if !mem.is_null() && GlobalSize(mem) >= 4 {
                let at = GlobalLock(mem);
                if !at.is_null() {
                    cut = at.cast::<u32>().read_unaligned() & 2 != 0;
                    GlobalUnlock(mem);
                }
            }
            Some(Files { paths, cut })
        }
    }

    pub fn clear() {
        if let Some(_open) = Open::new() {
            // SAFETY: the clipboard is open
            unsafe { EmptyClipboard() };
        }
    }

    /// The text of the clipboard, up to its end mark.
    pub fn text() -> Option<String> {
        let _open = Open::new()?;
        // SAFETY: the clipboard is open; the text is read up to its zero unit and the lock is given back
        unsafe {
            let mem = GetClipboardData(CF_UNICODETEXT);
            if mem.is_null() {
                return None;
            }
            let at = GlobalLock(mem).cast::<u16>();
            if at.is_null() {
                return None;
            }
            let units = std::slice::from_raw_parts(at, GlobalSize(mem) / 2);
            let end = units.iter().position(|&u| u == 0).unwrap_or(units.len());
            let text = String::from_utf16_lossy(&units[..end]);
            GlobalUnlock(mem);
            Some(text)
        }
    }
}

/// Wayland compositors that let programs manage the clipboard, and X11 for all others: a desktop without that
/// protocol (GNOME) hands the clipboard on between its X11 and its Wayland programs.
#[cfg(all(unix, not(target_os = "macos")))]
#[cfg_attr(test, allow(dead_code))]
pub mod real {
    use super::{from_list, to_list, uri, Files};
    use std::io::Read;
    use std::time::{Duration, Instant};
    use wl_clipboard_rs::{copy, paste};

    const GNOME: &str = "x-special/gnome-copied-files";
    pub const LIST: &str = "text/uri-list";
    const KDE: &str = "application/x-kde-cutselection";
    const TEXT: [&str; 3] = ["text/plain;charset=utf-8", "text/plain", "UTF8_STRING"];
    /// How long another program may take to answer.
    const WAIT: Duration = Duration::from_millis(700);

    /// The files in every form the file managers know.
    fn forms(f: &Files) -> Vec<(&'static str, Vec<u8>)> {
        let uris: Vec<String> = f.paths.iter().map(|p| uri(p)).collect();
        let text = f.paths.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join("\n");
        let gnome = format!("{}\n{}", if f.cut { "cut" } else { "copy" }, uris.join("\n"));
        let mut v = vec![(GNOME, gnome.into_bytes()), (LIST, to_list(&f.paths)), (KDE, vec![b'0' + f.cut as u8])];
        v.extend(TEXT.map(|t| (t, text.clone().into_bytes())));
        v
    }

    fn parse(
        gnome: Option<Vec<u8>>,
        list: impl FnOnce() -> Option<Vec<u8>>,
        kde: impl FnOnce() -> bool,
    ) -> Option<Files> {
        let text = |b: Vec<u8>| String::from_utf8_lossy(&b).into_owned();
        if let Some((how, rest)) = gnome.map(text).as_deref().and_then(|t| t.split_once('\n')) {
            return Some(Files { paths: from_list(rest), cut: how.trim() == "cut" });
        }
        let paths = from_list(&text(list()?));
        Some(Files { paths, cut: kde() })
    }

    fn on_wayland() -> bool {
        std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty())
    }

    pub fn write(f: &Files) -> bool {
        let forms = forms(f);
        if on_wayland() {
            let source = |(mime, data): &(&str, Vec<u8>)| copy::MimeSource {
                source: copy::Source::Bytes(data.clone().into()),
                mime_type: copy::MimeType::Specific(mime.to_string()),
            };
            let mut o = copy::Options::new();
            o.omit_additional_text_mime_types(true);
            if o.copy_multi(forms.iter().map(source).collect()).is_ok() {
                return true;
            }
        }
        x11::own(forms).is_ok()
    }

    pub fn read() -> Option<Files> {
        if on_wayland() {
            match wl_get(GNOME) {
                // the compositor does not let programs look: the way over X11 is left
                Err(()) => {}
                Ok(gnome) => {
                    let kde = || wl_get(KDE).ok().flatten().is_some_and(|b| b.starts_with(b"1"));
                    return parse(gnome, || wl_get(LIST).ok().flatten(), kde);
                }
            }
        }
        let x = x11::Asker::new().ok()?;
        parse(x.get(GNOME), || x.get(LIST), || x.get(KDE).is_some_and(|b| b.starts_with(b"1")))
    }

    /// The program ends: what it put on the clipboard stays there if the desktop has a manager for it.
    pub fn hand_over() {
        let _ = x11::hand_over();
    }

    pub fn clear() {
        if !(on_wayland() && copy::clear(copy::ClipboardType::Regular, copy::Seat::All).is_ok()) {
            let _ = x11::own(Vec::new());
        }
    }

    /// The text of the clipboard: over Wayland when the compositor lets programs look, else over X11.
    pub fn text() -> Option<String> {
        let wayland = if on_wayland() { wl_get(TEXT[0]).ok().flatten() } else { None };
        let raw = wayland.or_else(|| x11::Asker::new().ok()?.get(TEXT[2]));
        raw.map(|b| String::from_utf8_lossy(&b).into_owned()).filter(|t| !t.is_empty())
    }

    /// The clipboard in one form; Err = this compositor shows it to nobody.
    fn wl_get(mime: &'static str) -> Result<Option<Vec<u8>>, ()> {
        use paste::Error::{ClipboardEmpty, NoMimeType, NoSeats};
        let (tx, rx) = std::sync::mpsc::channel();
        // the program that owns the clipboard writes into a pipe; one that hangs must not stop the window
        std::thread::spawn(move || {
            let seat = paste::Seat::Unspecified;
            let _ = tx.send(
                match paste::get_contents(paste::ClipboardType::Regular, seat, paste::MimeType::Specific(mime)) {
                    Ok((mut pipe, _)) => {
                        let mut b = Vec::new();
                        Ok(pipe.read_to_end(&mut b).ok().map(|_| b))
                    }
                    Err(ClipboardEmpty | NoMimeType | NoSeats) => Ok(None),
                    Err(_) => Err(()),
                },
            );
        });
        rx.recv_timeout(WAIT).unwrap_or(Ok(None))
    }

    pub mod x11 {
        use super::{Duration, Instant, WAIT};
        use std::sync::mpsc::{channel, Receiver};
        use std::sync::{Arc, Mutex};
        use x11rb::connection::{Connection, RequestConnection};
        use x11rb::protocol::xproto::*;
        use x11rb::protocol::Event;
        use x11rb::rust_connection::RustConnection;
        use x11rb::wrapper::ConnectionExt as _;
        use x11rb::{COPY_DEPTH_FROM_PARENT, CURRENT_TIME, NONE};

        pub type Res<T> = Result<T, Box<dyn std::error::Error>>;

        /// A connection of its own with a window nobody sees.
        pub fn open() -> Res<(RustConnection, Window)> {
            let (c, screen) = x11rb::connect(None)?;
            let (win, root) = (c.generate_id()?, c.setup().roots[screen].root);
            let events = CreateWindowAux::new().event_mask(EventMask::PROPERTY_CHANGE);
            c.create_window(COPY_DEPTH_FROM_PARENT, win, root, 0, 0, 1, 1, 0, WindowClass::INPUT_OUTPUT, 0, &events)?;
            Ok((c, win))
        }

        pub fn atom(c: &RustConnection, name: &str) -> Res<Atom> {
            Ok(c.intern_atom(false, name.as_bytes())?.reply()?.atom)
        }

        /// What this program put on the clipboard last, and how to hear that the clipboard manager has it.
        struct Held {
            c: Arc<RustConnection>,
            win: Window,
            forms: Vec<Atom>,
            /// closed as soon as another program has the clipboard
            saved: Receiver<()>,
        }

        static HELD: Mutex<Option<Held>> = Mutex::new(None);

        /// Leaves the clipboard to the desktop's manager, if there is one, before the program ends.
        pub fn hand_over() -> Res<()> {
            let Some(h) = HELD.lock().map_err(|e| e.to_string())?.take() else { return Ok(()) };
            let c = &h.c;
            let owner = |name: &str| Res::Ok(c.get_selection_owner(atom(c, name)?)?.reply()?.owner);
            if owner("CLIPBOARD")? != h.win || owner("CLIPBOARD_MANAGER")? == NONE {
                return Ok(());
            }
            let (manager, save, slot) =
                (atom(c, "CLIPBOARD_MANAGER")?, atom(c, "SAVE_TARGETS")?, atom(c, "TWIN_PANEL")?);
            c.change_property32(PropMode::REPLACE, h.win, slot, AtomEnum::ATOM, &h.forms)?;
            c.convert_selection(h.win, manager, save, slot, CURRENT_TIME)?;
            c.flush()?;
            // meanwhile the thread below answers the manager; one that hangs does not hold up the end for long
            let _ = h.saved.recv_timeout(WAIT);
            Ok(())
        }

        /// Takes the clipboard and answers for it until another program takes it. Without forms it is just emptied.
        pub fn own(forms: Vec<(&'static str, Vec<u8>)>) -> Res<()> {
            let (c, win) = open()?;
            let clip = atom(&c, "CLIPBOARD")?;
            let names = Names { targets: atom(&c, "TARGETS")?, multiple: atom(&c, "MULTIPLE")? };
            let forms = forms.into_iter().map(|(n, d)| Ok((atom(&c, n)?, d))).collect::<Res<Vec<_>>>()?;
            c.set_selection_owner(win, clip, CURRENT_TIME)?;
            if c.get_selection_owner(clip)?.reply()?.owner != win {
                return Err("the clipboard stays with another program".into());
            }
            let mut held = HELD.lock().map_err(|e| e.to_string())?;
            *held = None;
            // ponytail: without a manager (and under Wayland, which knows no handing over) the clipboard is empty once
            // the program has ended
            if !forms.is_empty() {
                let (tx, saved) = channel();
                let c = Arc::new(c);
                *held = Some(Held { c: c.clone(), win, forms: forms.iter().map(|f| f.0).collect(), saved });
                std::thread::spawn(move || loop {
                    match c.wait_for_event() {
                        // a program that is gone again is no reason to stop
                        Ok(Event::SelectionRequest(r)) => drop(serve(&c, &names, &forms, &r)),
                        // the manager's answer to hand_over
                        Ok(Event::SelectionNotify(_)) => drop(tx.send(())),
                        Ok(Event::SelectionClear(_)) | Err(_) => return,
                        Ok(_) => {}
                    }
                });
            }
            Ok(())
        }

        pub struct Names {
            pub targets: Atom,
            pub multiple: Atom,
        }

        /// Lays one form into a property of the program that asks; false = there is no such form.
        fn put(c: &RustConnection, n: &Names, forms: &[(Atom, Vec<u8>)], at: (Window, Atom), form: Atom) -> Res<bool> {
            // ponytail: one piece per answer; a list beyond the server's limit (16 MB as a rule) is refused
            let fits = |f: &&(Atom, Vec<u8>)| f.0 == form && f.1.len() + 64 < c.maximum_request_bytes();
            if form == n.targets {
                let all: Vec<Atom> = forms.iter().map(|f| f.0).chain([n.targets, n.multiple]).collect();
                c.change_property32(PropMode::REPLACE, at.0, at.1, AtomEnum::ATOM, &all)?;
            } else if let Some((_, data)) = forms.iter().find(fits) {
                c.change_property8(PropMode::REPLACE, at.0, at.1, form, data)?;
            } else {
                return Ok(false);
            }
            Ok(true)
        }

        /// Several forms at once: the property holds pairs of a form and the property it is to go to. Managers ask so.
        fn put_all(c: &RustConnection, n: &Names, forms: &[(Atom, Vec<u8>)], win: Window, prop: Atom) -> Res<bool> {
            let asked = c.get_property(false, win, prop, AtomEnum::ANY, 0, 512)?.reply()?;
            let mut pairs: Vec<Atom> = asked.value32().map(Iterator::collect).unwrap_or_default();
            for p in pairs.as_chunks_mut::<2>().0 {
                if p[1] != NONE && !put(c, n, forms, (win, p[1]), p[0])? {
                    p[1] = NONE;
                }
            }
            c.change_property32(PropMode::REPLACE, win, prop, asked.type_, &pairs)?;
            Ok(!pairs.is_empty())
        }

        /// Answers a program that asks for what this one offers.
        pub fn serve(c: &RustConnection, n: &Names, forms: &[(Atom, Vec<u8>)], r: &SelectionRequestEvent) -> Res<()> {
            // old programs name no property and expect the name of the target
            let mut prop = if r.property == NONE { r.target } else { r.property };
            let done = if r.target == n.multiple {
                r.property != NONE && put_all(c, n, forms, r.requestor, prop)?
            } else {
                put(c, n, forms, (r.requestor, prop), r.target)?
            };
            if !done {
                prop = NONE;
            }
            let note = SelectionNotifyEvent {
                response_type: SELECTION_NOTIFY_EVENT,
                sequence: 0,
                time: r.time,
                requestor: r.requestor,
                selection: r.selection,
                target: r.target,
                property: prop,
            };
            c.send_event(false, r.requestor, EventMask::NO_EVENT, note)?;
            c.flush()?;
            Ok(())
        }

        /// Asks the program that owns the clipboard.
        pub struct Asker {
            c: RustConnection,
            win: Window,
        }

        impl Asker {
            pub fn new() -> Res<Asker> {
                let (c, win) = open()?;
                Ok(Asker { c, win })
            }

            pub fn get(&self, form: &str) -> Option<Vec<u8>> {
                self.ask(form).ok().flatten()
            }

            fn ask(&self, form: &str) -> Res<Option<Vec<u8>>> {
                let c = &self.c;
                let (clip, form, slot) = (atom(c, "CLIPBOARD")?, atom(c, form)?, atom(c, "TWIN_PANEL")?);
                let incr = atom(c, "INCR")?;
                c.convert_selection(self.win, clip, form, slot, CURRENT_TIME)?;
                let end = Instant::now() + WAIT;
                let took = |e: &Event| matches!(e, Event::SelectionNotify(n) if n.property == slot);
                let none = |e: &Event| matches!(e, Event::SelectionNotify(n) if n.property == NONE);
                if !self.wait(end, |e| took(e) || none(e))?.is_some_and(|e| took(&e)) {
                    return Ok(None);
                }
                let first = self.take(slot)?;
                if first.0 != incr {
                    return Ok(Some(first.1));
                }
                // a long list comes in pieces, an empty one ends it
                let mut all = Vec::new();
                loop {
                    let end = Instant::now() + WAIT;
                    let new = |e: &Event| matches!(e, Event::PropertyNotify(n) if n.atom == slot && n.state == Property::NEW_VALUE);
                    if self.wait(end, new)?.is_none() || all.len() > 64 << 20 {
                        return Ok(None);
                    }
                    let piece = self.take(slot)?.1;
                    if piece.is_empty() {
                        return Ok(Some(all));
                    }
                    all.extend(piece);
                }
            }

            /// Reads the answer and removes it, which asks for the next piece.
            fn take(&self, slot: Atom) -> Res<(Atom, Vec<u8>)> {
                let r = self.c.get_property(true, self.win, slot, AtomEnum::ANY, 0, u32::MAX / 4)?.reply()?;
                self.c.flush()?;
                Ok((r.type_, r.value))
            }

            fn wait(&self, end: Instant, want: impl Fn(&Event) -> bool) -> Res<Option<Event>> {
                self.c.flush()?;
                while Instant::now() < end {
                    match self.c.poll_for_event()? {
                        Some(e) if want(&e) => return Ok(Some(e)),
                        Some(_) => {}
                        None => std::thread::sleep(Duration::from_millis(2)),
                    }
                }
                Ok(None)
            }
        }
    }

    /// Needs a display, so it is run by hand: `xvfb-run cargo test clipboard_of_x11 -- --ignored`.
    #[cfg(test)]
    #[test]
    #[ignore]
    fn clipboard_of_x11() {
        for cut in [true, false] {
            let f = Files { paths: vec!["/tmp/a b ü.txt".into(), "/tmp/c".into()], cut };
            assert!(write(&f));
            assert_eq!(read(), Some(f));
        }
        clear();
        assert_eq!(read(), None);
    }

    /// Copies as a program that then ends; run it with a clipboard manager, see `files_stay_after_the_end`.
    #[cfg(test)]
    #[test]
    #[ignore]
    fn copies_and_ends() {
        assert!(write(&Files { paths: vec!["/tmp/a b ü.txt".into(), "/tmp/c".into()], cut: true }));
        hand_over();
    }

    /// Needs a display and a clipboard manager (cinnamon-settings-daemon has one), so it is run by hand:
    /// `xvfb-run sh -c 'csd-clipboard & sleep 2; cargo test files_stay_after_the_end -- --ignored'`.
    #[cfg(test)]
    #[test]
    #[ignore]
    fn files_stay_after_the_end() {
        let me = std::env::current_exe().unwrap();
        let ran = std::process::Command::new(me).args(["copies_and_ends", "--ignored"]).status().unwrap();
        assert!(ran.success());
        let end = Instant::now() + 5 * WAIT;
        while read().is_none() && Instant::now() < end {}
        assert_eq!(read(), Some(Files { paths: vec!["/tmp/a b ü.txt".into(), "/tmp/c".into()], cut: true }));
    }

    #[cfg(test)]
    #[test]
    fn forms_of_other_file_managers() {
        let f = Files { paths: vec!["/a b".into(), "/c%".into()], cut: true };
        let v = forms(&f);
        assert_eq!(v[0].1, b"cut\nfile:///a%20b\nfile:///c%25");
        assert_eq!(parse(Some(v[0].1.clone()), || None, || false), Some(f.clone()));
        assert_eq!(
            parse(
                None,
                || Some(
                    b"# note\r\nfile:///a%20b\r\nhttp://x/\r\nfile://localhost/c%25\r\nfile://no.such.host/x\r\n"
                        .to_vec()
                ),
                || true
            ),
            Some(f)
        );
        assert_eq!(parse(None, || None, || true), None);
    }
}

impl App {
    /// Once a frame, before the keys: pasting files that came without text, and files dropped by other programs.
    pub fn clip_frame(&mut self, ctx: &egui::Context) {
        let is_paste = |k: &Key| matches!(k, Key::V | Key::Insert);
        let (told, up, dropped) = ctx.input(|i| {
            let told = |e: &egui::Event| match e {
                egui::Event::Paste(_) | egui::Event::PasteImage(_) => true,
                egui::Event::Key { key, pressed, .. } => *pressed && is_paste(key),
                _ => false,
            };
            let up = |e: &egui::Event| matches!(e, egui::Event::Key { key, pressed: false, .. } if is_paste(key));
            let dropped: Vec<PathBuf> = i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect();
            (i.events.iter().any(told), i.events.iter().any(up), dropped)
        });
        self.x.clip.seen |= told;
        // the window system keeps a paste key to itself when the clipboard has no text: only letting it go is seen
        if up && !std::mem::take(&mut self.x.clip.seen) && self.panels_have_keys(ctx) {
            self.paste_files();
        }
        if !dropped.is_empty() {
            self.dropped(dropped);
        }
        self.take_dropped(ctx);
    }

    /// Opens the window that asks what to do with the files that were dropped, for the side they were dropped on.
    fn take_dropped(&mut self, ctx: &egui::Context) {
        let Some((_, at)) = &self.x.clip.drop else { return };
        // while files hang on the mouse the window is not told where it is: wait for its first move afterwards
        let wait = Duration::from_millis(150).saturating_sub(at.elapsed());
        if !wait.is_zero() {
            return ctx.request_repaint_after(wait);
        }
        let Some((files, _)) = self.x.clip.drop.take() else { return };
        if self.idle(ctx) && self.rename.is_none() {
            let pos = ctx.input(|i| i.pointer.latest_pos());
            let over = |r: Option<egui::Rect>| pos.zip(r).is_some_and(|(q, r)| r.contains(q));
            let side = if over(self.x.rects[1 - self.active]) { 1 - self.active } else { self.active };
            copydlg::open_dropped(self, files, side);
        }
    }

    /// Files were dropped on the window: by another program, or those that left it just now came back.
    pub fn dropped(&mut self, files: Vec<PathBuf>) {
        match self.x.out.as_mut().filter(|o| o.is(&files)) {
            Some(o) => o.back = true,
            None => self.x.clip.drop = Some((files, Instant::now())),
        }
    }

    pub fn panels_have_keys(&self, ctx: &egui::Context) -> bool {
        self.idle(ctx) && self.rename.is_none() && !ctx.egui_wants_keyboard_input()
    }

    /// Copies or moves the files on the clipboard into the active panel's folder. False = there are none.
    pub fn paste_files(&mut self) -> bool {
        let Some(f) = read() else { return false };
        if self.in_zip() {
            return true;
        }
        let (de, dir) = (self.de, self.panels[self.active].dir.clone());
        let mut items = Vec::new();
        for s in f.paths {
            let Some(name) = s.file_name() else { continue };
            let mut d = dir.join(name);
            if s.is_dir() && dir.starts_with(&s) {
                let text = tr(de, "Ein Ordner passt nicht in sich selbst:", "A folder does not fit into itself:");
                self.error(format!("{text}\n{}", s.display()));
                return true;
            }
            if d == s {
                // cut and put back changes nothing; a copy beside the original gets a name of its own
                if f.cut {
                    continue;
                }
                d = fsops::free_name(&d);
            }
            items.push((s, d));
        }
        if !items.is_empty() {
            self.job = Some(Job::copy(tr(de, "Einfügen", "Paste"), items, f.cut));
        }
        if f.cut {
            clear();
        }
        self.clip = None;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::e2e::*;
    use crate::Dlg;

    #[test]
    fn addresses_and_back() {
        let p = PathBuf::from("/a b/ü%#.txt");
        assert_eq!(uri(&p), "file:///a%20b/%C3%BC%25%23.txt");
        if cfg!(unix) {
            assert_eq!(from_uri(&uri(&p)), Some(p));
            assert_eq!(from_uri("file://localhost/x%zz%2"), Some("/x%zz%2".into()));
        }
        assert_eq!((from_uri("http://x/y"), from_uri("file://")), (None, None));
        // files of another computer, and names that end early for the system
        assert_eq!((from_uri("file://no.such.host/x"), from_uri("file:///a%00b")), (None, None));
        assert!(from_uri(&format!("file://{}/x", host())).is_some());
        assert_eq!(from_list("# x\r\nfile:///c:/a\r\n\r\n").len(), 1);
        assert_eq!(to_list(&["/a b".into(), "/c".into()]), b"file:///a%20b\r\nfile:///c\r\n");
    }

    #[test]
    fn files_from_another_program_are_pasted() {
        let mut r = Rig::new("clip", &[("in/a.txt", "1"), ("in/b.txt", "2"), ("out/x.txt", "x")]);
        r.go(0, "out");
        let put = |r: &Rig, names: &[&str], cut| {
            let paths = names.iter().map(|n| r.p(n)).collect();
            FAKE.with(|c| *c.borrow_mut() = Some(Files { paths, cut }));
        };
        // Ctrl+V without text on the clipboard: only the key coming up is reported
        let up = egui::Event::Key { key: Key::V, physical_key: None, pressed: false, repeat: false, modifiers: CTRL };
        put(&r, &["in/a.txt"], false);
        r.run(vec![up.clone()], CTRL);
        r.settle();
        assert!(r.has("in/a.txt") && r.read("out/a.txt") == "1");
        put(&r, &["in/b.txt"], true);
        r.run(vec![up.clone()], CTRL);
        r.settle();
        assert!(!r.has("in/b.txt") && r.read("out/b.txt") == "2");
        assert_eq!(read(), None);
        // the same folder: a copy beside the original; text of the clipboard does not stand in the way
        put(&r, &["out/x.txt"], false);
        r.run(vec![egui::Event::Paste("out/x.txt".into())], NONE);
        r.run(vec![up], CTRL);
        r.settle();
        assert_eq!(r.names(0), ["..", "a.txt", "b.txt", "x.txt", "x (2).txt"]);
        // a folder never lands in itself
        put(&r, &["out"], false);
        r.run(vec![egui::Event::Paste("out".into())], NONE);
        r.settle();
        assert!(matches!(r.app.dlg, Dlg::Info { .. }) && r.app.job.is_none());
        r.key(Key::Escape, NONE);
        // Ctrl+X hands the files to the clipboard with their "cut"
        r.on("a.txt");
        r.run(vec![egui::Event::Cut], NONE);
        assert_eq!(read(), Some(Files { paths: vec![r.p("out/a.txt")], cut: true }));
        assert!(r.copied.is_empty());
        FAKE.with(|c| *c.borrow_mut() = None);
    }

    #[test]
    fn dropped_files_open_the_copy_window() {
        let mut r = Rig::new("drop", &[("in/a.txt", "1"), ("in/b.txt", "2"), ("out/", "")]);
        r.go(0, "out");
        r.app.x.clip.drop = Some((vec![r.p("in/a.txt"), r.p("in/b.txt")], Instant::now() - Duration::from_secs(1)));
        r.settle();
        let want = r.p("out/*.*").display().to_string();
        assert_eq!(copydlg::target_of(&r.app.dlg), Some(want.as_str()));
        r.key(Key::Enter, NONE);
        r.settle();
        assert!(r.has("out/a.txt") && r.has("out/b.txt") && r.has("in/a.txt"));
    }
}
