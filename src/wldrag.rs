//! Drags under Wayland, in both directions; winit knows none there. This module has a queue of its own on the window's
//! connection, with its own objects for seat, pointer and drags, as egui's clipboard does it: nothing of winit's or
//! the clipboard's is touched. A thread waits for its events and hands what concerns the window to the next frame.
//!
//! The clipboard has a wl_data_device of its own, and compositors differ in what they do with the second one of a
//! program (looked up in their sources):
//! - wlroots, smithay: both hear of drags. Weston: the newest does.
//! - KWin: only the first hears of drags, both of the clipboard. So this one is made before egui starts: `run_first`.
//! - Mutter: a new one drives an older one out of its list, for good, unless the program has the keyboard: made at the
//!   wrong moment it would take the clipboard away. Of those in the list the first hears of drags, and the order turns
//!   round with each change of the keyboard. One in front of and one behind the clipboard's stand in either order.
//! - Hyprland: only the first hears anything, drags and clipboard. That stays the clipboard's: files can be dragged
//!   out of the window there, but not in.
//!
//! So elsewhere than on KWin they are made once the window has the keyboard, when the clipboard has its own already;
//! at once where there is no keyboard.
use crate::clip::real::LIST;
use crate::clip::{from_list, to_list};
use crate::osdrag::Flight;
use eframe::egui;
use std::cell::Cell;
use std::ffi::c_void;
use std::io::{PipeReader, PipeWriter, Read, Write};
use std::os::fd::{AsFd, AsRawFd};
use std::path::PathBuf;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};
use wayland_client::backend::{Backend, ObjectId};
use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::protocol::wl_data_device_manager::{DndAction, WlDataDeviceManager};
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::protocol::{wl_callback, wl_data_device, wl_data_offer, wl_data_source, wl_keyboard, wl_pointer};
use wayland_client::protocol::{wl_seat, wl_surface};
use wayland_client::{event_created_child, Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum};
use winit::raw_window_handle::{HasDisplayHandle, RawDisplayHandle};
use wl_callback::WlCallback;
use wl_data_device::WlDataDevice;
use wl_data_offer::WlDataOffer;
use wl_data_source::WlDataSource;
use wl_keyboard::WlKeyboard;
use wl_pointer::WlPointer;
use wl_seat::WlSeat;
use wl_surface::WlSurface;

/// BTN_LEFT
const LEFT: u32 = 0x110;
/// How long another program may take to write the list of its files, and how long the list may be.
const WAIT: Duration = Duration::from_secs(5);
const MOST: usize = 16 << 20;

/// What a drag did over the window; places count from its corner, in the units of the compositor.
enum Note {
    Move(f64, f64),
    Gone,
    /// files were let go over the window
    Drop(Vec<PathBuf>),
    /// the button that held the files of this window is up: the window itself is not told
    Up,
}

