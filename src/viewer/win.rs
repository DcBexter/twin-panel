//! Where the viewer shows: in windows of its own beside the main one, or in front of the panels when the
//! settings or the system want that.
use super::super::{app_icon, own_words};
use super::{egui, more, sys, tr, val, vec2, Act, App, Dlg, Key, Sense, Viewer};
use egui::{ViewportBuilder, ViewportClass, ViewportId};

/// The windows of the viewer that are open.
#[derive(Default)]
pub struct Wins {
    open: Vec<Win>,
    /// windows opened so far: each has a number of its own
    count: u64,
    /// the system shows more than one window of a program
    able: bool,
}

struct Win {
    id: ViewportId,
    v: Viewer,
    /// where it opens, and where it is now: left, top, width, height; a place is not known everywhere
    begin: Option<[f32; 4]>,
    now: Option<[f32; 4]>,
}

/// "left,top,width,height" as the settings keep it.
fn place_of(text: &str) -> Option<[f32; 4]> {
    let n: Vec<f32> = text.split(',').map(|s| s.trim().parse().ok()).collect::<Option<_>>()?;
    let p = <[f32; 4]>::try_from(n).ok()?;
    ((200.0..=20000.0).contains(&p[2]) && (150.0..=20000.0).contains(&p[3])).then_some(p)
}

/// Esc: ends a search first, then closes the line that is typed into, then the viewer. False = it closes.
pub fn escape(v: &mut Viewer, de: bool) -> bool {
    if v.scan_stop() {
        v.note = tr(de, "Suche abgebrochen.", "Search stopped.").into();
        return true;
    }
    v.prompt.take().is_some()
}

impl App {
    /// Shows a file that was opened: in a window of its own, or in front of the panels.
    pub fn view_show(&mut self, v: Viewer) {
        if !self.x.wins.able || val(&self.set, "view.window") != "1" {
            self.dlg = Dlg::View(Box::new(v));
            return;
        }
        let w = &mut self.x.wins;
        w.count += 1;
        // the next window lies a little beside the last one, so that both can be seen
        let beside = w.open.last().and_then(|w| w.now).map(|[x, y, w, h]| [x + 28.0, y + 28.0, w, h]);
        let begin = beside.or_else(|| place_of(self.set.free("view.pos")));
        w.open.push(Win { id: ViewportId::from_hash_of(("view", w.count)), v, begin, now: None });
    }

    /// Once a frame: the windows of the viewer.
    pub fn view_wins(&mut self, ctx: &egui::Context) {
        self.x.wins.able = !ctx.embed_viewports();
        // with the main window all of them go
        let ends = ctx.input(|i| i.viewport().close_requested());
        let mut left = vec![];
        for mut w in std::mem::take(&mut self.x.wins.open) {
            let stays = self.view_win(ctx, &mut w);
            if let Some([x, y, wide, high]) = w.now.filter(|_| ends || !stays) {
                self.set.set_free("view.pos", &format!("{x},{y},{wide},{high}"));
                self.save_conf();
            }
            if stays {
                left.push(w);
            } else {
                // back to the panels, whatever other window lies in between
                ctx.send_viewport_cmd_to(ViewportId::ROOT, egui::ViewportCommand::Focus);
            }
        }
        // one can have opened meanwhile
        left.append(&mut self.x.wins.open);
        self.x.wins.open = left;
    }

    /// One window of the viewer. False = it closes.
    fn view_win(&mut self, ctx: &egui::Context, w: &mut Win) -> bool {
        let k = ctx.pixels_per_point();
        let mut build = ViewportBuilder::default()
            .with_title(format!("{} – Twin Panel", w.v.title))
            .with_icon(app_icon())
            .with_inner_size(w.begin.map_or([860.0, 640.0], |b| [b[2], b[3]]));
        if let Some([x, y, ..]) =
            w.begin.filter(|b| b[0].is_finite() && b[1].is_finite() && sys::on_screen(b[0], b[1], k))
        {
            build = build.with_position([x, y]);
        }
        ctx.show_viewport_immediate(w.id, build, |ui, class| {
            // a system without further windows shows it inside the main one
            let inside = class == ViewportClass::EmbeddedWindow;
            if inside {
                ui.set_min_size(vec2(600.0, 400.0));
            }
            let ctx = ui.ctx().clone();
            let (closes, events) = ui.input(|i| (i.viewport().close_requested(), i.events.clone()));
            if closes {
                return false;
            }
            w.now = where_is(ui).or(w.now);
            if w.v.conf.is_some() {
                self.settings_modal(&ctx, &mut w.v);
                return true;
            }
            let mut acts = vec![];
            let mut keep = true;
            if !inside {
                keep = self.win_keys(ui, &mut w.v, &events, &mut acts);
            }
            ui.painter().rect_filled(ui.max_rect(), 0.0, more::pal().chrome);
            egui::Frame::new()
                .inner_margin(rust_bausteine::look::step::XS)
                .show(ui, |ui| self.view_parts(ui, &mut w.v, None, &mut acts));
            for a in acts {
                keep &= self.viewer_act(&ctx, &mut w.v, a);
            }
            keep
        })
    }

