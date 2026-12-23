//! Drags that cross the edge of the window: the window system carries the files to other programs. Under Wayland,
//! where the window library knows no drags at all, also those that come in (`wldrag`).
//!
//! What the other program does with the files is its own affair: nothing here ever deletes a source. A program that
//! says "moved" may have moved the files itself, or may only have picked the word.
use super::{egui, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::Arc;

/// A drag on its way, as the window and the thread that leads it see it.
#[derive(Default)]
pub struct Flight {
    /// the program under the mouse takes the files
    pub over: AtomicBool,
    /// Escape was pressed
    pub cancel: AtomicBool,
    /// dropped on this window again, to be moved: under Wayland only the compositor knows the keys then
    pub shift: AtomicBool,
    /// it is over; the panels read their folders again and switch this off
    pub done: AtomicBool,
}

/// How this window system drags.
pub enum Sys {
    #[cfg(windows)]
    Shell,
    #[cfg(all(unix, not(target_os = "macos")))]
    X11,
    #[cfg(all(unix, not(target_os = "macos")))]
    Wayland(super::wldrag::Wl),
    /// the drags of the tests: what was handed over
    #[cfg(test)]
    Fake(std::rc::Rc<std::cell::RefCell<Vec<Vec<PathBuf>>>>),
}

impl Sys {
    /// None = files do not leave the window here.
    // ponytail: macOS needs a drag session of AppKit; there files only move inside the window
    pub fn new(cc: &eframe::CreationContext<'_>) -> Option<Sys> {
        #[cfg(windows)]
        {
            let _ = cc;
            Some(Sys::Shell)
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            use winit::raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
            match (cc.display_handle().ok()?.as_raw(), cc.window_handle().ok()?.as_raw()) {
                (RawDisplayHandle::Wayland(d), RawWindowHandle::Wayland(w)) => {
                    // SAFETY: both belong to the window; `Wl` ends with the program's window, before they do
                    unsafe { super::wldrag::Wl::of(d.display, w.surface, cc.egui_ctx.clone()) }.map(Sys::Wayland)
                }
                (RawDisplayHandle::Xlib(_) | RawDisplayHandle::Xcb(_), _) => Some(Sys::X11),
                _ => None,
            }
        }
        #[cfg(target_os = "macos")]
        {
            let _ = cc;
            None
        }
    }

    /// Hands the files to the window system while the left button is held; under Windows this returns when they are
    /// dropped. None = it does not take them.
    pub fn start(&self, paths: &[PathBuf], ctx: &egui::Context) -> Option<Arc<Flight>> {
        let _ = (paths, ctx);
        match self {
            #[cfg(windows)]
            Sys::Shell => {
                super::sys::drag_files(paths).ok()?;
                let f = Flight::default();
                f.done.store(true, Relaxed);
                Some(Arc::new(f))
            }
            #[cfg(all(unix, not(target_os = "macos")))]
            Sys::X11 => {
                let f = Arc::new(Flight::default());
                let (list, flight, ctx) = (super::clip::to_list(paths), f.clone(), ctx.clone());
                std::thread::spawn(move || {
                    let _ = super::xdnd::drag(list, &flight, &ctx);
                    flight.done.store(true, Relaxed);
                    ctx.request_repaint();
                });
                Some(f)
            }
            #[cfg(all(unix, not(target_os = "macos")))]
            Sys::Wayland(w) => w.start(paths),
            #[cfg(test)]
            Sys::Fake(seen) => {
                seen.borrow_mut().push(paths.to_vec());
                Some(Arc::new(Flight::default()))
            }
            #[cfg(target_os = "macos")]
            #[allow(unreachable_patterns)]
            _ => None,
        }
    }

    /// Escape was pressed; most window systems see to that themselves.
    pub fn cancel(&self, f: &Flight) {
        f.cancel.store(true, Relaxed);
        #[cfg(all(unix, not(target_os = "macos")))]
        if let Sys::Wayland(w) = self {
            w.cancel();
        }
    }

    /// Before each frame: what a drag did over the window that the window library does not tell. Returns the files
    /// that were let go over it.
    pub fn input(&self, ctx: &egui::Context, raw: &mut egui::RawInput) -> Vec<PathBuf> {
        let _ = (ctx, &raw);
        #[cfg(all(unix, not(target_os = "macos")))]
        if let Sys::Wayland(w) = self {
            return w.input(ctx, raw);
        }
        Vec::new()
    }
}

/// Files of a panel that left the window.
pub struct Out {
    pub side: usize,
    pub paths: Vec<PathBuf>,
    pub flight: Arc<Flight>,
    /// they were dropped on this window again
    pub back: bool,
}

impl Out {
    /// Whether these dropped files are the ones that left; the window library follows links in their paths.
    pub fn is(&self, files: &[PathBuf]) -> bool {
        let real = |p: &PathBuf| p.canonicalize().unwrap_or_else(|_| p.clone());
        self.paths.len() == files.len() && self.paths.iter().zip(files).all(|(a, b)| a == b || real(a) == real(b))
    }
}