/// The drags of this program's window; the thread ends with it.
pub struct Wl {
    state: Arc<Mutex<State>>,
    conn: Connection,
    notes: Receiver<Note>,
    /// closing this end wakes the thread and ends it
    stop: Option<PipeWriter>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Wl {
    /// None = this compositor has no drags.
    ///
    /// # Safety
    /// `display` is the live wl_display of the window, and outlives what is returned.
    unsafe fn new(display: NonNull<c_void>, first: bool) -> Option<Wl> {
        let conn = Connection::from_backend(Backend::from_foreign_display(display.as_ptr().cast()));
        let (globals, queue) = registry_queue_init::<State>(&conn).ok()?;
        let qh = queue.handle();
        let manager = globals.bind::<WlDataDeviceManager, _, _>(&qh, 1..=3, ()).ok()?;
        let (tx, notes) = channel();
        let all = globals.contents().clone_list();
        let most = match (first, all.iter().any(|g| g.interface == "gtk_shell1")) {
            (true, _) => 0,
            (_, true) => 2,
            _ => 1,
        };
        let seats = Vec::new();
        let mut state = State { qh, window: None, manager, tx, most, seats, press: None, hover: None, out: None };
        for g in all.iter().filter(|g| g.interface == WlSeat::interface().name) {
            state.seat(globals.registry(), g.name, g.version);
        }
        let state = Arc::new(Mutex::new(state));
        let (wake, stop) = std::io::pipe().ok()?;
        let shared = state.clone();
        let thread = std::thread::Builder::new().name("drag".into()).spawn(move || run(queue, &shared, &wake)).ok()?;
        Some(Wl { state, conn, notes, stop: Some(stop), thread: Some(thread) })
    }

    /// The drags of this window; those made by `run_first` if there are any.
    ///
    /// # Safety
    /// `display` and `surface` are the live wl_display and wl_surface of the window, and outlive what is returned.
    pub unsafe fn of(display: NonNull<c_void>, surface: NonNull<c_void>, ctx: egui::Context) -> Option<Wl> {
        let main = ObjectId::from_ptr(WlSurface::interface(), surface.as_ptr().cast()).ok()?;
        let w = FIRST.take().or_else(|| Wl::new(display, false))?;
        w.state.lock().unwrap_or_else(PoisonError::into_inner).window = Some((main, ctx));
        Some(w)
    }

    /// Files leave the window with the button that is held on it.
    pub fn start(&self, paths: &[PathBuf]) -> Option<Arc<Flight>> {
        let f = self.state.lock().unwrap_or_else(PoisonError::into_inner).start(&self.conn, paths);
        let _ = self.conn.flush();
        f
    }

    /// The files stay here after all.
    pub fn cancel(&self) {
        self.state.lock().unwrap_or_else(PoisonError::into_inner).close_out();
        let _ = self.conn.flush();
    }

    /// Puts what the drags did into the input of the next frame, as winit does it under X11. Returns the files that
    /// were let go over the window.
    pub fn input(&self, ctx: &egui::Context, raw: &mut egui::RawInput) -> Vec<PathBuf> {
        let mut files = Vec::new();
        let mut at = ctx.input(|i| i.pointer.latest_pos());
        // the compositor counts in points of the desktop, egui in points of the window's own zoom
        let k = 1.0 / ctx.zoom_factor();
        for n in self.notes.try_iter() {
            match n {
                Note::Move(x, y) => at = Some(egui::pos2(x as f32 * k, y as f32 * k)),
                Note::Gone => at = None,
                Note::Drop(f) => files.extend(f),
                Note::Up => {
                    let pos = at.unwrap_or(egui::pos2(-1.0, -1.0));
                    let (button, modifiers) = (egui::PointerButton::Primary, ctx.input(|i| i.modifiers));
                    raw.events.push(egui::Event::PointerButton { pos, button, pressed: false, modifiers });
                }
            }
            raw.events.push(at.map_or(egui::Event::PointerGone, egui::Event::PointerMoved));
        }
        files
    }
}

impl Drop for Wl {
    fn drop(&mut self) {
        self.stop = None;
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Reads the events of the queue until the other end of `wake` closes or the connection breaks.
fn run(mut queue: EventQueue<State>, state: &Mutex<State>, wake: &PipeReader) {
    loop {
        let done = queue.dispatch_pending(&mut state.lock().unwrap_or_else(PoisonError::into_inner));
        // a full socket is written on with the next event
        let _ = queue.flush();
        if done.is_err() {
            break;
        }
        // none = events came in meanwhile
        let Some(guard) = queue.prepare_read() else { continue };
        let ready = [guard.connection_fd().as_raw_fd(), wake.as_raw_fd()];
        let mut fds = ready.map(|fd| libc::pollfd { fd, events: libc::POLLIN, revents: 0 });
        // SAFETY: two entries, both open for as long as the call lasts
        let n = unsafe { libc::poll(fds.as_mut_ptr(), 2, -1) };
        if fds[1].revents != 0 || (n < 0 && std::io::Error::last_os_error().raw_os_error() != Some(libc::EINTR)) {
            break;
        }
        // another thread may have read them already, which is no error worth ending for
        if fds[0].revents != 0 && guard.read().is_err_and(|e| !would_block(&e)) {
            break;
        }
    }
    state.lock().unwrap_or_else(PoisonError::into_inner).end();
    let _ = queue.flush();
}

fn would_block(e: &wayland_client::backend::WaylandError) -> bool {
    use wayland_client::backend::WaylandError::Io;
    matches!(e, Io(e) if e.kind() == std::io::ErrorKind::WouldBlock)
}

thread_local! {
    /// what `run_first` made before the window
    static FIRST: Cell<Option<Wl>> = const { Cell::new(None) };
}

/// Whether the desktop is one where the objects of this module must be there first.
pub fn must_be_first() -> bool {
    let is = |k: &str, f: fn(&str) -> bool| std::env::var(k).is_ok_and(|v| f(&v));
    is("WAYLAND_DISPLAY", |v| !v.is_empty()) && is("XDG_CURRENT_DESKTOP", |v| v.split(':').any(|d| d == "KDE"))
}

/// Runs the program as `eframe::run_native` does, with the drags of this module made before egui's clipboard.
pub fn run_first(name: &str, options: eframe::NativeOptions, app: eframe::AppCreator<'_>) -> eframe::Result {
    use winit::platform::run_on_demand::EventLoopExtRunOnDemand;
    let mut events = winit::event_loop::EventLoop::<eframe::UserEvent>::with_user_event().build()?;
    if let Ok(RawDisplayHandle::Wayland(d)) = events.display_handle().map(|h| h.as_raw()) {
        // SAFETY: the event loop keeps the display; what is made here ends with the window or below, before it does
        FIRST.set(unsafe { Wl::new(d.display, true) });
    }
    let made = Cell::new(false);
    let app: eframe::AppCreator<'_> = Box::new(|cc| {
        made.set(true);
        app(cc)
    });
    let done = events.run_app_on_demand(&mut eframe::create_native(name, options, app, &events));
    FIRST.set(None);
    done?;
    // this way eframe only logs why there is no window
    made.get().then_some(()).ok_or_else(|| eframe::Error::AppCreation("no window could be opened".into()))
}

struct Seat {
    name: u32,
    seat: WlSeat,
    pointer: Option<WlPointer>,
    keyboard: Option<WlKeyboard>,
    /// a window of this program has the keyboard
    focus: bool,
    drags: Vec<Drags>,
}

/// An object that hears of drags.
struct Drags {
    device: WlDataDevice,
    /// made while the window has the keyboard: it hears of the clipboard only the next time
    fresh: bool,
    /// it heard of the clipboard since the window got the keyboard
    heard: bool,
}

/// The left button held on the window: what a drag begins with.
struct Press {
    serial: u32,
    seat: u32,
}

/// The files of this window on their way.
struct Out {
    source: WlDataSource,
    paths: Vec<PathBuf>,
    flight: Arc<Flight>,
    /// the button is still held
    down: bool,
}

struct State {
    qh: QueueHandle<State>,
    /// the surface of the window itself, without the frame around it
    window: Option<(ObjectId, egui::Context)>,
    manager: WlDataDeviceManager,
    tx: Sender<Note>,
    /// how many objects for drags a seat gets once the window has the keyboard; 0 = one at once
    most: usize,
    seats: Vec<Seat>,
    press: Option<Press>,
    /// what hangs over the window, and whether it can be taken
    hover: Option<(WlDataOffer, bool)>,
    out: Option<Out>,
}

/// What is known of an offer: whether it has a list of files, and what the compositor chose to do.
#[derive(Default)]
struct Offer {
    list: AtomicBool,
    action: AtomicU32,
}

impl State {
    fn tell(&self, n: Note) {
        let _ = self.tx.send(n);
        self.repaint();
    }