    /// The keys of a window of its own; Escape is not one of them while a menu is open. False = it closes.
    fn win_keys(&self, ui: &egui::Ui, v: &mut Viewer, events: &[egui::Event], acts: &mut Vec<Act>) -> bool {
        v.keys(ui.ctx(), events, acts);
        if ui.input(|i| i.key_pressed(Key::Escape)) && !egui::Popup::is_any_open(ui.ctx()) {
            return escape(v, self.de);
        }
        true
    }

    /// The viewer in front of the panels. False = it closes.
    pub fn viewer_ui(&mut self, ctx: &egui::Context, v: &mut Viewer) -> bool {
        if v.conf.is_some() {
            self.settings_modal(ctx, v);
            return true;
        }
        let size = ctx.content_rect().size();
        let mut acts = vec![];
        let events = ctx.input(|i| i.events.clone());
        v.keys(ctx, &events, &mut acts);
        let r = more::modal(ctx, "view").show(ctx, |ui| {
            ui.set_width(size.x * 0.85);
            self.view_parts(ui, v, Some(size.y * 0.75), &mut acts);
        });
        let mut keep = !r.should_close() || escape(v, self.de);
        for a in acts {
            keep &= self.viewer_act(ctx, v, a);
        }
        keep
    }

    /// The menu, the line to type in, the file, and the line below it. `height` is the file's; none = what is left.
    fn view_parts(&self, ui: &mut egui::Ui, v: &mut Viewer, height: Option<f32>, acts: &mut Vec<Act>) {
        let de = self.de;
        v.poll_work(de);
        egui::MenuBar::new().ui(ui, |ui| {
            v.menus(ui, de, acts);
            ui.add(egui::Label::new(egui::RichText::new(v.title.as_str()).strong()).truncate());
        });
        v.prompt_ui(ui, de, acts);
        let foot = ui.spacing().interact_size.y + ui.spacing().item_spacing.y;
        let size = vec2(ui.available_width(), height.unwrap_or(ui.available_height() - foot).max(40.0));
        // the viewer's colours of the settings: text, background, marked text and its background
        more::tinted(ui, view_colors(), |ui| {
            let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
            v.body(ui, rect, true, de);
        });
        ui.horizontal(|ui| {
            ui.label(v.status(de));
            ui.add(egui::Label::new(own_words(&v.note, de)).truncate());
        });
    }

    /// The quick view in a window of its own: it shows the file under the active panel's cursor.
    pub fn sep_quick(&mut self, ctx: &egui::Context) {
        if !self.x.sepq {
            return;
        }
        self.quick_fill(self.active);
        let title = tr(self.de, "Schnellansicht", "Quick view");
        let build = ViewportBuilder::default().with_title(title).with_inner_size([560.0, 440.0]).with_icon(app_icon());
        let close = ctx.show_viewport_immediate(ViewportId::from_hash_of("sepq"), build, |ui, class| {
            // a system without further windows shows it inside the main window; the keys stay with the panels there
            let inside = class == ViewportClass::EmbeddedWindow;
            let size = if inside { vec2(480.0, 360.0) } else { ui.available_size() };
            let (area, _) = ui.allocate_exact_size(size, Sense::hover());
            let (events, closes) = ui.input(|i| (i.events.clone(), i.viewport().close_requested()));
            let left = !inside && !self.quick_keys(ui.ctx(), &events);
            self.quick_show(ui, 2, area, true);
            closes || left
        });
        if close {
            self.x.sepq = false;
            self.qcache = None;
        }
    }
}

/// The colours of the file's part: as the settings say, else like the lists of the panels.
pub fn view_colors() -> [Option<egui::Color32>; 4] {
    let [ink, back, sel_ink, sel_back] = [1, 2, 3, 4].map(more::other);
    [ink.or(Some(more::pal().ink)), back.or(Some(more::pal().paper)), sel_ink, sel_back]
}

/// Where the window is; none while it fills the screen or is put away, for that is no place to come back to.
fn where_is(ui: &egui::Ui) -> Option<[f32; 4]> {
    let size = ui.max_rect().size();
    ui.input(|i| {
        let v = i.viewport();
        if [v.minimized, v.maximized, v.fullscreen].contains(&Some(true)) {
            return None;
        }
        let at = v.outer_rect.map_or(egui::pos2(f32::NAN, f32::NAN), |r| r.min);
        Some([at.x, at.y, size.x, size.y])
    })
}
