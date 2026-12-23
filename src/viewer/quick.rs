//! The quick view: the viewer in place of a panel (or in a window) for the file under the cursor of the other one.
use super::super::{cmds::X, ctl, extra, ftp, mech, pos2, text, Align2, Cmd};
use super::win::view_colors;
use super::{egui, more, tr, vec2, Act, App, Key, Rect, Sense, Src, Stroke, Viewer, QUICK_MAX};
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

/// The cursor rests this long on a file of a server before it is fetched.
const REST: Duration = Duration::from_millis(300);
/// The height of the line with the name, and of the one below the file.
const BAND: f32 = 20.0;

pub struct Quick {
    /// the file it was made for
    key: String,
    pub title: String,
    /// size and date
    info: String,
    pub v: Viewer,
    /// a file of a server that is still to come, by its path there; the time the cursor came to it
    wait: Option<(String, Instant, bool)>,
    server: Option<Server>,
}

type Connect = Box<dyn FnOnce(&AtomicBool) -> io::Result<ftp::Ftp> + Send>;

/// A second connection to the server in a thread of its own, so that neither the window nor the panel waits for it.
struct Server {
    host: String,
    ask: mpsc::Sender<(String, Connect)>,
    got: mpsc::Receiver<(String, io::Result<Vec<u8>>)>,
    stop: Arc<AtomicBool>,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Server {
    fn new(host: String) -> Server {
        let (ask, jobs) = mpsc::channel::<(String, Connect)>();
        let (tx, got) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let end = stop.clone();
        std::thread::spawn(move || {
            let mut conn: Option<ftp::Ftp> = None;
            while let Ok(mut job) = jobs.recv() {
                // the cursor went on meanwhile: only the last file counts
                while let Ok(later) = jobs.try_recv() {
                    job = later;
                }
                let (path, connect) = job;
                let mut buf = vec![];
                let res = conn.take().map_or_else(|| connect(&end), Ok).and_then(|mut c| {
                    c.get(&path, &mut buf, Some(QUICK_MAX))?;
                    conn = Some(c);
                    Ok(())
                });
                if tx.send((path, res.map(|_| buf))).is_err() {
                    break;
                }
            }
            if let Some(c) = conn {
                c.quit();
            }
        });
        Server { host, ask, got, stop }
    }
}

impl App {
    /// The quick view has the keyboard.
    pub fn quick_active(&self) -> bool {
        self.x.qfocus && self.quick.is_some()
    }

    /// Prepares the quick view of the entry under panel `o`'s cursor.
    pub fn quick_fill(&mut self, o: usize) {
        let p = &self.panels[o];
        let Some(e) = p.cur() else {
            self.qcache = None;
            return;
        };
        let bytes = format!("{} Bytes", mech::thousands(e.size, &self.opts.fmt));
        let info = if e.is_dir { e.date.to_string() } else { format!("{bytes}   {}", e.date) };
        let path = p.dir.join(&e.name);
        // the viewer follows a file on disk by itself when that changes
        let local = !e.is_dir && p.remote.is_none() && p.zip.is_none();
        let key = match local {
            true => path.display().to_string(),
            false => format!("{}|{}|{}|{}", p.shown(), e.name, e.size, e.mtime),
        };
        if let Some(q) = self.qcache.as_mut().filter(|q| q.key == key) {
            q.info = info;
            return self.quick_fetch();
        }
        let wait = match &p.remote {
            Some((_, dir)) if !e.is_dir => Some((extra::rjoin(dir, &e.name), Instant::now(), false)),
            _ => None,
        };
        let title = e.name.clone();
        let src = match &p.zip {
            _ if e.is_dir => Src::Mem(String::new(), b"<DIR>".to_vec(), false),
            _ if wait.is_some() => Src::Mem(String::new(), vec![], false),
            Some((z, pre)) => Src::Zip(z.clone(), format!("{pre}{}", e.name)),
            None => Src::File(path),
        };
        let v = self.quick_viewer(src);
        let server = self.qcache.take().and_then(|q| q.server);
        self.qcache = Some(Quick { key, title, info, v, wait, server });
    }

    /// The viewer for `src`; what was searched for in the file before is kept.
    fn quick_viewer(&self, src: Src) -> Viewer {
        let mut v = Viewer::quick(&self.set, src);
        if let Some(old) = &self.qcache {
            v.find = old.v.find.clone();
        }
        v
    }

    /// Asks the server for the file once the cursor rests on it, and takes in what came.
    fn quick_fetch(&mut self) {
        let Some(q) = &mut self.qcache else {
            return;
        };
        let Some((path, since, asked)) = &mut q.wait else {
            return;
        };
        if !*asked {
            // a transfer may have the connection just now: then it is tried again in the next frame
            let Some(c) = self.ftp.as_ref().filter(|_| since.elapsed() > REST) else {
                return;
            };
            if q.server.as_ref().is_none_or(|s| s.host != c.endpoint()) {
                q.server = Some(Server::new(c.endpoint()));
            }
            *asked = q.server.as_ref().is_some_and(|s| s.ask.send((path.clone(), Box::new(c.again()))).is_ok());
            return;
        }
        let Some((_, res)) = q.server.as_ref().and_then(|s| s.got.try_iter().find(|g| g.0 == *path)) else {
            return;
        };
        q.wait = None;
        match res {
            Ok(b) => {
                let cut = b.len() as u64 >= QUICK_MAX;
                let src = Src::Mem(q.title.clone(), b, cut);
                let v = self.quick_viewer(src);
                if let Some(q) = &mut self.qcache {
                    q.v = v;
                }
            }
            Err(e) => q.v.note = e.to_string(),
        }
    }

