//! The icon beside the clock on Linux (StatusNotifierItem with a small menu, over D-Bus): a minimized window leaves the
//! task bar and waits behind the icon, a click there brings it back.
//!
//! The window stays minimized for the window manager and is only left out of the task bar, and only while somebody
//! shows the icon. Whatever fails puts it back there. On Wayland no program can bring its own minimized window back, so
//! there the window always stays in the task bar.
#![cfg(all(unix, not(target_os = "macos")))]

use super::tr;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{Atom, AtomEnum, ClientMessageEvent, ConnectionExt, EventMask, Window};
use x11rb::rust_connection::RustConnection;
use zbus::zvariant::{ObjectPath, OwnedValue, StructureBuilder, Value};

type Res<T> = Result<T, Box<dyn std::error::Error>>;

/// How often the window is looked at.
const TICK: Duration = Duration::from_millis(300);
/// How long the desktop may take to answer, and until it is asked again after it did not show the icon.
const WAIT: Duration = Duration::from_secs(2);
const AGAIN: Duration = Duration::from_secs(10);
const WATCHER: &str = "org.kde.StatusNotifierWatcher";
const ITEM: &str = "/StatusNotifierItem";
const MENU: &str = "/MenuBar";

static ON: AtomicBool = AtomicBool::new(false);
static GERMAN: AtomicBool = AtomicBool::new(false);
/// the program's window on the X server; 0 = there is none
static WINDOW: AtomicU32 = AtomicU32::new(0);

/// The program's window, told once it is there.
pub fn window(cc: &eframe::CreationContext) {
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let id = match cc.window_handle().map(|h| h.as_raw()) {
        Ok(RawWindowHandle::Xlib(w)) => w.window as u32,
        Ok(RawWindowHandle::Xcb(w)) => w.window.get(),
        _ => 0,
    };
    WINDOW.store(id, Relaxed);
    start();
}

/// The setting; called from the thread of the window.
pub fn set(on: bool, de: bool) {
    GERMAN.store(de, Relaxed);
    ON.store(on, Relaxed);
    start();
}

/// Begins to look after the window, once.
fn start() {
    static RUNS: AtomicBool = AtomicBool::new(false);
    let window = WINDOW.load(Relaxed);
    if ON.load(Relaxed) && window != 0 && !RUNS.swap(true, Relaxed) {
        std::thread::spawn(move || {
            if let Err(e) = Screen::new(window).and_then(run) {
                super::oplog::log(0, 1, &format!("Infobereich / tray: {e}"));
            }
        });
    }
}

/// What the icon was asked for.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Act {
    Show,
    Quit,
}

/// Looks after the window until the X server is gone.
fn run(screen: Screen) -> Res<()> {
    let (tx, rx) = channel();
    let mut icon: Option<Icon> = None;
    let mut again: Option<Instant> = None;
    loop {
        let act = wait(&rx);
        let away = screen.minimized()?;
        again = again.filter(|_| away);
        if act.is_some() {
            screen.back(true)?;
            icon = None;
            if act == Some(Act::Quit) {
                screen.close()?;
            }
            continue;
        }
        let on = ON.load(Relaxed);
        // the window came back another way, the setting changed, or nobody shows the icon any more
        if icon.as_mut().is_some_and(|i| !away || !on || !i.shown()) {
            screen.back(false)?;
            icon = None;
            again = Some(Instant::now() + AGAIN);
        }
        if icon.is_none() && away && on && again.is_none_or(|t| Instant::now() >= t) {
            icon = Icon::new(tx.clone()).ok();
            match icon {
                Some(_) => screen.hide()?,
                None => again = Some(Instant::now() + AGAIN),
            }
        }
    }
}

fn wait(rx: &Receiver<Act>) -> Option<Act> {
    match rx.recv_timeout(TICK) {
        Ok(a) => Some(a),
        Err(RecvTimeoutError::Timeout) => None,
        // the loop keeps a sender itself: this never happens
        Err(RecvTimeoutError::Disconnected) => {
            std::thread::sleep(TICK);
            None
        }
    }
}

// ---- the window ----

