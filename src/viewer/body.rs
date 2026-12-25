//! The part of the viewer that shows the file: the rows with their marks, or the picture. The same in every window.
use super::super::{ctl, views};
use super::{egui, more, pic, rtf, tr, vec2, Act, Color32, FontId, Key, Rect, Sense, Stroke, Viewer};
use egui::pos2;
use std::time::{Duration, Instant};

/// The width of the scroll bars.
const BAR: f32 = 14.0;
/// The space left of the text.
const GAP: f32 = 4.0;

/// The colours the rows are drawn with.
struct Paint {
    font: FontId,
    ink: Color32,
    /// the marking: text and background
    sel: (Color32, Color32),
    /// the background of the other hits of a search
    hit: Color32,
}

/// Ranges of columns with what they mean.
type Cols = Vec<(usize, usize)>;

/// What a row shows on top of its letters.
#[derive(Default)]
struct Deco {
    looks: Vec<(usize, usize, rtf::Look)>,
    hits: Cols,
    sel: Cols,
}

fn covers(v: &[(usize, usize)], col: usize) -> bool {
    v.iter().any(|r| (r.0..r.1).contains(&col))
}

/// A row as a text layout. `bold` = the second pass, which draws the bold letters alone.
fn job(text: &str, p: &Paint, d: &Deco, bold: bool) -> egui::text::LayoutJob {
    let plain = egui::TextFormat { font_id: p.font.clone(), color: p.ink, ..Default::default() };
    let mut edges: Vec<usize> = d
        .looks
        .iter()
        .map(|l| (l.0, l.1))
        .chain(d.hits.iter().chain(&d.sel).copied())
        .flat_map(|r| [r.0, r.1])
        .collect();
    if edges.is_empty() {
        return egui::text::LayoutJob::single_section(text.to_string(), plain);
    }
    edges.push(0);
    edges.sort_unstable();
    edges.dedup();
    let mut job = egui::text::LayoutJob::default();
    let mut places = text.char_indices().map(|c| c.0).enumerate();
    // where each edge is in the text; one behind its end is its end
    let mut at: Vec<usize> =
        edges.iter().map(|e| places.by_ref().find(|c| c.0 == *e).map_or(text.len(), |c| c.1)).collect();
    at.push(text.len());
    for (i, col) in edges.iter().enumerate() {
        let f = column_format(&plain, d, p, *col, bold);
        job.append(&text[at[i]..at[i + 1]], 0.0, f);
    }
    job
}

/// How the letters from column `col` on are drawn: the document's look, then the hits, then the marking.
fn column_format(plain: &egui::TextFormat, d: &Deco, p: &Paint, col: usize, bold: bool) -> egui::TextFormat {
    let mut f = plain.clone();
    let look = d.looks.iter().find(|l| (l.0..l.1).contains(&col)).map(|l| l.2).unwrap_or_default();
    f.italics = look.italic;
    f.background = look.back.unwrap_or(f.background);
    f.color = ink_on(look, p.ink);
    if covers(&d.hits, col) {
        f.background = p.hit;
        f.color = p.ink;
    }
    if covers(&d.sel, col) {
        (f.color, f.background) = p.sel;
    }
    let line = Stroke::new(1.0, f.color);
    (f.underline, f.strikethrough) =
        (if look.under { line } else { Stroke::NONE }, if look.strike { line } else { Stroke::NONE });
    if bold {
        f.background = Color32::TRANSPARENT;
        if !look.bold {
            (f.color, f.underline, f.strikethrough) = (Color32::TRANSPARENT, Stroke::NONE, Stroke::NONE);
        }
    }
    f
}

/// The colour of letters: the document's own, unless it could not be read on this background.
fn ink_on(look: rtf::Look, ink: Color32) -> Color32 {
    let light = |c: Color32| (c.r() as u32 * 3 + c.g() as u32 * 6 + c.b() as u32) / 10;
    match (look.ink, look.back) {
        (Some(c), Some(b)) if light(c).abs_diff(light(b)) > 60 => c,
        (_, Some(b)) => {
            if light(b) > 128 {
                // look: the page of the file itself
                Color32::BLACK
            } else {
                // look: the page of the file itself
                Color32::WHITE
            }
        }
        // the ink of the view stands out from its background: a colour on the other side of the scale does not
        (Some(c), None) if light(c).abs_diff(255 - light(ink)) > 60 => c,
        _ => ink,
    }
}

