//! Files dragged out of the window under X11: the source of the XDND protocol, which all desktops speak. It has a
//! connection of its own and reads the pointer from the root window; the window keeps getting the mouse as well.
use crate::clip::real::x11::{atom, open, serve, Names, Res};
use crate::clip::real::LIST;
use crate::osdrag::Flight;
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};
use x11rb::connection::Connection;
use x11rb::protocol::xproto::*;
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;
use x11rb::{CURRENT_TIME, NONE};

const SHIFT: u16 = 1;
const CONTROL: u16 = 4;
const BUTTON1: u16 = 0x100;
/// The version of the protocol spoken here.
const VERSION: u32 = 5;
/// How long a program may take to say whether it takes the files, and to fetch them.
const STATUS_WAIT: Duration = Duration::from_secs(2);
const FETCH_WAIT: Duration = Duration::from_secs(20);

struct Atoms {
    aware: Atom,
    proxy: Atom,
    enter: Atom,
    position: Atom,
    status: Atom,
    leave: Atom,
    drop: Atom,
    finished: Atom,
    copy: Atom,
    shift: Atom,
    link: Atom,
    list: Atom,
    names: Names,
    selection: Atom,
}

/// The window under the pointer that takes drags.
#[derive(Clone, Copy, PartialEq)]
struct Target {
    win: Window,
    /// who gets its messages: itself as a rule
    to: Window,
    version: u32,
}

/// Where the pointer is and what a drop would do there.
type Spot = (i16, i16, Atom);

struct Source<'a> {
    c: &'a RustConnection,
    win: Window,
    root: Window,
    a: Atoms,
    forms: Vec<(Atom, Vec<u8>)>,
    target: Option<Target>,
    /// what the target was told last, and since when its answer is missing
    told: Option<Spot>,
    asked: Option<Instant>,
    flight: &'a Flight,
    ctx: &'a eframe::egui::Context,
}

/// Leads the drag until the files are dropped and fetched, or the drag is given up.
pub fn drag(list: Vec<u8>, flight: &Flight, ctx: &eframe::egui::Context) -> Res<()> {
    let (c, win) = open()?;
    let root = c.query_tree(win)?.reply()?.root;
    let a = Atoms {
        aware: atom(&c, "XdndAware")?,
        proxy: atom(&c, "XdndProxy")?,
        enter: atom(&c, "XdndEnter")?,
        position: atom(&c, "XdndPosition")?,
        status: atom(&c, "XdndStatus")?,
        leave: atom(&c, "XdndLeave")?,
        drop: atom(&c, "XdndDrop")?,
        finished: atom(&c, "XdndFinished")?,
        copy: atom(&c, "XdndActionCopy")?,
        shift: atom(&c, "XdndActionMove")?,
        link: atom(&c, "XdndActionLink")?,
        list: atom(&c, LIST)?,
        names: Names { targets: atom(&c, "TARGETS")?, multiple: atom(&c, "MULTIPLE")? },
        selection: atom(&c, "XdndSelection")?,
    };
    c.set_selection_owner(win, a.selection, CURRENT_TIME)?;
    if c.get_selection_owner(a.selection)?.reply()?.owner != win {
        return Err("another drag is running".into());
    }
    let forms = vec![(a.list, list)];
    let mut s = Source { c: &c, win, root, a, forms, target: None, told: None, asked: None, flight, ctx };
    if s.follow()? {
        s.hand_over()?;
    }
    Ok(())
}