/// The window as the window manager sees it.
struct Screen {
    c: RustConnection,
    root: Window,
    win: Window,
    state: Atom,
    hidden: Atom,
    skip: Atom,
    wm_state: Atom,
    active: Atom,
    protocols: Atom,
    delete: Atom,
}

impl Screen {
    fn new(win: Window) -> Res<Screen> {
        let (c, n) = x11rb::connect(None)?;
        let root = c.setup().roots[n].root;
        let atom = |name: &str| -> Res<Atom> { Ok(c.intern_atom(false, name.as_bytes())?.reply()?.atom) };
        let (state, hidden, skip) =
            (atom("_NET_WM_STATE")?, atom("_NET_WM_STATE_HIDDEN")?, atom("_NET_WM_STATE_SKIP_TASKBAR")?);
        let (wm_state, active) = (atom("WM_STATE")?, atom("_NET_ACTIVE_WINDOW")?);
        let (protocols, delete) = (atom("WM_PROTOCOLS")?, atom("WM_DELETE_WINDOW")?);
        Ok(Screen { root, win, state, hidden, skip, wm_state, active, protocols, delete, c })
    }

    fn words(&self, of: Atom) -> Res<Vec<u32>> {
        let r = self.c.get_property(false, self.win, of, AtomEnum::ANY, 0, 64)?.reply()?;
        Ok(r.value32().map(Iterator::collect).unwrap_or_default())
    }

    /// Minimized: the window manager has to say so in both of its ways. (One alone can mean another desktop.)
    fn minimized(&self) -> Res<bool> {
        Ok(self.words(self.wm_state)?.first() == Some(&3) && self.words(self.state)?.contains(&self.hidden))
    }

    /// A message about the window, to the window manager or (`own`) to the window itself.
    fn send(&self, own: bool, kind: Atom, data: [u32; 5]) -> Res<()> {
        let m = ClientMessageEvent::new(32, self.win, kind, data);
        let (to, mask) = match own {
            true => (self.win, EventMask::NO_EVENT),
            false => (self.root, EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY),
        };
        self.c.send_event(false, to, mask, m)?.check()?;
        Ok(())
    }

    /// Out of the task bar.
    fn hide(&self) -> Res<()> {
        self.send(false, self.state, [1, self.skip, 0, 1, 0])
    }

    /// Into the task bar again, and with `front` in front of the other windows.
    fn back(&self, front: bool) -> Res<()> {
        self.send(false, self.state, [0, self.skip, 0, 1, 0])?;
        if front {
            // 2 = the person asked for it
            self.send(false, self.active, [2, 0, 0, 0, 0])?;
        }
        Ok(())
    }

    /// As if the cross in the title bar was clicked: the program asks its questions first.
    fn close(&self) -> Res<()> {
        self.send(true, self.protocols, [self.delete, 0, 0, 0, 0])
    }
}

// ---- the icon ----

/// Width, height and points (alpha, red, green, blue) of a picture.
type Picture = (i32, i32, Vec<u8>);

struct Item {
    tx: Sender<Act>,
}

fn pictures() -> Vec<Picture> {
    let i = super::app_icon();
    let argb = i.rgba.as_chunks::<4>().0.iter().flat_map(|p| [p[3], p[0], p[1], p[2]]).collect();
    vec![(i.width as i32, i.height as i32, argb)]
}

#[zbus::interface(name = "org.kde.StatusNotifierItem")]
impl Item {
    fn activate(&self, _x: i32, _y: i32) {
        let _ = self.tx.send(Act::Show);
    }

    fn secondary_activate(&self, _x: i32, _y: i32) {
        let _ = self.tx.send(Act::Show);
    }

    fn context_menu(&self, _x: i32, _y: i32) {}

    fn scroll(&self, _delta: i32, _orientation: &str) {}

    #[zbus(property)]
    fn category(&self) -> &str {
        "ApplicationStatus"
    }

    #[zbus(property)]
    fn id(&self) -> &str {
        "twin-panel"
    }

    #[zbus(property)]
    fn title(&self) -> &str {
        "Twin Panel"
    }

    #[zbus(property)]
    fn status(&self) -> &str {
        "Active"
    }

    #[zbus(property)]
    fn window_id(&self) -> i32 {
        0
    }