impl Viewer {
    /// Shows the file in `rect`. `on` = the mouse belongs to it.
    pub fn body(&mut self, ui: &mut egui::Ui, rect: Rect, on: bool, de: bool) {
        self.follow();
        self.pic_poll(de);
        self.scan_poll(de);
        let ctx = ui.ctx();
        if self.scan.is_some() || self.loading.is_some() || self.lines.as_ref().is_some_and(|l| !l.done()) {
            ctx.request_repaint_after(Duration::from_millis(100));
        } else if self.bytes.path().is_some() {
            ctx.request_repaint_after(super::LOOK);
        }
        if self.mode == 4 {
            return self.picture(ui, rect, on, de);
        }
        let vis = ui.visuals();
        let ink = vis.override_text_color.unwrap_or(vis.text_color());
        let sel = (vis.selection.stroke.color, vis.selection.bg_fill);
        let paint = Paint { font: self.font_id(), ink, sel, hit: more::pal().hot };
        let ch = ui.painter().layout_no_wrap("0".into(), paint.font.clone(), ink).size();
        let mut area = Rect::from_min_max(rect.min, rect.max - vec2(BAR, 0.0));
        let want = self.want(((area.width() - 2.0 * GAP) / ch.x).floor().max(10.0) as usize);
        if want != self.cols {
            // the row at the top stays the row at the top
            self.build(want, self.span(self.first).0);
        }
        let sideways = self.widest > area.width() - GAP;
        if sideways {
            area.max.y -= BAR;
        }
        self.page = ((area.height() / ch.y) as usize).max(1);
        self.bring(area, ch);
        self.wheel(ui, area, on, ch.y);
        self.fill_screen();
        self.rows_ui(ui, area, ch.y, &paint, on, de);
        self.bars(ui, rect, area, sideways);
    }

    /// Brings the place asked for into view, up and down and sideways.
    fn bring(&mut self, area: Rect, ch: egui::Vec2) {
        if let Some(p) = self.show.take() {
            self.go(p, self.above.min(self.page / 2));
            let x = self.col_of(self.row_at(p), p) as f32 * ch.x;
            if x < self.xoff || x > self.xoff + area.width() - 60.0 {
                self.xoff = (x - 60.0).max(0.0);
            }
        }
    }

    fn wheel(&mut self, ui: &egui::Ui, area: Rect, on: bool, row_h: f32) {
        let n = views::wheel(ui, on, area, &mut self.scroll, row_h);
        if n != 0 {
            self.scroll_by(n);
        }
        if on && ui.rect_contains_pointer(area) {
            let (side, zoom) = ui.input(|i| (i.smooth_scroll_delta.x, i.zoom_delta()));
            self.xoff = (self.xoff - side).max(0.0);
            // the wheel with Ctrl changes the size of the letters
            if zoom != 1.0 {
                self.letters_by(if zoom > 1.0 { 1 } else { -1 });
            }
        }
    }

    /// The next size of the letters up or down.
    pub fn letters_by(&mut self, d: i8) {
        let next = if d > 0 {
            super::ZOOMS.iter().find(|z| **z > self.zoom)
        } else {
            super::ZOOMS.iter().rev().find(|z| **z < self.zoom)
        };
        self.zoom = next.copied().unwrap_or(self.zoom);
    }

    /// The window can have grown: the rows go on to its lower edge.
    fn fill_screen(&mut self) {
        self.clamp();
        if self.paged && !self.ends_at.1 && self.first + self.page >= self.rows.len() {
            self.window(self.span(self.first).0);
        }
    }