    fn repaint(&self) {
        if let Some((_, ctx)) = &self.window {
            ctx.request_repaint();
        }
    }

    fn seat(&mut self, registry: &WlRegistry, name: u32, version: u32) {
        let seat: WlSeat = registry.bind(name, version.min(5), &self.qh, name);
        self.seats.push(Seat { name, seat, pointer: None, keyboard: None, focus: false, drags: vec![] });
        if self.most == 0 {
            self.add_drags(name);
        }
    }

    fn add_drags(&mut self, seat: u32) {
        if let Some(s) = self.seats.iter_mut().find(|s| s.name == seat) {
            let device = self.manager.get_data_device(&s.seat, &self.qh, seat);
            s.drags.push(Drags { device, fresh: true, heard: false });
        }
    }

    /// The window still has the keyboard after the compositor answered: the moment to make what is missing.
    fn settled(&mut self, seat: u32) {
        if self.seats.iter().any(|s| s.name == seat && s.focus && s.drags.len() < self.most) {
            self.add_drags(seat);
        }
    }

    fn start(&mut self, conn: &Connection, paths: &[PathBuf]) -> Option<Arc<Flight>> {
        let p = self.press.take()?;
        let seat = self.seats.iter().find(|s| s.name == p.seat)?;
        let drags = &seat.drags.first()?.device;
        let origin = WlSurface::from_id(conn, self.window.as_ref()?.0.clone()).ok()?;
        let source = self.manager.create_data_source(&self.qh, ());
        source.offer(LIST.into());
        if source.version() >= 3 {
            source.set_actions(DndAction::Copy | DndAction::Move);
        }
        drags.start_drag(Some(&source), &origin, None, p.serial);
        let flight = Arc::new(Flight::default());
        self.close_out();
        self.out = Some(Out { source, paths: paths.to_vec(), flight: flight.clone(), down: true });
        Some(flight)
    }