    #[zbus(property)]
    fn icon_name(&self) -> &str {
        ""
    }

    #[zbus(property)]
    fn icon_theme_path(&self) -> &str {
        ""
    }

    #[zbus(property)]
    fn icon_pixmap(&self) -> Vec<Picture> {
        pictures()
    }

    #[zbus(property)]
    fn overlay_icon_name(&self) -> &str {
        ""
    }

    #[zbus(property)]
    fn attention_icon_name(&self) -> &str {
        ""
    }

    #[zbus(property)]
    fn tool_tip(&self) -> (&str, Vec<Picture>, &str, &str) {
        ("", vec![], "Twin Panel", "")
    }

    #[zbus(property)]
    fn item_is_menu(&self) -> bool {
        false
    }

    #[zbus(property)]
    fn menu(&self) -> ObjectPath<'_> {
        ObjectPath::from_static_str_unchecked(MENU)
    }
}

/// The menu of the icon: 1 opens the window, 3 ends the program.
struct Menu {
    tx: Sender<Act>,
}

type Props = HashMap<String, OwnedValue>;
const IDS: [i32; 3] = [1, 2, 3];

fn props(id: i32) -> Props {
    let de = GERMAN.load(Relaxed);
    let (key, value) = match id {
        0 => ("children-display", "submenu"),
        1 => ("label", tr(de, "Öffnen", "Open")),
        2 => ("type", "separator"),
        _ => ("label", tr(de, "Beenden", "Quit")),
    };
    OwnedValue::try_from(Value::from(value)).map(|v| (key.to_string(), v)).into_iter().collect()
}

/// An entry as the menu's layout has it: number, properties, entries below it.
fn entry(id: i32) -> Option<Value<'static>> {
    let s = StructureBuilder::new().add_field(id).add_field(props(id)).add_field(Vec::<Value>::new());
    s.build().ok().map(Value::from)
}

impl Menu {
    fn act(&self, id: i32, event: &str) {
        let act = match id {
            1 => Act::Show,
            3 => Act::Quit,
            _ => return,
        };
        if event == "clicked" {
            let _ = self.tx.send(act);
        }
    }
}