    fn rows_ui(&mut self, ui: &mut egui::Ui, area: Rect, row_h: f32, paint: &Paint, on: bool, de: bool) {
        let n = self.nrows();
        let to = (self.first + self.page + 1).min(n + self.shows_cut() as usize);
        let hits = self.hits(self.first, to.min(n));
        let p = ui.painter().with_clip_rect(area);
        let left = area.left() + GAP - self.xoff;
        for i in self.first..to {
            let text = if i < n { self.row_text(i) } else { format!("[... {}]", self.cut_text(de)) };
            let deco = if i < n { self.deco(i, &hits) } else { Deco::default() };
            let at = pos2(left, area.top() + (i - self.first) as f32 * row_h);
            let g = p.layout_job(job(&text, paint, &deco, false));
            let line = Rect::from_min_size(at, vec2(area.width(), row_h)).intersect(area);
            // the letters for a screen reader
            ctl(ui, line, ("row", i - self.first), Sense::hover(), egui::Role::Label, &text);
            self.widest = self.widest.max(g.size().x + GAP);
            p.galley(at, g, paint.ink);
            if deco.looks.iter().any(|l| l.2.bold) {
                // no font brings its bold letters along: drawn twice, a little beside, they look bold
                p.galley(at + vec2(0.6, 0.0), p.layout_job(job(&text, paint, &deco, true)), paint.ink);
            }
            if self.caret && i < n && i == self.row_at(self.sel.1) {
                let before: String = text.chars().take(self.col_of(i, self.sel.1)).collect();
                let x = at.x + p.layout_no_wrap(before, paint.font.clone(), paint.ink).size().x;
                p.vline(x, line.y_range(), Stroke::new(1.0, paint.ink));
            }
        }
        self.drag_select(ui, area, row_h, paint, on);
    }

    /// What is laid over the letters of row `i`: looks of the text, hits of the search, the marking.
    fn deco(&self, i: usize, hits: &[(usize, usize)]) -> Deco {
        let (s, e) = self.span(i);
        let mut d = Deco { sel: self.marks(i, self.sel), ..Default::default() };
        for h in hits.iter().filter(|h| h.0 < e && h.1 > s) {
            d.hits.extend(self.marks(i, *h));
        }
        let from = self.looks.partition_point(|l| l.0 <= s).saturating_sub(1);
        for (k, l) in self.looks.iter().enumerate().skip(from).take_while(|(_, l)| l.0 < e) {
            let end = self.looks.get(k + 1).map_or(self.text.len(), |n| n.0);
            d.looks.extend(self.marks(i, (l.0, end)).into_iter().map(|c| (c.0, c.1, l.1)));
        }
        d
    }

    /// A press or a drag over the text marks from the row under the pointer; Shift and a click keep the old start.
    fn drag_select(&mut self, ui: &egui::Ui, area: Rect, row_h: f32, paint: &Paint, on: bool) {
        let (pos, pressed, down, shift) = ui.input(|i| {
            (i.pointer.interact_pos(), i.pointer.primary_pressed(), i.pointer.primary_down(), i.modifiers.shift)
        });
        self.drag &= down;
        let begins = |p: egui::Pos2| on && pressed && area.contains(p) && ui.rect_contains_pointer(area);
        let Some(p) = pos.filter(|p| self.nrows() > 0 && (self.drag || begins(*p))) else {
            return;
        };
        if self.drag && !area.y_range().contains(p.y) {
            // beyond the edge the text runs along
            self.scroll_by(if p.y < area.top() { -1 } else { 1 });
            ui.ctx().request_repaint();
        }
        let y = p.y.clamp(area.top(), area.bottom() - 1.0) - area.top();
        let row = (self.first + (y / row_h) as usize).min(self.nrows() - 1);
        let g = ui.painter().layout_no_wrap(self.row_text(row), paint.font.clone(), paint.ink);
        let x = p.x - area.left() - GAP + self.xoff;
        let off = self.off_of(row, g.cursor_from_pos(vec2(x, 0.0)).index.into());
        self.sel = (if pressed && !shift { off } else { self.sel.0 }, off);
        self.drag = true;
    }