    /// The button is up; the window hears it once.
    fn up(&mut self) {
        if self.out.as_mut().is_some_and(|o| std::mem::take(&mut o.down)) {
            self.tell(Note::Up);
        }
    }

    /// The drag of this window is over.
    fn close_out(&mut self) {
        self.up();
        if let Some(o) = self.out.take() {
            o.source.destroy();
            o.flight.over.store(false, Relaxed);
            o.flight.done.store(true, Relaxed);
            self.repaint();
        }
    }

    /// Something hangs over the window from now on.
    fn enter(&mut self, serial: u32, over_main: bool, offer: Option<WlDataOffer>) {
        self.leave();
        let Some(offer) = offer else { return };
        let takes = over_main && offer.data::<Offer>().is_some_and(|o| o.list.load(Relaxed));
        offer.accept(serial, takes.then(|| LIST.into()));
        if takes && offer.version() >= 3 {
            // the files of other programs are copied, as everywhere here; the own ones may also be moved
            let own = if self.out.is_some() { DndAction::Move } else { DndAction::None };
            offer.set_actions(DndAction::Copy | own, DndAction::Copy);
        }
        // one that is not taken is kept as well: giving it back now would end the drag for some compositors
        self.hover = Some((offer, takes));
    }

    fn leave(&mut self) {
        if let Some((o, _)) = self.hover.take() {
            o.destroy();
        }
    }

    /// Files hang over the window.
    fn over(&self) -> bool {
        self.hover.as_ref().is_some_and(|h| h.1)
    }

    fn dropped(&mut self, conn: &Connection) {
        if !self.over() {
            return self.leave();
        }
        let Some((offer, _)) = self.hover.take() else { return };
        if let Some(o) = &self.out {
            // the own files need no way through a pipe
            o.flight.shift.store(action(&offer) == DndAction::Move.bits(), Relaxed);
            self.tell(Note::Drop(o.paths.clone()));
            self.up();
            return finish(&offer, true);
        }
        let Ok((pipe, end)) = std::io::pipe() else { return finish(&offer, false) };
        offer.receive(LIST.into(), end.as_fd());
        let (tx, window, conn) = (self.tx.clone(), self.window.clone(), conn.clone());
        let _ = conn.flush();
        drop(end);
        // the other program writes when it likes to
        std::thread::spawn(move || {
            let files = read_all(pipe).map(|b| from_list(&String::from_utf8_lossy(&b))).unwrap_or_default();
            // what is not there cannot be copied
            let files: Vec<PathBuf> = files.into_iter().filter(|p| p.symlink_metadata().is_ok()).collect();
            finish(&offer, !files.is_empty());
            let _ = conn.flush();
            if !files.is_empty() {
                let _ = tx.send(Note::Drop(files));
                if let Some((_, ctx)) = window {
                    ctx.request_repaint();
                }
            }
        });
    }