impl Source<'_> {
    /// Moves with the pointer until the button is let go; true = the target takes the files.
    fn follow(&mut self) -> Res<bool> {
        let (mut spot, mut up) = ((0, 0, self.a.copy), None);
        loop {
            self.events()?;
            if self.flight.cancel.load(Relaxed) {
                self.enter(None)?;
                return Ok(false);
            }
            // once the button is up the pointer counts no longer: only the answer to the last place is waited for
            if up.is_none() {
                let (target, at, down) = self.look()?;
                self.enter(target)?;
                spot = at;
                up = (!down).then(Instant::now);
            }
            self.tell(spot)?;
            if let Some(since) = up {
                if let Some(takes) = self.landed(spot, since)? {
                    return Ok(takes);
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// The button went up at `spot`: whether the target takes the files; None = its answer is still to come.
    fn landed(&mut self, spot: Spot, since: Instant) -> Res<Option<bool>> {
        let answered = self.told == Some(spot) && self.asked.is_none();
        if self.target.is_some() && !answered && since.elapsed() <= STATUS_WAIT {
            return Ok(None);
        }
        let takes = self.target.is_some() && answered && self.flight.over.load(Relaxed);
        if !takes {
            self.enter(None)?;
        }
        Ok(Some(takes))
    }

    /// The files are dropped: the target fetches them and says when it has them.
    fn hand_over(&mut self) -> Res<()> {
        self.send(self.a.drop, [self.win, 0, CURRENT_TIME, 0, 0])?;
        let end = Instant::now() + FETCH_WAIT;
        while Instant::now() < end && !self.events()? {
            std::thread::sleep(Duration::from_millis(2));
        }
        Ok(())
    }

    /// Answers all that came in; true = the target is done with the files.
    fn events(&mut self) -> Res<bool> {
        while let Some(e) = self.c.poll_for_event()? {
            match e {
                Event::ClientMessage(m) => {
                    let d = m.data.as_data32();
                    if m.type_ == self.a.finished {
                        return Ok(true);
                    }
                    // an answer of a window the pointer has left counts no longer
                    if m.type_ == self.a.status && self.target.is_some_and(|t| t.win == d[0]) {
                        self.asked = None;
                        self.over(d[1] & 1 != 0);
                    }
                }
                Event::SelectionRequest(r) => serve(self.c, &self.a.names, &self.forms, &r)?,
                Event::SelectionClear(_) => return Err("another drag began".into()),
                _ => {}
            }
        }
        Ok(false)
    }

    fn over(&self, yes: bool) {
        if self.flight.over.swap(yes, Relaxed) != yes {
            self.ctx.request_repaint();
        }
    }

    /// The window under the pointer, where the pointer is with the keys held, and whether the button is down.
    fn look(&self) -> Res<(Option<Target>, Spot, bool)> {
        let p = self.c.query_pointer(self.root)?.reply()?;
        let mask = u16::from(p.mask);
        let action = match (mask & SHIFT != 0, mask & CONTROL != 0) {
            (true, true) => self.a.link,
            (true, false) => self.a.shift,
            _ => self.a.copy,
        };
        Ok((self.target_below(p.child), (p.root_x, p.root_y, action), mask & BUTTON1 != 0))
    }

    /// The first window from `w` inwards that takes drags. A window that goes away meanwhile takes none.
    fn target_below(&self, mut w: Window) -> Option<Target> {
        while w != NONE {
            let speaks = |to: Window| {
                let v = self.number(to, self.a.aware, AtomEnum::ATOM).filter(|v| *v >= 3)?;
                Some(Target { win: w, to, version: v.min(VERSION) })
            };
            let proxy = self.number(w, self.a.proxy, AtomEnum::WINDOW);
            if let Some(t) = proxy.and_then(speaks).or_else(|| speaks(w)) {
                return Some(t);
            }
            w = self.c.query_pointer(w).ok()?.reply().ok()?.child;
        }
        None
    }

    fn number(&self, w: Window, name: Atom, kind: AtomEnum) -> Option<u32> {
        self.c.get_property(false, w, name, kind, 0, 1).ok()?.reply().ok()?.value32()?.next()
    }

    /// The target changes: the old one hears that the drag left, the new one what comes.
    fn enter(&mut self, to: Option<Target>) -> Res<()> {
        if to == self.target {
            return Ok(());
        }
        self.send(self.a.leave, [self.win, 0, 0, 0, 0])?;
        self.target = to;
        (self.told, self.asked) = (None, None);
        self.over(false);
        self.send(self.a.enter, [self.win, to.map_or(0, |t| t.version << 24), self.a.list, 0, 0])
    }

    /// Tells the target where the pointer is, once it has answered the time before.
    fn tell(&mut self, spot: Spot) -> Res<()> {
        let waits = self.asked.is_some_and(|t| t.elapsed() < STATUS_WAIT);
        if self.target.is_none() || self.told == Some(spot) || waits {
            return Ok(());
        }
        let at = (u32::from(spot.0 as u16) << 16) | u32::from(spot.1 as u16);
        self.send(self.a.position, [self.win, 0, at, CURRENT_TIME, spot.2])?;
        (self.told, self.asked) = (Some(spot), Some(Instant::now()));
        Ok(())
    }

    /// A message to the target, if there is one.
    fn send(&self, kind: Atom, data: [u32; 5]) -> Res<()> {
        if let Some(t) = self.target {
            self.c.send_event(false, t.to, EventMask::NO_EVENT, ClientMessageEvent::new(32, t.win, kind, data))?;
            self.c.flush()?;
        }
        Ok(())
    }
}