    fn bars(&mut self, ui: &egui::Ui, rect: Rect, area: Rect, sideways: bool) {
        let p = ui.painter();
        let track = Rect::from_min_max(area.right_top(), pos2(rect.right(), area.bottom()));
        if self.paged {
            // the rows of a long text are not counted: the bar goes by bytes
            let (top, end) = (self.span(self.first).0, self.span(self.first + self.page - 1).1.max(1));
            let (total, vis) = (self.len(), end.saturating_sub(top).max(1));
            let before = top.min(total.saturating_sub(vis));
            let mut pos = before;
            views::scrollbar(ui, p, track, "down", &mut pos, views::Extent { total, vis, horizontal: false });
            if pos != before {
                self.go(if pos + vis >= total { total } else { pos }, 0);
            }
        } else {
            let total = self.nrows() + self.shows_cut() as usize;
            let vis = self.page;
            views::scrollbar(ui, p, track, "down", &mut self.first, views::Extent { total, vis, horizontal: false });
        }
        if sideways {
            let track = Rect::from_min_max(area.left_bottom(), pos2(area.right(), rect.bottom()));
            let mut x = self.xoff as usize;
            let e = views::Extent { total: (self.widest + GAP) as usize, vis: area.width() as usize, horizontal: true };
            views::scrollbar(ui, p, track, "side", &mut x, e);
            if x != self.xoff as usize {
                self.xoff = x as f32;
            }
        } else {
            self.xoff = 0.0;
        }
    }

    // ----- keys that move -----

    /// The keys that move: the picture, the text cursor when it shows, else the view.
    pub fn move_key(&mut self, key: Key, shift: bool, acts: &mut Vec<Act>) {
        if self.mode == 4 {
            return self.move_pic(key, acts);
        }
        let caret =
            matches!(key, Key::ArrowLeft | Key::ArrowRight | Key::ArrowUp | Key::ArrowDown | Key::Home | Key::End);
        if self.caret && caret && self.nrows() > 0 {
            return self.move_caret(key, shift);
        }
        let page = self.page.saturating_sub(1).max(1) as isize;
        match key {
            Key::ArrowUp => self.scroll_by(-1),
            Key::ArrowDown => self.scroll_by(1),
            Key::ArrowLeft => self.xoff = (self.xoff - 24.0).max(0.0),
            Key::ArrowRight => self.xoff += 24.0,
            Key::PageUp => self.scroll_by(-page),
            Key::PageDown | Key::Space => self.scroll_by(page),
            Key::Home => self.go(0, 0),
            Key::End => self.go(self.len(), 0),
            _ => {}
        }
    }

    fn move_pic(&mut self, key: Key, acts: &mut Vec<Act>) {
        let step = 40.0;
        match key {
            Key::ArrowUp => self.pan.y += step,
            Key::ArrowDown => self.pan.y -= step,
            Key::ArrowLeft => self.pan.x += step,
            Key::ArrowRight => self.pan.x -= step,
            Key::PageDown | Key::Space => acts.push(Act::Pic(true)),
            Key::PageUp | Key::Backspace => acts.push(Act::Pic(false)),
            _ => {}
        }
    }

    /// The text cursor moves by `key`; the marking begins anew unless Shift holds it. Its row stays in view.
    fn move_caret(&mut self, key: Key, shift: bool) {
        let head = self.sel.1.min(self.len());
        self.go_near(head);
        let row = self.row_at(head);
        let new = match key {
            Key::ArrowLeft => self.beside(row, head, false),
            Key::ArrowRight => self.beside(row, head, true),
            Key::ArrowUp if row > 0 => self.off_of(row - 1, self.col_of(row, head)),
            Key::ArrowDown if row + 1 < self.nrows() => self.off_of(row + 1, self.col_of(row, head)),
            Key::Home => self.span(row).0,
            Key::End => self.span(row).1,
            _ => head,
        };
        self.sel = (if shift { self.sel.0 } else { new }, new);
        self.go_near(new);
    }