    /// Gives back all objects.
    fn end(&mut self) {
        self.close_out();
        self.leave();
        for s in self.seats.drain(..) {
            s.end();
        }
    }
}

impl Seat {
    fn end(self) {
        if let Some(p) = self.pointer.filter(|p| p.version() >= 3) {
            p.release();
        }
        if let Some(k) = self.keyboard.filter(|k| k.version() >= 3) {
            k.release();
        }
        self.drags.into_iter().for_each(Drags::end);
        if self.seat.version() >= 5 {
            self.seat.release();
        }
    }
}

impl Drags {
    fn end(self) {
        if self.device.version() >= 2 {
            self.device.release();
        }
    }
}

fn action(offer: &WlDataOffer) -> u32 {
    offer.data::<Offer>().map_or(0, |o| o.action.load(Relaxed))
}

/// The other program hears that its files were taken; without that it knows the drag as cancelled. Saying so before the
/// compositor has chosen what to do would cost the connection.
fn finish(offer: &WlDataOffer, taken: bool) {
    if taken && offer.version() >= 3 && action(offer) != 0 {
        offer.finish();
    }
    offer.destroy();
}

/// All that comes out of a pipe within the time and size allowed; None = more, or the writer hangs.
fn read_all(mut pipe: PipeReader) -> Option<Vec<u8>> {
    let end = Instant::now() + WAIT;
    let (mut all, mut buf) = (Vec::new(), [0u8; 4096]);
    loop {
        let left = end.saturating_duration_since(Instant::now()).as_millis() as i32;
        let mut fd = libc::pollfd { fd: pipe.as_raw_fd(), events: libc::POLLIN, revents: 0 };
        // SAFETY: one entry, open for as long as the call lasts
        if unsafe { libc::poll(&mut fd, 1, left) } <= 0 {
            return None;
        }
        match pipe.read(&mut buf).ok()? {
            0 => return Some(all),
            n if all.len() + n > MOST => return None,
            n => all.extend(&buf[..n]),
        }
    }
}

impl Dispatch<WlRegistry, GlobalListContents> for State {
    fn event(
        s: &mut Self,
        registry: &WlRegistry,
        e: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match e {
            wl_registry::Event::Global { name, interface, version } if interface == WlSeat::interface().name => {
                s.seat(registry, name, version);
            }
            wl_registry::Event::GlobalRemove { name } => {
                if let Some(n) = s.seats.iter().position(|s| s.name == name) {
                    s.seats.remove(n).end();
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<WlDataDeviceManager, ()> for State {
    fn event(
        _: &mut Self,
        _: &WlDataDeviceManager,
        _: <WlDataDeviceManager as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WlSeat, u32> for State {
    fn event(s: &mut Self, seat: &WlSeat, e: wl_seat::Event, name: &u32, _: &Connection, qh: &QueueHandle<Self>) {
        let wl_seat::Event::Capabilities { capabilities: WEnum::Value(c) } = e else { return };
        let Some(me) = s.seats.iter_mut().find(|s| s.name == *name) else { return };
        match (c.contains(wl_seat::Capability::Keyboard), &me.keyboard) {
            (true, None) => me.keyboard = Some(seat.get_keyboard(qh, *name)),
            (false, Some(_)) => {
                me.focus = false;
                if let Some(k) = me.keyboard.take().filter(|k| k.version() >= 3) {
                    k.release();
                }
            }
            _ => {}
        }
        let alone = me.keyboard.is_none() && me.drags.is_empty() && s.most == 1;
        match (c.contains(wl_seat::Capability::Pointer), &me.pointer) {
            (true, None) => me.pointer = Some(seat.get_pointer(qh, *name)),
            (false, Some(_)) => {
                if let Some(p) = me.pointer.take().filter(|p| p.version() >= 3) {
                    p.release();
                }
            }
            _ => {}
        }
        if alone {
            s.add_drags(*name);
        }
    }
}

impl Dispatch<WlPointer, u32> for State {
    fn event(s: &mut Self, _: &WlPointer, e: wl_pointer::Event, seat: &u32, _: &Connection, _: &QueueHandle<Self>) {
        if let wl_pointer::Event::Button { serial, button: LEFT, state, .. } = e {
            let down = state == WEnum::Value(wl_pointer::ButtonState::Pressed);
            s.press = down.then_some(Press { serial, seat: *seat });
        }
    }
}

impl Dispatch<WlKeyboard, u32> for State {
    fn event(
        s: &mut Self,
        _: &WlKeyboard,
        e: wl_keyboard::Event,
        seat: &u32,
        conn: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        let most = s.most;
        let Some(me) = s.seats.iter_mut().find(|s| s.name == *seat) else { return };
        match e {
            wl_keyboard::Event::Enter { .. } => {
                me.focus = true;
                if me.drags.len() < most {
                    conn.display().sync(qh, *seat);
                }
            }
            wl_keyboard::Event::Leave { .. } => {
                me.focus = false;
                // where one heard of the clipboard and another did not, the compositor has forgotten the other
                if me.drags.iter().any(|d| d.heard) {
                    let gone: Vec<Drags> = me.drags.extract_if(.., |d| !d.heard && !d.fresh).collect();
                    gone.into_iter().for_each(Drags::end);
                    me.drags.iter_mut().for_each(|d| (d.fresh, d.heard) = (false, false));
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<WlCallback, u32> for State {
    fn event(s: &mut Self, _: &WlCallback, _: wl_callback::Event, seat: &u32, _: &Connection, _: &QueueHandle<Self>) {
        s.settled(*seat);
    }
}

impl Dispatch<WlDataDevice, u32> for State {
    event_created_child!(State, WlDataDevice, [
        wl_data_device::EVT_DATA_OFFER_OPCODE => (WlDataOffer, Offer::default()),
    ]);

    fn event(
        s: &mut Self,
        me: &WlDataDevice,
        e: wl_data_device::Event,
        seat: &u32,
        conn: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use wl_data_device::Event as E;
        match e {
            E::Enter { serial, surface, x, y, id } => {
                let main = s.window.as_ref().is_some_and(|w| w.0 == surface.id());
                s.enter(serial, main, id);
                if s.over() {
                    s.tell(Note::Move(x, y));
                }
            }
            E::Motion { x, y, .. } if s.over() => s.tell(Note::Move(x, y)),
            E::Leave => {
                if s.over() {
                    s.tell(Note::Gone);
                }
                s.leave();
            }
            E::Drop => s.dropped(conn),
            // the clipboard itself is another module's
            E::Selection { id } => {
                if let Some(o) = id {
                    o.destroy();
                }
                let all = s.seats.iter_mut().filter(|s| s.name == *seat).flat_map(|s| &mut s.drags);
                all.filter(|d| d.device == *me).for_each(|d| d.heard = true);
            }
            _ => {}
        }
    }
}

impl Dispatch<WlDataOffer, Offer> for State {
    fn event(_: &mut Self, _: &WlDataOffer, e: wl_data_offer::Event, o: &Offer, _: &Connection, _: &QueueHandle<Self>) {
        match e {
            wl_data_offer::Event::Offer { mime_type } if mime_type == LIST => o.list.store(true, Relaxed),
            wl_data_offer::Event::Action { dnd_action } => {
                o.action.store(dnd_action.into(), Relaxed);
            }
            _ => {}
        }
    }
}

impl Dispatch<WlDataSource, ()> for State {
    fn event(
        s: &mut Self,
        source: &WlDataSource,
        e: wl_data_source::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use wl_data_source::Event as E;
        let Some(o) = s.out.as_ref().filter(|o| o.source == *source) else { return };
        match e {
            E::Target { mime_type } => {
                o.flight.over.store(mime_type.is_some(), Relaxed);
                s.repaint();
            }
            E::Send { mime_type, fd } if mime_type == LIST => {
                let list = to_list(&o.paths);
                // a program that does not read must not stop the others
                std::thread::spawn(move || std::fs::File::from(fd).write_all(&list));
            }
            E::DndDropPerformed => s.up(),
            E::DndFinished | E::Cancelled => s.close_out(),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_is_read_to_its_end_but_not_without_end() {
        let (r, mut w) = std::io::pipe().unwrap();
        let t = std::thread::spawn(move || w.write_all(b"file:///a\r\nfile:///b\r\n"));
        assert_eq!(read_all(r).unwrap(), b"file:///a\r\nfile:///b\r\n");
        t.join().unwrap().unwrap();
        let (r, mut w) = std::io::pipe().unwrap();
        let t = std::thread::spawn(move || while w.write_all(&[b'a'; 4096]).is_ok() {});
        assert!(read_all(r).is_none());
        t.join().unwrap();
    }
}