#[zbus::interface(name = "com.canonical.dbusmenu")]
impl Menu {
    fn get_layout(&self, parent: i32, depth: i32, _names: Vec<String>) -> (u32, (i32, Props, Vec<Value<'static>>)) {
        let below = if parent == 0 && depth != 0 { IDS.into_iter().filter_map(entry).collect() } else { vec![] };
        (1, (parent, props(parent), below))
    }

    fn get_group_properties(&self, ids: Vec<i32>, _names: Vec<String>) -> Vec<(i32, Props)> {
        // no numbers = all of them
        let all = IDS.into_iter().filter(|i| ids.is_empty() || ids.contains(i));
        all.map(|i| (i, props(i))).collect()
    }

    fn get_property(&self, id: i32, name: String) -> zbus::fdo::Result<OwnedValue> {
        props(id).remove(&name).ok_or_else(|| zbus::fdo::Error::InvalidArgs(name))
    }

    fn event(&self, id: i32, event: String, _data: Value<'_>, _time: u32) {
        self.act(id, &event);
    }

    fn event_group(&self, events: Vec<(i32, String, OwnedValue, u32)>) -> Vec<i32> {
        events.iter().for_each(|e| self.act(e.0, &e.1));
        vec![]
    }

    fn about_to_show(&self, _id: i32) -> bool {
        false
    }

    fn about_to_show_group(&self, _ids: Vec<i32>) -> (Vec<i32>, Vec<i32>) {
        (vec![], vec![])
    }

    #[zbus(property)]
    fn version(&self) -> u32 {
        3
    }

    #[zbus(property)]
    fn text_direction(&self) -> &str {
        "ltr"
    }

    #[zbus(property)]
    fn status(&self) -> &str {
        "normal"
    }

    #[zbus(property)]
    fn icon_theme_path(&self) -> Vec<String> {
        vec![]
    }
}

/// The icon while it is there: the desktop drops it when this connection ends.
struct Icon {
    bus: zbus::blocking::Connection,
    names: [String; 2],
    asked: Instant,
}

impl Icon {
    /// Shows the icon. An error = the desktop has no place for it, or does not list it in time.
    fn new(tx: Sender<Act>) -> Res<Icon> {
        let bus = zbus::blocking::connection::Builder::session()?
            .method_timeout(WAIT)
            .serve_at(ITEM, Item { tx: tx.clone() })?
            .serve_at(MENU, Menu { tx })?
            .build()?;
        let name = format!("org.kde.StatusNotifierItem-{}-1", std::process::id());
        let unique = bus.unique_name().map(ToString::to_string).unwrap_or_default();
        let icon = Icon { bus, names: [name.clone(), unique], asked: Instant::now() };
        if !icon.host()? {
            return Err("no host".into());
        }
        icon.bus.request_name(name.as_str())?;
        icon.bus.call_method(
            Some(WATCHER),
            "/StatusNotifierWatcher",
            Some(WATCHER),
            "RegisterStatusNotifierItem",
            &name,
        )?;
        let start = Instant::now();
        while !icon.listed()? {
            if start.elapsed() > WAIT {
                return Err("not shown".into());
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        Ok(icon)
    }

    fn ask(&self, property: &str) -> Res<OwnedValue> {
        let to = (WATCHER, property);
        let props = Some("org.freedesktop.DBus.Properties");
        let r = self.bus.call_method(Some(WATCHER), "/StatusNotifierWatcher", props, "Get", &to)?;
        Ok(r.body().deserialize::<OwnedValue>()?)
    }

    /// Whether something shows icons.
    fn host(&self) -> Res<bool> {
        Ok(bool::try_from(self.ask("IsStatusNotifierHostRegistered")?)?)
    }

    /// Whether this icon is among them.
    fn listed(&self) -> Res<bool> {
        let all = Vec::<String>::try_from(self.ask("RegisteredStatusNotifierItems")?)?;
        Ok(all.iter().any(|i| self.names.iter().any(|n| !n.is_empty() && (i == n || i.starts_with(&format!("{n}/"))))))
    }

    /// Whether the icon can still be seen; asked now and then.
    fn shown(&mut self) -> bool {
        if self.asked.elapsed() < WAIT {
            return true;
        }
        self.asked = Instant::now();
        matches!((self.host(), self.listed()), (Ok(true), Ok(true)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[test]
    fn the_menu_and_the_icon_have_what_the_desktop_reads() {
        let (tx, rx) = channel();
        let m = Menu { tx };
        let (_, (id, root, below)) = m.get_layout(0, -1, vec![]);
        assert_eq!((id, root.len(), below.len()), (0, 1, 3));
        assert_eq!(below[0].value_signature().to_string(), "(ia{sv}av)");
        assert!(m.get_layout(0, 0, vec![]).1 .2.is_empty() && m.get_layout(1, -1, vec![]).1 .2.is_empty());
        assert_eq!(m.get_group_properties(vec![3], vec![]).len(), 1);
        for (id, event) in [(1, "hovered"), (2, "clicked"), (9, "clicked"), (3, "clicked"), (1, "clicked")] {
            m.event(id, event.into(), Value::from(0), 0);
        }
        assert_eq!(rx.try_iter().collect::<Vec<_>>(), [Act::Quit, Act::Show]);
        let p = &pictures()[0];
        // the alpha comes first: the round corner is clear, the middle is not
        let middle = ((p.1 / 2 * p.0 + p.0 / 2) * 4) as usize;
        assert_eq!((p.2.len() as i32, p.2[0], p.2[middle]), (p.0 * p.1 * 4, 0, 255));
    }

    /// A desktop's list of icons, as far as it matters here.
    struct Watcher {
        host: bool,
        items: Arc<Mutex<Vec<String>>>,
    }

    #[zbus::interface(name = "org.kde.StatusNotifierWatcher")]
    impl Watcher {
        fn register_status_notifier_item(&self, name: String) {
            self.items.lock().unwrap().push(format!("{name}{ITEM}"));
        }

        #[zbus(property)]
        fn is_status_notifier_host_registered(&self) -> bool {
            self.host
        }

        #[zbus(property)]
        fn registered_status_notifier_items(&self) -> Vec<String> {
            self.items.lock().unwrap().clone()
        }
    }

    /// The whole way out of the task bar and back. By hand:
    /// `xvfb-run sh -c 'openbox & dbus-run-session -- cargo test a_minimized_window -- --ignored'`.
    #[test]
    #[ignore = "needs a session bus, an X server and a window manager of its own"]
    fn a_minimized_window_waits_behind_the_icon() {
        use x11rb::protocol::xproto::{CreateWindowAux, WindowClass};
        use x11rb::wrapper::ConnectionExt as _;
        let (c, n) = x11rb::connect(None).unwrap();
        let (win, root) = (c.generate_id().unwrap(), c.setup().roots[n].root);
        let aux = CreateWindowAux::new();
        c.create_window(0, win, root, 0, 0, 200, 100, 0, WindowClass::INPUT_OUTPUT, 0, &aux).unwrap();
        let atom = |s: &str| c.intern_atom(false, s.as_bytes()).unwrap().reply().unwrap().atom;
        c.change_property32(
            x11rb::protocol::xproto::PropMode::REPLACE,
            win,
            atom("WM_PROTOCOLS"),
            AtomEnum::ATOM,
            &[atom("WM_DELETE_WINDOW")],
        )
        .unwrap();
        c.map_window(win).unwrap();
        c.flush().unwrap();
        let s = Screen::new(win).unwrap();
        // until the window manager did what was asked, 10 seconds at most
        let until = |what: &str, ok: &dyn Fn() -> bool| {
            let t = Instant::now();
            while !ok() {
                assert!(t.elapsed() < Duration::from_secs(10), "{what}");
                std::thread::sleep(Duration::from_millis(50));
            }
        };
        let iconify = || s.send(false, atom("WM_CHANGE_STATE"), [3, 0, 0, 0, 0]).unwrap();
        let skipped = || s.words(s.state).unwrap().contains(&s.skip);
        until("mapped", &|| s.words(s.wm_state).unwrap().first() == Some(&1));
        ON.store(true, Relaxed);
        std::thread::spawn(move || Screen::new(win).and_then(run).unwrap_or(()));
        // nobody shows icons: the window stays in the task bar
        iconify();
        until("minimized", &|| s.minimized().unwrap());
        std::thread::sleep(Duration::from_secs(1));
        assert!(!skipped());
        s.back(true).unwrap();
        until("back", &|| !s.minimized().unwrap());
        // with a desktop that does
        let items = Arc::new(Mutex::new(vec![]));
        let desktop = zbus::blocking::connection::Builder::session()
            .unwrap()
            .name(WATCHER)
            .unwrap()
            .serve_at("/StatusNotifierWatcher", Watcher { host: true, items: items.clone() })
            .unwrap()
            .build()
            .unwrap();
        std::thread::sleep(TICK * 2);
        let click = |body: &dyn Fn(&zbus::blocking::Connection, &str)| {
            let name = items.lock().unwrap().last().unwrap().trim_end_matches(ITEM).to_string();
            body(&desktop, &name);
        };
        iconify();
        until("behind the icon", &skipped);
        click(&|d, name| {
            d.call_method(Some(name), ITEM, Some("org.kde.StatusNotifierItem"), "Activate", &(0, 0)).unwrap();
        });
        until("back by a click", &|| !skipped() && !s.minimized().unwrap());
        // the entry of the menu that ends the program closes the window as its cross does
        iconify();
        until("behind the icon again", &skipped);
        click(&|d, name| {
            let e = (3, "clicked", Value::from(0), 0u32);
            d.call_method(Some(name), MENU, Some("com.canonical.dbusmenu"), "Event", &e).unwrap();
        });
        until("asked to close", &|| {
            std::iter::from_fn(|| c.poll_for_event().unwrap()).any(
                |e| matches!(e, x11rb::protocol::Event::ClientMessage(m) if m.data.as_data32()[0] == atom("WM_DELETE_WINDOW")),
            )
        });
        // the desktop goes away while the window is behind the icon: the task bar has it again
        until("back", &|| !s.minimized().unwrap());
        iconify();
        until("behind the icon once more", &skipped);
        drop(desktop);
        until("in the task bar again", &|| !skipped());
        assert!(s.minimized().unwrap());
    }
}