    /// Scrolls just as far as it takes to have the row of `place` in view.
    fn go_near(&mut self, place: usize) {
        let row = self.row_at(place);
        let inside = !self.paged || (row > 0 || self.ends_at.0) && (row + 1 < self.rows.len() || self.ends_at.1);
        if !inside {
            self.go(place, self.page / 2);
        } else if row < self.first {
            self.first = row;
        } else if row >= self.first + self.page {
            self.first = row + 1 - self.page;
        }
    }

    /// The place one letter before or behind `head`, which is in row `row`; it goes on over the ends of rows.
    fn beside(&self, row: usize, head: usize, fwd: bool) -> usize {
        if !self.texty() {
            return if fwd { (head + 1).min(self.len()) } else { head.saturating_sub(1) };
        }
        let (s, e) = self.span(row);
        let units = self.units(row);
        if fwd {
            match units.iter().find(|u| u.0 > head) {
                Some(u) => u.0,
                None if head < e => e,
                None if row + 1 < self.nrows() => self.span(row + 1).0,
                None => e,
            }
        } else if let Some(u) = units.iter().rev().find(|u| u.0 < head) {
            u.0
        } else if row > 0 {
            // a line broken for its length has no end of its own between its rows
            let before = self.span(row - 1).1;
            if before < s {
                before
            } else {
                self.units(row - 1).last().map_or(s, |u| u.0)
            }
        } else {
            s
        }
    }

    // ----- pictures -----