    /// The keys while the quick view has them. False = it gives them back to the panel.
    pub fn quick_keys(&mut self, ctx: &egui::Context, events: &[egui::Event]) -> bool {
        let de = self.de;
        let Some(q) = &mut self.qcache else {
            return !events
                .iter()
                .any(|e| matches!(e, egui::Event::Key { key: Key::Escape | Key::Tab, pressed: true, .. }));
        };
        let mut acts = vec![];
        q.v.keys(ctx, events, &mut acts);
        let mut keep = true;
        for e in events {
            match e {
                egui::Event::Key { key: Key::Escape, pressed: true, .. } => keep = super::win::escape(&mut q.v, de),
                egui::Event::Key { key: Key::Tab, pressed: true, .. } if !q.v.typing() => keep = false,
                egui::Event::Key { key: Key::Q, pressed: true, modifiers: m, .. } if m.ctrl || m.command => {
                    self.todo.push(if self.x.sepq { Cmd::X(X::SepQuick) } else { Cmd::Quick })
                }
                _ => {}
            }
        }
        self.quick_acts(ctx, acts) && keep
    }

    /// What keys and menus asked of the viewer in the quick view. False = it is left.
    fn quick_acts(&mut self, ctx: &egui::Context, acts: Vec<Act>) -> bool {
        let Some(mut q) = self.qcache.take() else {
            return true;
        };
        let mut keep = true;
        for a in acts {
            match a {
                // the settings have a window of their own
                Act::Conf => self.todo.push(Cmd::X(X::Conf("viewer"))),
                a => keep &= self.viewer_act(ctx, &mut q.v, a),
            }
        }
        // a line to type in needs the keyboard
        self.x.qfocus |= q.v.typing();
        self.qcache = Some(q);
        keep
    }

    /// Draws the quick view into `area`; `i` = the panel it stands in for, 2 for its own window. `on` = the mouse is free for it.
    pub fn quick_show(&mut self, ui: &mut egui::Ui, i: usize, area: Rect, on: bool) {
        let (de, pal) = (self.de, more::pal());
        let p = ui.painter().with_clip_rect(area);
        p.rect_filled(area, 0.0, pal.paper);
        let Some(q) = &mut self.qcache else {
            return;
        };
        ctl(ui, area, ("quick", i), Sense::hover(), egui::Role::Label, &q.title);
        let band = Rect::from_min_size(area.min, vec2(area.width(), BAND));
        // the line with the name shows who has the keyboard, as the path lines of the panels do
        let (back, ink) = pal.bar[!(self.x.qfocus || i == 2) as usize];
        p.rect_filled(band, 0.0, back);
        let more_at = Rect::from_min_size(pos2(band.right() - 22.0, band.top()), vec2(22.0, BAND));
        let info = p.layout_no_wrap(q.info.clone(), more::font(), ink);
        let info_x = more_at.left() - info.size().x - 6.0;
        p.galley(pos2(info_x, band.center().y - info.size().y / 2.0), info, ink);
        let name = Rect::from_min_max(band.min, pos2((info_x - 6.0).max(band.left() + 60.0), band.bottom()));
        text(&p.with_clip_rect(name), band.left() + 4.0, band.center().y, Align2::LEFT_CENTER, &q.title, ink);

        let mut acts = vec![];
        let menu = ctl(ui, more_at, ("quickmenu", i), Sense::click(), egui::Role::Button, tr(de, "Ansicht", "View"));
        for y in [-4.0, 0.0, 4.0] {
            p.hline(more_at.shrink2(vec2(5.0, 0.0)).x_range(), more_at.center().y + y, Stroke::new(1.5, ink));
        }
        p.hline(area.x_range(), band.bottom() - 0.5, Stroke::new(1.0, pal.edge));
        egui::Popup::menu(&menu).show(|ui| q.v.menus(ui, de, &mut acts));
        let body = Rect::from_min_max(pos2(area.left(), band.bottom()), area.max);
        let resp = ui.interact(body, ui.scope_id().with(("quickbody", i)), Sense::click());
        resp.context_menu(|ui| q.v.menus(ui, de, &mut acts));

        q.v.poll_work(de);
        let mut inner = ui.new_child(egui::UiBuilder::new().max_rect(body));
        if q.v.prompt.is_some() {
            inner.add_space(3.0);
            q.v.prompt_ui(&mut inner, de, &mut acts);
        }
        let rest =
            Rect::from_min_max(pos2(body.left(), inner.cursor().top()), pos2(body.right(), body.bottom() - BAND));
        if q.wait.is_some() {
            ui.ctx().request_repaint_after(Duration::from_millis(100));
        }
        more::tinted(&mut inner, view_colors(), |ui| q.v.body(ui, rest, on, de));
        let foot = Rect::from_min_max(pos2(body.left(), body.bottom() - BAND), body.max);
        p.rect_filled(foot, 0.0, pal.chrome);
        let note = match q.wait {
            Some(_) => tr(de, "Wird vom Server geholt …", "Fetching from the server …"),
            None => q.v.note.as_str(),
        };
        let line = format!("{}   {note}", q.v.status(de));
        text(&p.with_clip_rect(foot), foot.left() + 4.0, foot.center().y, Align2::LEFT_CENTER, &line, pal.ink);
        if !acts.is_empty() && !self.quick_acts(&ui.ctx().clone(), acts) {
            self.x.qfocus = false;
        }
    }
}