    /// Draws the picture: fitted or at its scale, turned and mirrored as set, dragged by the mouse, animated.
    fn picture(&mut self, ui: &mut egui::Ui, rect: Rect, on: bool, de: bool) {
        self.animate(ui.ctx());
        let Some(frame) = self.pics.frames.get(self.frame) else {
            let text = tr(de, "Das Bild wird gelesen...", "Reading the picture...");
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                text,
                more::font(),
                ui.visuals().text_color(),
            );
            return;
        };
        let key = (self.frame, self.turn, self.flip);
        if self.tex.is_none() || self.tex_key != key {
            let img = pic::turn(&frame.img, self.turn, self.flip);
            self.tex = Some(ui.ctx().load_texture("view", img, egui::TextureOptions::LINEAR));
            self.tex_key = key;
        }
        let Some(id) = self.tex.as_ref().map(egui::TextureHandle::id) else {
            return;
        };
        let [w, h] = self.pics.size.map(|n| n as f32);
        // a big picture is drawn from a smaller copy, but it counts with its own size
        let orig = if self.turn % 2 == 1 { vec2(h, w) } else { vec2(w, h) };
        let scale = self.scale_in(rect.size(), orig);
        self.pshown = scale;
        let resp = ui.interact(rect, ui.scope_id().with("pic"), Sense::drag());
        if resp.dragged() {
            self.pan += resp.drag_delta();
        }
        if on && ui.rect_contains_pointer(rect) {
            let (wheel, zoom) = ui.input(|i| (i.smooth_scroll_delta.y, i.zoom_delta()));
            // a notch of the wheel is a fifth more or less, however many frames it is spread over
            let by = (wheel / 250.0).exp() * zoom;
            if by != 1.0 {
                self.zoom_to(scale * by);
            }
        }
        let size = orig * self.pshown;
        // some of the picture stays in view
        let free = (rect.size() + size) / 2.0 - vec2(20.0, 20.0);
        self.pan = self.pan.clamp(-free.max(egui::Vec2::ZERO), free.max(egui::Vec2::ZERO));
        let base = if self.center { rect.center() } else { rect.min + size / 2.0 };
        let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
        let place = Rect::from_center_size(base + self.pan, size);
        ui.painter().with_clip_rect(rect).image(id, place, uv, Color32::WHITE);
    }

    /// The scale of a picture of the size `orig` where there is `room`.
    fn scale_in(&self, room: egui::Vec2, orig: egui::Vec2) -> f32 {
        let fit = self.fit && (!self.fit_big || orig.x > room.x || orig.y > room.y);
        match self.pscale {
            _ if fit => (room.x / orig.x.max(1.0)).min(room.y / orig.y.max(1.0)),
            Some(s) => s,
            None if self.fit => 1.0,
            None => self.zoom.max(25) as f32 / 100.0,
        }
    }

    /// Moves an animation on to the frame due now, and asks for the next repaint when it is due.
    fn animate(&mut self, ctx: &egui::Context) {
        let frames = &self.pics.frames;
        if frames.len() < 2 {
            return;
        }
        let now = Instant::now();
        let since = *self.shown_since.get_or_insert(now);
        let elapsed = now.saturating_duration_since(since).as_millis() as u64;
        let (f, into) = pic::step(frames, self.frame, elapsed);
        self.frame = f;
        self.shown_since = now.checked_sub(Duration::from_millis(into)).or(Some(now));
        ctx.request_repaint_after(Duration::from_millis(frames[f].delay_ms.saturating_sub(into).max(1)));
    }

    /// The line below the file: where the view is, and what the last action had to say.
    pub fn status(&self, de: bool) -> String {
        if self.mode == 4 {
            let [w, h] = self.pics.size;
            let of =
                if self.list.len() > 1 { format!("   {}/{}", self.at + 1, self.list.len()) } else { String::new() };
            return if self.loading.is_some() { of } else { format!("{w} × {h}   {:.0} %{of}", self.pshown * 100.0) };
        }
        let (top, last) = (self.span(self.first).0, (self.first + self.page.max(1) - 1).min(self.nrows().max(1) - 1));
        let pct = self.span(last).1 as f64 / self.len().max(1) as f64 * 100.0;
        let pct = if self.len() == 0 || last + 1 >= self.nrows() && !self.paged { 100.0 } else { pct.min(100.0) };
        let place = if self.texty() {
            let show = |n: Option<u64>| n.map_or("…".to_string(), |n| n.to_string());
            let (line, all) = self.line_at(top);
            format!("{} {} / {}", tr(de, "Zeile", "Line"), show(line), show(all))
        } else {
            format!("Byte 0x{top:X} / 0x{:X}", self.len())
        };
        let cut = if self.shows_cut() { format!("   ({})", self.cut_text(de)) } else { String::new() };
        format!("{pct:.0} %   {place}{cut}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_row_with_looks_hits_and_marking() {
        let p = Paint {
            font: FontId::monospace(12.0),
            ink: Color32::BLACK,
            sel: (Color32::WHITE, Color32::BLUE),
            hit: Color32::YELLOW,
        };
        let bold = rtf::Look { bold: true, ink: Some(Color32::RED), ..Default::default() };
        let d = Deco { looks: vec![(1, 4, bold)], hits: vec![(3, 5)], sel: vec![(4, 9)] };
        let j = job("äbcdef", &p, &d, false);
        let got: Vec<(&str, Color32, Color32)> = j
            .sections
            .iter()
            .map(|s| (&j.text[s.byte_range.start.into()..s.byte_range.end.into()], s.format.color, s.format.background))
            .collect();
        let none = Color32::TRANSPARENT;
        let want = [
            ("ä", Color32::BLACK, none),
            ("bc", Color32::RED, none),
            ("d", Color32::BLACK, Color32::YELLOW),
            ("ef", Color32::WHITE, Color32::BLUE),
        ];
        // the marking goes on over the end of a hit without a new piece to be seen
        let mut merged: Vec<(String, Color32, Color32)> = vec![];
        for (t, a, b) in got.into_iter().filter(|g| !g.0.is_empty()) {
            match merged.last_mut() {
                Some(m) if (m.1, m.2) == (a, b) => m.0 += t,
                _ => merged.push((t.into(), a, b)),
            }
        }
        assert_eq!(merged, want.map(|w| (w.0.to_string(), w.1, w.2)));
        assert_eq!(job("ab", &p, &Deco::default(), false).sections.len(), 1);
        // colours that would vanish on the background give way to the ink of the view
        let dark = |ink| ink_on(rtf::Look { ink: Some(Color32::BLACK), ..Default::default() }, ink);
        assert_eq!((dark(Color32::WHITE), dark(Color32::BLACK)), (Color32::WHITE, Color32::BLACK));
    }
}
