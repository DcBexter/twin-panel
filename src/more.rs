//! How the program looks: fonts, colours, icons and tips as the settings say, and the parts all windows are built of
//! (title, buttons, tables, the folder list of the path line).
use super::{
    conf, confpages, egui, fsops, mech, modes, pos2, rgb, tr, vec2, views, App, Arc, Color32, Entry, FontId, Key, Opts,
    Panel, Path, PathBuf, Rect, Stroke, StrokeKind, Tree,
};
use crate::raw::{At, Raw};
use rust_bausteine::look::{self, step};
use std::cell::RefCell;
use std::io::{Read, Seek};

/// Points per unit of the tab stop fields.
pub const TAB_UNIT: f32 = 1.705;

#[derive(Clone, PartialEq)]
pub struct More {
    // page "Symbole"
    /// height of a list row, size of its icon, and where the name starts from the list's left edge
    pub row: f32,
    pub icon: f32,
    pub name_dx: f32,
    /// 0 by file type and programs with a picture of their own, 1 by file type, 2 only folder and file
    pub kind: u8,
    pub exe_floppy: bool,
    pub exe_net: bool,
    pub special: bool,
    pub virt: bool,
    pub std_icons: bool,
    pub overlay: bool,
    pub drive_icons: bool,
    pub menu_icons: bool,
    pub menu_size: f32,
    pub menu_3d: bool,
    pub menu_marks: bool,
    /// a picture file with icons side by side; they replace the drawn ones from the left
    pub icon_lib: String,
    // page "Farben": text colour by file mask
    pub types: Vec<(String, Color32)>,
    // page "Formate": extension, size, date, attributes, comment
    pub stops: [f32; 5],
    pub stops_fit: bool,
    // pages "Bereiche" and "Dateiliste"
    pub themed: bool,
    /// buttons and column heads with a raised edge (the flat interface is switched off)
    pub raised: bool,
    pub crumb_pop: bool,
    pub tree_all: bool,
    pub tips: bool,
    pub tip_notes: bool,
    pub tip_sys: bool,
    pub tip_fields: Vec<u8>,
    /// the picture on locked tabs: 0 = the padlock
    pub tab_lock: u8,
    // page "Schriften": file, name and size in points of the list, main window and dialog fonts
    pub fonts: [Option<(String, String, f32)>; 7],
    /// dialogs are drawn this much bigger
    pub scale: f32,
    pub scale_boxes: bool,
    /// the bands of a panel (tabs, path, column heads, status) are this much higher for a bigger font
    pub fat: f32,
    /// the menu, the drive buttons, the command line and the F keys are this much higher for a bigger main font
    pub tall: f32,
    /// how many times as big as the normal one the list's font is; 1 for a smaller one
    pub wide: f32,
    /// a column of the full list was moved: the places are those of the settings, whatever the font
    pub stops_own: bool,
    // page "Farben": 0 light, 1 dark, 2 as the system; and the "other colours" by their place in the list
    pub dark: u8,
    pub other: [Option<Color32>; 36],
}

/// The fonts of the list, the main window, the dialogs and the history list, then the viewer's three.
const FONT_KEYS: [&str; 7] =
    ["font.list", "font.main", "font.dialog", "font.hist", "font.view0", "font.view1", "font.view2"];
/// The viewer's fonts: fixed width for the Windows and the DOS letters, and one of variable width.
pub const VIEW_FONTS: [&str; 3] = ["font.view0", "font.view1", "font.view2"];

/// "path\tname\tpoints", as the font chooser stores it.
fn font_of(v: &str) -> Option<(String, String, f32)> {
    let mut f = v.split('\t');
    let (path, name, pt) = (f.next()?, f.next()?, f.next()?.parse::<f32>().ok()?);
    (!path.is_empty() && (4.0..=72.0).contains(&pt)).then(|| (path.to_string(), name.to_string(), pt))
}

/// Points of a font size on the screen: 9 pt are the 12 the program is drawn with.
pub fn px(pt: f32) -> f32 {
    (pt * 96.0 / 72.0).round()
}

pub fn more(s: &conf::Settings) -> More {
    let size = |k: &str| {
        s.get(k)
            .split('x')
            .next()
            .and_then(|n| n.trim().parse::<f32>().ok())
            .filter(|n| (16.0..=64.0).contains(n))
            .unwrap_or(16.0)
    };
    let fonts = FONT_KEYS.map(|k| font_of(s.free(k)));
    let icon = size("symbole.groesse");
    let icons = s.get("symbole.symbole_links_vom") != "3";
    let list_px = fonts[0].as_ref().map_or(12.0, |f| px(f.2));
    let main_px = fonts[1].as_ref().map_or(12.0, |f| px(f.2));
    let gap = |k: &str| s.num(k, 0, 16) as f32;
    // the default: 16 + 1 = the 17 points of a row; a bigger font needs its own height
    let row = (if icons { icon + gap("symbole.abstand_v") } else { 0.0 }).max((list_px * 4.0 / 3.0).ceil() + 1.0);
    let dpi = if s.on("schrift.punkte_pro_zoll") { s.num("schrift.dpi", 48, 480) as f32 / 96.0 } else { 1.0 };
    let dialog = fonts[2].as_ref().map_or(1.0, |f| px(f.2) / 12.0);
    More {
        row,
        icon,
        name_dx: if icons { 3.0 + icon + gap("symbole.abstand_h") - 1.0 } else { 3.0 },
        kind: s.num("symbole.symbole_links_vom", 0, 3) as u8,
        exe_floppy: s.on("symbole.exe_lnk_nicht_2"),
        exe_net: s.on("symbole.exe_lnk_nicht"),
        special: s.on("symbole.zeige_symbole_fuer_3"),
        virt: s.on("symbole.zeige_symbole_fuer_2"),
        std_icons: s.on("symbole.zeige_standard_ordner"),
        overlay: s.on("symbole.zeige_overlay_symbole"),
        drive_icons: s.on("symbole.zeige_laufwerkssymbole_des"),
        menu_icons: s.on("symbole.zeige_symbole_fuer"),
        menu_size: [16.0, 24.0, 32.0, 48.0][s.num("symbole.menue_groesse", 0, 3)],
        menu_3d: s.on("symbole.zeige_3d_rahmen"),
        menu_marks: s.on("symbole.zeige_markierte_menuepunkte"),
        icon_lib: s.free("icons.lib").to_string(),
        types: type_colors(s),
        stops: [STOPS[0], STOPS[1], STOPS[2], STOPS[3], "format.tab_kommentar"].map(|k| s.num(k, 0, 5000) as f32),
        stops_fit: s.on("format.tabs_an_fensterbreite"),
        themed: s.on("layout.windows_xp_themen"),
        raised: !s.on("layout.flache_benutzeroberflaeche_b"),
        crumb_pop: s.on("layout.automatisch_oeffnen_wenn"),
        tree_all: s.on("ansicht.immer_vollstaendigen_verzeic"),
        tips: s.on("ansicht.win32_artige_tipps"),
        tip_notes: s.on("ansicht.kommentare_aus_descript"),
        tip_sys: s.on("ansicht.kommentare_vom_explorer"),
        tip_fields: s.free("tip.fields").split(',').filter_map(|f| f.parse().ok()).collect(),
        tab_lock: s.free("tab.lock").parse().unwrap_or(0),
        // estimated: the dialog font's size and the DPI field both make the dialogs bigger, nothing else
        scale: (dpi * dialog).clamp(0.5, 4.0),
        scale_boxes: s.on("schrift.dialogboxen_automatisch_an"),
        fat: (list_px.max(main_px) - 12.0).max(0.0),
        // a line of text is about four thirds of its font high
        tall: ((main_px - 12.0) * 4.0 / 3.0).ceil().max(0.0),
        wide: (list_px / 12.0).max(1.0),
        stops_own: STOPS.iter().any(|k| s.own(k)),
        fonts,
        dark: s.num("farben.dunkel", 0, 2) as u8,
        other: std::array::from_fn(|n| s.other(n)),
    }
}

// ---- fonts ----

thread_local! {
    /// The fonts text is drawn with: the main window's, the list's, which of the two is in use, and the history list's own.
    static FONTS: RefCell<(FontId, FontId, bool, FontId)> = const { RefCell::new((FontId::proportional(12.0), FontId::proportional(12.0), false, FontId::proportional(12.0))) };
}

thread_local! {
    static VIEW: RefCell<[FontId; 3]> = const { RefCell::new([FontId::monospace(12.0), FontId::monospace(12.0), FontId::proportional(12.0)]) };
}

/// The viewer's font number `n`: 0 and 1 of fixed width, 2 of variable width.
pub fn view_font(n: usize) -> FontId {
    VIEW.with_borrow(|f| f[n.min(2)].clone())
}

/// The font `text` draws with right now.
pub fn font() -> FontId {
    FONTS.with_borrow(|f| if f.2 { f.1.clone() } else { f.0.clone() })
}

/// From here on `text` draws with the list font (true) or the main window's (false).
pub fn list_font(on: bool) {
    FONTS.with_borrow_mut(|f| f.2 = on);
}

/// The font of the settings by its number: 0 the list's, 1 the main window's, 3 the history list's own.
pub fn font_n(n: usize) -> FontId {
    FONTS.with_borrow(|f| [&f.1, &f.0, &f.0, &f.3][n.min(3)].clone())
}

const FAMILIES: [&str; 7] = ["list", "main", "dialog", "hist", "view0", "view1", "view2"];

fn family(n: usize) -> egui::FontFamily {
    egui::FontFamily::Name(FAMILIES[n].into())
}

/// Registers the fonts of the settings; every family exists from the start, so a `FontId` naming one is always valid.
pub fn set_fonts(ctx: &egui::Context, m: Option<&More>) {
    let mut fonts = look::fonts();
    let base = fonts.families.get(&egui::FontFamily::Proportional).cloned().unwrap_or_default();
    let mono = fonts.families.get(&egui::FontFamily::Monospace).cloned().unwrap_or_default();
    // 4 and 5 are the viewer's fixed-width fonts
    let fixed = |n: usize| n == 4 || n == 5;
    let mut ids: [FontId; 7] =
        std::array::from_fn(|n| if fixed(n) { FontId::monospace(12.0) } else { FontId::proportional(12.0) });
    for n in 0..7 {
        let mut list = if fixed(n) { mono.clone() } else { base.clone() };
        if let Some((path, _, pt)) = m.and_then(|m| m.fonts[n].as_ref()) {
            // a font file is the user's own choice; one that is gone or too big leaves the standard font
            if let Some(b) =
                std::fs::metadata(path).ok().filter(|md| md.len() < 40 << 20).and_then(|_| std::fs::read(path).ok())
            {
                fonts.font_data.insert(FAMILIES[n].into(), Arc::new(egui::FontData::from_owned(b)));
                list.insert(0, FAMILIES[n].into());
                ids[n] = FontId::new(px(*pt), family(n));
            }
        }
        fonts.families.insert(family(n), list);
    }
    ctx.set_fonts(fonts);
    let [list, main, _, hist, v0, v1, v2] = ids;
    FONTS.with_borrow_mut(|f| *f = (main, list, false, hist));
    VIEW.with_borrow_mut(|f| *f = [v0, v1, v2]);
}

/// The style of the dialogs (true) or of the main window (false): the font and its size.
pub fn style(ctx: &egui::Context, m: &More, on: bool) {
    let (fam, size) = if on {
        (family(2), DIALOG.text * m.scale)
    } else {
        (family(1), m.fonts[1].as_ref().map_or(12.0, |f| px(f.2)))
    };
    let k = size / if on { DIALOG.text } else { 12.0 };
    ctx.all_styles_mut(|s| {
        for (ts, font) in s.text_styles.iter_mut() {
            if !matches!(ts, egui::TextStyle::Heading | egui::TextStyle::Monospace) {
                *font = FontId::new(size, fam.clone());
            }
        }
        // look: the main window is as dense as the lists in it
        let sp = &mut s.spacing;
        (sp.interact_size.y, sp.button_padding, sp.item_spacing) = if on {
            ((DIALOG.height * k).round(), vec2(DIALOG.inside, step::XS) * k, DIALOG.between * k)
        } else {
            ((17.0 * k).round(), vec2(6.0, 1.0), vec2(8.0, 3.0))
        };
        widgets(&mut s.visuals, on);
    });
}

/// The fonts and controls of `s` as many times as big. For a window that is drawn bigger as a whole: what is in it
/// must not have grown before.
pub fn grow(s: &mut egui::Style, by: f32) {
    s.text_styles.values_mut().for_each(|f| f.size *= by);
    let sp = &mut s.spacing;
    sp.interact_size.y *= by;
    sp.button_padding *= by;
    sp.item_spacing *= by;
}

/// Buttons, fields and lists: those of the shared look in the dialogs, flat ones in the main window.
fn widgets(v: &mut egui::Visuals, on: bool) {
    if let Some(w) = WIDGETS.with_borrow(|w| w[usize::from(v.dark_mode)].clone()) {
        v.widgets = w;
    }
    // the settings may name another colour for the text
    v.widgets.noninteractive.fg_stroke.color = pal().ink;
    if !on {
        (v.widgets.inactive.weak_bg_fill, v.widgets.inactive.bg_stroke) = (Color32::TRANSPARENT, Stroke::NONE);
    }
}

/// What the dialogs are drawn with.
const DIALOG: look::Sizes = look::Density::Compact.sizes();

/// What a screen reader says about a control beside its name.
pub fn describe(r: &egui::Response, text: &str) {
    r.ctx.accesskit_node_builder(r.id, |n| n.set_description(text));
}

/// Hover texts that screen readers say too; a symbol on a button means nothing to them.
pub trait Tip {
    fn tip(self, text: impl AsRef<str>) -> egui::Response;
    /// the same for a control that is greyed
    fn tip_off(self, text: impl AsRef<str>) -> egui::Response;
}

impl Tip for egui::Response {
    fn tip(self, text: impl AsRef<str>) -> egui::Response {
        describe(&self, text.as_ref());
        self.on_hover_text(text.as_ref())
    }

    fn tip_off(self, text: impl AsRef<str>) -> egui::Response {
        describe(&self, text.as_ref());
        self.on_disabled_hover_text(text.as_ref())
    }
}

/// The frame every dialog is shown in: room at the edges and the panels behind it only a little darker.
/// One that is bigger than the window is drawn smaller, so that all of it can be seen and used.
pub fn modal(ctx: &egui::Context, id: &str) -> egui::Modal {
    let id = egui::Id::unique(id);
    let screen = ctx.content_rect();
    // as big as it turned out in the frame before
    let size = ctx.memory(|m| m.area_rect(id)).map_or(egui::Vec2::ZERO, |r| r.size());
    // laid out in the room the biggest dialogs need, however small the window is; with a big font one may need more,
    // and what lies outside of the room is not drawn
    let room = Rect::from_center_size(screen.center(), screen.size().max(vec2(984.0, 600.0)).max(size));
    let area = egui::Modal::default_area(id).constrain_to(room);
    let k = (screen.size() / size.max(egui::Vec2::splat(1.0))).min_elem().min(1.0);
    // look: a light shade, the panels stay readable
    let shade = Color32::from_black_alpha(40);
    ctx.set_transform_layer(area.layer(), egui::emath::TSTransform::new(screen.center().to_vec2() * (1.0 - k), k));
    let modal = egui::Modal::new(id).frame(paper(ctx)).area(area);
    if k == 1.0 {
        return modal.backdrop_color(shade);
    }
    // the shade of the dialog itself would shrink with it
    let below = egui::LayerId::new(egui::Order::Middle, id.with("shade"));
    ctx.layer_painter(below).rect_filled(screen, 0.0, shade);
    modal.backdrop_color(Color32::TRANSPARENT)
}

/// The same frame for a window beside the work.
pub fn paper(ctx: &egui::Context) -> egui::Frame {
    // look: the corners, no distance
    egui::Frame::popup(&ctx.global_style()).inner_margin(step::M).corner_radius(8.0).fill(pal().chrome)
}

/// The title bar of a dialog, as wide as its frame, with a cross that closes it.
pub fn title(ui: &mut egui::Ui, text: impl Into<egui::WidgetText>) {
    let bar = head(ui, text);
    let r = Rect::from_min_max(pos2(bar.right() - 44.0, bar.top()), bar.max);
    let cross = ui.interact(r, ui.scope_id().with("cross"), egui::Sense::click());
    cross.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "×"));
    let hot = cross.hovered();
    if hot {
        let round = egui::CornerRadius { ne: 8, ..Default::default() };
        ui.painter().rect_filled(r.shrink2(vec2(0.5, 0.0)), round, rgb(196, 43, 28));
    }
    // look: the cross on the red of Windows
    let line = Stroke::new(1.0, if hot { Color32::WHITE } else { pal().ink });
    let c = r.center();
    ui.painter().line_segment([c - vec2(4.5, 4.5), c + vec2(4.5, 4.5)], line);
    ui.painter().line_segment([c + vec2(-4.5, 4.5), c + vec2(4.5, -4.5)], line);
    if cross.clicked() {
        ui.close();
    }
}

/// The title bar without a cross, for work that only its own button ends (the wait window takes Escape for it too).
pub fn head(ui: &mut egui::Ui, text: impl Into<egui::WidgetText>) -> Rect {
    // the frame is as big as its content turned out in the frame before
    let area = ui.ctx().memory(|m| m.area_rect(ui.layer_id().id)).unwrap_or(ui.max_rect().expand(12.0));
    let at = ui.cursor().min - vec2(12.0, 12.0);
    let bar = Rect::from_min_size(at, vec2(area.width(), 28.0));
    let round = egui::CornerRadius { nw: 8, ne: 8, ..Default::default() };
    ui.painter().rect_filled(bar.shrink2(vec2(1.0, 0.0)).with_min_y(bar.top() + 1.0), round, pal().paper);
    let row =
        Rect::from_min_max(pos2(at.x + 12.0, at.y), pos2(at.x + 12.0 + ui.available_width() - 32.0, bar.bottom()));
    let layout = egui::Layout::left_to_right(egui::Align::Center);
    // a child of its own: it reaches into the margin and must not make the frame grow
    let mut line = ui.new_child(egui::UiBuilder::new().max_rect(row).layout(layout));
    line.add(egui::Label::new(text).selectable(false).truncate());
    // look: what is left of the bar below the margin
    ui.add_space(23.0);
    bar
}

/// The row of buttons that ends a dialog, at its right end and a little apart from what stands above it.
pub fn buttons<R>(ui: &mut egui::Ui, body: impl FnOnce(&mut egui::Ui) -> R) -> R {
    ui.add_space(step::S);
    ui.horizontal(|ui| at_end(ui, body)).inner
}

/// Puts `body` at the right end of a row, its parts in their order.
pub fn at_end<R>(ui: &mut egui::Ui, body: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let id = ui.scope_id().with("at_end");
    // as wide as it was the last time; where that is not known yet, the frame is laid out once more
    let wide = ui.data(|d| d.get_temp::<f32>(id));
    if !ui.is_sizing_pass() {
        // look: the rest of the row, half a point less for rounding
        ui.add_space((ui.available_width() - wide.unwrap_or(f32::INFINITY) - 0.5).max(0.0));
    }
    let r = ui.scope(|ui| ui.horizontal(body).inner);
    let now = r.response.rect.width();
    if wide.is_none_or(|w| (w - now).abs() > 0.5) {
        ui.data_mut(|d| d.insert_temp(id, now));
        ui.ctx().request_discard("a row of buttons got its width");
    }
    r.inner
}

/// The paper a list in a dialog lies on. Its rows are close to each other, as wide as the list and
/// `interact_size.y` high.
pub fn sheet<R>(ui: &mut egui::Ui, body: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let p = pal();
    let list = |ui: &mut egui::Ui| {
        let row = (ui.text_style_height(&egui::TextStyle::Body) + 4.0).max(20.0);
        let s = ui.spacing_mut();
        // look: the rows of a list touch each other
        (s.item_spacing.y, s.interact_size.y, s.button_padding) = (0.0, row, vec2(step::XS, 1.0));
        ui.with_layout(egui::Layout::top_down_justified(egui::Align::LEFT), body).inner
    };
    egui::Frame::new().fill(p.paper).stroke(Stroke::new(1.0, p.edge)).inner_margin(step::XS).show(ui, list).inner
}

/// The ground under the heads of a list's columns, on its sheet.
pub fn heads(ui: &egui::Ui, r: Rect) {
    ui.painter().rect_filled(r.expand2(vec2(step::XS, 0.0)).with_min_y(r.top() - step::XS), 0.0, pal().soft);
}

/// The line of a window that says what went wrong, in the language of the window; nothing while there is nothing to say.
pub fn wrong(ui: &mut egui::Ui, de: bool, text: &str) {
    if !text.is_empty() {
        ui.colored_label(ui.visuals().error_fg_color, super::own_words(text, de));
    }
}

/// A button that ends a dialog or starts its work: all of them are equally big. True = clicked.
pub fn push(ui: &mut egui::Ui, text: &str) -> bool {
    push_if(ui, true, text)
}

pub fn push_if(ui: &mut egui::Ui, on: bool, text: &str) -> bool {
    let main = ["OK", "F2 OK", "Ja", "Yes", "Übernehmen", "Take over"].contains(&text);
    let draw = if main { look::main_button } else { look::button };
    // the row keeps the text in the middle, also below other things
    ui.horizontal(|ui| ui.add_enabled_ui(on, |ui| draw(ui, text).clicked()).inner).inner
}

/// The main button of a window whose buttons stand below each other, `size` big. True = clicked.
pub fn push_main(ui: &mut egui::Ui, on: bool, text: &str, size: egui::Vec2) -> bool {
    ui.add_enabled_ui(on, |ui| {
        ui.spacing_mut().interact_size.y = size.y;
        ui.allocate_ui_with_layout(size, egui::Layout::top_down_justified(egui::Align::Center), |ui| {
            look::main_button(ui, text).clicked()
        })
        .inner
    })
    .inner
}

/// Keeps the widgets of the shared look: `style` changes those in use with every frame.
pub fn keep_widgets(ctx: &egui::Context) {
    let of = |t| Some(ctx.style_of(t).visuals.widgets.clone());
    WIDGETS.set([of(egui::Theme::Light), of(egui::Theme::Dark)]);
}

thread_local! {
    /// light and dark
    static WIDGETS: RefCell<[Option<egui::style::Widgets>; 2]> = const { RefCell::new([None, None]) };
    static TREE_ALL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// The user's picture library: the texture and how many icons it holds.
    static LIB: RefCell<Option<(egui::TextureHandle, usize)>> = const { RefCell::new(None) };
    /// How much bigger the settings window is drawn: all of it, or its text alone.
    static CONF: std::cell::Cell<(f32, f32)> = const { std::cell::Cell::new((1.0, 1.0)) };
}

// ---- colours ----

/// The colours the window is drawn with; they follow the dark mode and the "other colours" of the settings.
#[derive(Clone, Copy, PartialEq)]
pub struct Pal {
    pub dark: bool,
    pub chrome: Color32,
    pub edge: Color32,
    pub soft: Color32,
    pub hot: Color32,
    pub hot_edge: Color32,
    /// head of the column the list is sorted by
    pub sorted: Color32,
    pub paper: Color32,
    pub ink: Color32,
    /// path line of the active and of the other side: (background, text)
    pub bar: [(Color32, Color32); 2],
}

const LIGHT: Pal = Pal {
    dark: false,
    chrome: look::LIGHT.back,
    edge: rgb(170, 173, 180),
    soft: look::LIGHT.line,
    hot: look::LIGHT.selected,
    hot_edge: look::LIGHT.accent,
    sorted: look::LIGHT.selected,
    paper: look::LIGHT.field,
    ink: look::LIGHT.text,
    bar: [(rgb(153, 188, 225), look::LIGHT.text), (look::LIGHT.line, look::LIGHT.text)],
};

const DARK: Pal = Pal {
    dark: true,
    chrome: look::DARK.back,
    edge: rgb(92, 95, 102),
    soft: look::DARK.line,
    hot: look::DARK.selected,
    hot_edge: look::DARK.accent,
    sorted: look::DARK.selected,
    paper: look::DARK.field,
    ink: look::DARK.text,
    bar: [(rgb(44, 86, 138), look::DARK.text), (look::DARK.line, look::DARK.text)],
};

thread_local! {
    static PAL: std::cell::Cell<Pal> = const { std::cell::Cell::new(LIGHT) };
    static OTHER: std::cell::Cell<[Option<Color32>; 36]> = const { std::cell::Cell::new([None; 36]) };
}

pub fn pal() -> Pal {
    PAL.get()
}

/// The colour set for entry `n` of the settings' "other colours".
pub fn other(n: usize) -> Option<Color32> {
    OTHER.get().get(n).copied().flatten()
}

fn palette(m: &More, dark: bool) -> Pal {
    let mut p = if dark { DARK } else { LIGHT };
    let o = |n: usize| m.other[n];
    if dark {
        // dark mode: text, background, highlights, edge, horizontal lines
        (p.ink, p.paper, p.hot, p.edge, p.soft) = (
            o(31).unwrap_or(p.ink),
            o(32).unwrap_or(p.paper),
            o(33).unwrap_or(p.hot),
            o(34).unwrap_or(p.edge),
            o(35).unwrap_or(p.soft),
        );
    }
    // title line of the file windows: text and background of the active side, then of the other
    p.bar = [
        (o(21).unwrap_or(p.bar[0].0), o(20).unwrap_or(p.bar[0].1)),
        (o(23).unwrap_or(p.bar[1].0), o(22).unwrap_or(p.bar[1].1)),
    ];
    p
}

/// A help text in the colours of the settings (text, background, edge); without any it looks like every other one.
pub fn hint(resp: egui::Response, t: &str) -> egui::Response {
    let [ink, fill, edge] = [27, 28, 29].map(other);
    if ink.or(fill).or(edge).is_none() {
        return resp.tip(t);
    }
    let mut frame = egui::Frame::popup(&resp.ctx.global_style());
    frame.fill = fill.unwrap_or(frame.fill);
    frame.stroke.color = edge.unwrap_or(frame.stroke.color);
    let mut tip = egui::Tooltip::for_enabled(&resp);
    tip.popup = tip.popup.frame(frame);
    tip.show(|ui| ui.label(egui::RichText::new(t).color(ink.unwrap_or(ui.visuals().text_color()))));
    resp
}

/// Draws `inner` in colours of the settings: text, background, marked text, its background; `None` leaves the standard.
pub fn tinted(ui: &mut egui::Ui, c: [Option<Color32>; 4], inner: impl FnOnce(&mut egui::Ui)) {
    let [ink, back, sel_ink, sel_back] = c;
    egui::Frame::new().fill(back.unwrap_or(Color32::TRANSPARENT)).show(ui, |ui| {
        let v = ui.visuals_mut();
        v.override_text_color = ink;
        v.selection.bg_fill = sel_back.unwrap_or(v.selection.bg_fill);
        v.selection.stroke.color = sel_ink.unwrap_or(v.selection.stroke.color);
        inner(ui)
    });
}

/// (factor for the whole settings window, factor for its text alone).
pub fn conf_scale() -> (f32, f32) {
    CONF.get()
}

pub fn dialog_family() -> egui::FontFamily {
    family(2)
}

/// A new tree opens all its branches.
pub fn tree_all() -> bool {
    TREE_ALL.get()
}

/// The user has a picture library: it goes before the pictures of the desktop.
#[cfg(all(unix, not(target_os = "macos")))]
pub fn has_lib() -> bool {
    LIB.with_borrow(Option::is_some)
}

/// Draws icon `ic` from the user's picture library; false = it has none for this number.
pub fn lib_icon(p: &egui::Painter, r: Rect, ic: u8) -> bool {
    LIB.with_borrow(|l| match l {
        Some((tex, n)) if (ic as usize) < *n => {
            let (a, b) = (ic as f32 / *n as f32, (ic as f32 + 1.0) / *n as f32);
            p.image(tex.id(), r, Rect::from_min_max(pos2(a, 0.0), pos2(b, 1.0)), Color32::WHITE);
            true
        }
        _ => false,
    })
}

/// A picture with square icons side by side, as many as its height fits into its width.
fn load_lib(ctx: &egui::Context, file: &str) -> Option<(egui::TextureHandle, usize)> {
    if file.is_empty() || std::fs::metadata(file).ok()?.len() > 20 << 20 {
        return None;
    }
    let im = image::open(file).ok()?.to_rgba8();
    let (w, h) = (im.width() as usize, im.height() as usize);
    let n = (w / h.max(1)).min(255);
    (n > 0 && h <= 256).then(|| {
        let img = egui::ColorImage::from_rgba_unmultiplied([w, h], im.as_raw());
        (ctx.load_texture("icons", img, Default::default()), n)
    })
}

impl App {
    /// Once a frame: what the drawing reads from outside `Opts` follows the settings.
    pub fn look(&mut self, ctx: &egui::Context) {
        let m = &self.opts.m;
        TREE_ALL.set(m.tree_all);
        CONF.set(if m.scale_boxes { (m.scale, 1.0) } else { (1.0, m.scale) });
        let want = [egui::ThemePreference::Light, egui::ThemePreference::Dark, egui::ThemePreference::System]
            [m.dark.min(2) as usize];
        if ctx.options(|o| o.theme_preference) != want {
            ctx.set_theme(want);
        }
        let pal = palette(m, ctx.theme() == egui::Theme::Dark);
        OTHER.set(m.other);
        if pal != PAL.get() {
            PAL.set(pal);
            // the list's standard colours follow the window's
            self.opts.look = conf::look(&self.set);
        }
        if self.x.fonts != self.opts.m.fonts {
            self.x.fonts = self.opts.m.fonts.clone();
            set_fonts(ctx, Some(&self.opts.m));
            style(ctx, &self.opts.m, false);
        }
        if self.x.icon_lib != self.opts.m.icon_lib {
            self.x.icon_lib = self.opts.m.icon_lib.clone();
            let lib = load_lib(ctx, &self.x.icon_lib);
            LIB.with_borrow_mut(|l| *l = lib);
        }
    }
}

/// The fonts a chooser offers: (name, file), from the folders the system keeps them in.
pub fn font_files() -> Vec<(String, String)> {
    let mut dirs: Vec<PathBuf> = vec![];
    if cfg!(windows) {
        dirs.extend(std::env::var_os("WINDIR").map(|w| PathBuf::from(w).join("Fonts")));
        dirs.extend(std::env::var_os("LOCALAPPDATA").map(|w| PathBuf::from(w).join("Microsoft/Windows/Fonts")));
    } else {
        dirs.extend(
            ["/System/Library/Fonts", "/Library/Fonts", "/usr/share/fonts", "/usr/local/share/fonts"]
                .map(PathBuf::from),
        );
        for own in [".fonts", ".local/share/fonts", "Library/Fonts"] {
            dirs.extend(std::env::var_os("HOME").map(|h| PathBuf::from(h).join(own)));
        }
    }
    let mut v = vec![];
    // ponytail: of a collection (.ttc) the first font only; the others need a number in the setting
    let mut walk = |d: &Path, deep: u8, dirs: &mut Vec<(PathBuf, u8)>| {
        for e in std::fs::read_dir(d).into_iter().flatten().flatten().take(4000) {
            let p = e.path();
            let ext = p.extension().and_then(|x| x.to_str()).unwrap_or("").to_ascii_lowercase();
            if p.is_dir() && deep < 3 {
                dirs.push((p, deep + 1));
            } else if ["ttf", "otf", "ttc"].contains(&ext.as_str()) {
                let stem = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                let name = std::fs::File::open(&p).ok().and_then(font_name).unwrap_or(stem);
                v.push((name, p.text()));
            }
        }
    };
    let mut todo: Vec<(PathBuf, u8)> = dirs.into_iter().map(|d| (d, 0)).collect();
    while let Some((d, deep)) = todo.pop() {
        walk(&d, deep, &mut todo);
    }
    v.sort_by_key(|f| f.0.to_lowercase());
    v.dedup_by(|a, b| a.0 == b.0);
    v
}

/// The full name of a font file (name table, entry 4), when it has one that can be read. Only the table
/// directory and the name table are read, never the outlines.
pub fn font_name(mut f: impl Read + Seek) -> Option<String> {
    let mut head = [0u8; 12];
    f.read_exact(&mut head).ok()?;
    if head.starts_with(b"ttcf") {
        // a collection: the first font's directory lies elsewhere
        let mut at = [0u8; 4];
        f.read_exact(&mut at).ok()?;
        f.seek(std::io::SeekFrom::Start(u32::from_be_bytes(at).into())).ok()?;
        f.read_exact(&mut head).ok()?;
    }
    let mut dir = vec![0u8; u16_be(&head, 4)?.min(64) * 16];
    f.read_exact(&mut dir).ok()?;
    let (at, len) = name_place(&dir)?;
    // the name table is a few kilobytes (some CJK fonts reach hundreds of kilobytes); a bigger claim is a damaged file
    if len > 8 << 20 {
        return None;
    }
    f.seek(std::io::SeekFrom::Start(at as u64)).ok()?;
    let mut table = vec![0u8; len];
    f.read_exact(&mut table).ok()?;
    name_table_name(&table)
}

fn u16_be(b: &[u8], at: usize) -> Option<usize> {
    b.get(at..at + 2).map(|s| u16::from_be_bytes([s[0], s[1]]) as usize)
}

fn u32_be(b: &[u8], at: usize) -> Option<usize> {
    b.get(at..at + 4).map(|s| u32::from_be_bytes([s[0], s[1], s[2], s[3]]) as usize)
}

/// Where the name table lies, as (offset, length) in the file, from the table directory (16 bytes an entry).
fn name_place(dir: &[u8]) -> Option<(usize, usize)> {
    let e = dir.as_chunks::<16>().0.iter().find(|e| &e[..4] == b"name")?;
    Some((u32_be(e, 8)?, u32_be(e, 12)?))
}

/// The name of entry 4 in a name table; offsets count from the table's start.
fn name_table_name(t: &[u8]) -> Option<String> {
    let (count, strings) = (u16_be(t, 2)?, u16_be(t, 4)?);
    let mut best = None;
    for r in (0..count.min(400)).map(|r| 6 + r * 12) {
        let (platform, id, len, off) = (u16_be(t, r)?, u16_be(t, r + 6)?, u16_be(t, r + 8)?, u16_be(t, r + 10)?);
        if id != 4 {
            continue;
        }
        let raw = t.get(strings + off..strings + off + len)?;
        let s: String = if platform == 1 {
            raw.iter().map(|c| *c as char).collect()
        } else {
            String::from_utf16_lossy(
                &raw.as_chunks::<2>().0.iter().map(|c| u16::from_be_bytes([c[0], c[1]])).collect::<Vec<_>>(),
            )
        };
        let s = s.trim().to_string();
        if !s.is_empty() && s.chars().count() <= 80 {
            // the Windows entry (3) is Unicode; take it when there is one
            if platform == 3 {
                return Some(s);
            }
            best.get_or_insert(s);
        }
    }
    best
}

// ---- icons ----

/// Where a panel's folder lies: 0 a disk, 1 a floppy, 2 the network, 3 no folder of the file system (archive, FTP).
pub fn place(pan: &Panel) -> u8 {
    if pan.zip.is_some() || pan.remote.is_some() {
        return 3;
    }
    // ponytail: by the path's look; a network drive with a letter counts as a disk
    let d = pan.dir.text();
    if d.starts_with("\\\\") && !d.starts_with("\\\\?\\") {
        2
    } else if cfg!(windows)
        && (d.starts_with("A:") || d.starts_with("B:") || d.starts_with("a:") || d.starts_with("b:"))
    {
        1
    } else {
        0
    }
}

const SPECIAL: [&str; 14] = [
    "desktop",
    "documents",
    "dokumente",
    "downloads",
    "pictures",
    "bilder",
    "music",
    "musik",
    "videos",
    "favorites",
    "favoriten",
    "contacts",
    "kontakte",
    "onedrive",
];
const PACKED: [&str; 12] = ["zip", "7z", "rar", "tar", "gz", "tgz", "bz2", "xz", "arj", "lha", "cab", "jar"];
const TEXTS: [&str; 10] = ["txt", "md", "log", "ini", "cfg", "csv", "json", "xml", "htm", "html"];
const PROGRAMS: [&str; 10] = ["exe", "com", "bat", "cmd", "msi", "lnk", "sh", "app", "desktop", "appimage"];

/// The picture of a list row.
pub fn row_pic(e: &Entry, m: &More, place: u8) -> u8 {
    let lower = e.name.to_lowercase();
    if e.is_dir {
        return match place {
            _ if e.name == ".." => 23,
            2 | 3 if m.virt => 27,
            0 | 1 if m.special && SPECIAL.contains(&lower.as_str()) => 26,
            _ if m.std_icons => 23,
            _ => 29,
        };
    }
    let ext = mech::split_name(&lower).1;
    let program = m.kind == 0 && !(place == 1 && m.exe_floppy) && !(place == 2 && m.exe_net);
    match ext {
        _ if m.kind >= 2 => 24,
        x if views::PIC_EXT.contains(&x) => 3,
        x if PACKED.contains(&x) => 9,
        x if TEXTS.contains(&x) => 17,
        x if program && PROGRAMS.contains(&x) => 28,
        _ if m.std_icons => 24,
        _ => 30,
    }
}

/// A shortcut gets a small arrow in the corner of its picture.
pub fn overlay(p: &egui::Painter, b: Rect, e: &Entry, m: &More) {
    let ext = e.name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    // a symbolic link gets the arrow too, folders included
    let linked = !e.link.is_empty();
    if m.overlay && (linked || (!e.is_dir && matches!(ext.as_str(), "lnk" | "url" | "desktop"))) {
        let k = b.width() / 16.0;
        let box_ = Rect::from_min_size(b.left_bottom() + vec2(0.0, -7.0 * k), vec2(7.0 * k, 7.0 * k));
        // look: a sheet of paper
        p.rect(box_, 0.0, Color32::WHITE, Stroke::new(1.0, rgb(110, 110, 110)), StrokeKind::Inside);
        let (a, z) = (box_.left_bottom() + vec2(2.0, -2.0) * k, box_.right_top() + vec2(-2.0, 2.0) * k);
        p.line_segment([a, z], Stroke::new(1.2, rgb(40, 90, 190)));
        p.line_segment([z, z + vec2(-2.5, 0.0) * k], Stroke::new(1.2, rgb(40, 90, 190)));
        p.line_segment([z, z + vec2(0.0, 2.5) * k], Stroke::new(1.2, rgb(40, 90, 190)));
    }
}

// ---- lists ----

/// The raised edge of a button or column head: light above and left, dark below and right.
pub fn raise(p: &egui::Painter, r: Rect) {
    let (light, dark) =
        // look: light falls on a raised edge
        (Stroke::new(1.0, if pal().dark { pal().soft } else { Color32::WHITE }), Stroke::new(1.0, pal().edge));
    p.hline(r.x_range(), r.top() + 0.5, light);
    p.vline(r.left() + 0.5, r.y_range(), light);
    p.hline(r.x_range(), r.bottom() - 0.5, dark);
    p.vline(r.right() - 0.5, r.y_range(), dark);
}

/// The file types with a colour of their own: wildcards, "<" and a regular expression, or ">" and a saved search.
pub fn type_colors(s: &conf::Settings) -> Vec<(String, Color32)> {
    if !s.on("farben.nach_typ") {
        return vec![];
    }
    s.recs("types").iter().filter_map(|r| Some((r.first()?.clone(), conf::parse_color(r.get(1)?)?))).collect()
}

/// Background and text colour of a row: the colour of its file type wins over the plain text colour.
pub fn row_colors(o: &Opts, n: usize, e: &Entry, bar: bool) -> (Color32, Color32) {
    let (fill, color) = conf::row_colors(&o.look, n, e.selected, bar);
    let fits = |(n, t): &(usize, &(String, Color32))| {
        e.tint == Some(*n) || !super::find::special(&t.0) && mech::wild(&t.0, &e.name)
    };
    let own = (!e.selected && !bar && e.name != "..").then(|| o.m.types.iter().enumerate().find(fits)).flatten();
    (fill, own.map_or(color, |t| t.1 .1))
}

/// The places of the full list's columns in the settings.
pub const STOPS: [&str; 4] = ["format.tab_erw", "format.tab_groesse", "format.tab_datum", "format.tab_attr"];

/// How many times as wide as with the normal font the columns are in a list of this width. They leave the names a
/// quarter of it, or what stands before them when they do not follow the window's width.
fn stretch(o: &Opts, width: f32) -> f32 {
    let [ext, _, _, attr, _] = o.m.stops;
    let most = if o.m.stops_fit {
        width * 0.75 / ((attr - ext) * TAB_UNIT + ATTR_W)
    } else {
        width / (attr * TAB_UNIT + ATTR_W)
    };
    o.m.wide.min(most).max(1.0)
}

/// The places of the columns as they are drawn in a list of this width: the settings', wider for a bigger font as long
/// as they are the default ones.
pub fn stops_now(o: &Opts, width: f32) -> [f32; 4] {
    let k = if o.m.stops_own { 1.0 } else { stretch(o, width) };
    [0, 1, 2, 3].map(|n| o.m.stops[n] * k)
}

/// The columns of the full list between `left` and `right`.
pub struct Stops {
    pub ext: f32,
    /// where the size column's head starts, and where a size ends
    pub size: f32,
    pub size_end: f32,
    pub date: f32,
    pub attr: f32,
}

/// The room for the attributes at the right edge: four letters, or the nine of the rights outside Windows.
const ATTR_W: f32 = if cfg!(windows) { 37.0 } else { 66.0 };

pub fn stops(o: &Opts, left: f32, right: f32) -> Stops {
    let [ext, size, date, attr] = stops_now(o, right - left);
    let k = stretch(o, right - left);
    let u = |n: f32| (n * TAB_UNIT).round();
    // a longer date pushes the columns before it to the left
    let extra = mech::date_extra(&o.fmt) as f32 * 6.0 * k;
    let (ext_x, size_end, date_x, attr_x) = if o.m.stops_fit {
        // the attributes keep their place at the right edge; the others keep their distances
        let attr_x = right - ATTR_W * k;
        let date_x = attr_x - u(attr - date) - extra;
        let ext_x = date_x - u(date - ext);
        // in a narrow list the extensions leave the names what they do not need themselves
        let ext_x = if o.m.stops_own { ext_x } else { ext_x.max((left + 90.0 * k).min(date_x - 82.0 * k)) };
        (ext_x, date_x - u(date - size) - 0.5, date_x, attr_x)
    } else {
        let date_x = left + u(date) - extra;
        (left + u(ext) - extra, date_x - u(date - size) - 0.5, date_x, left + u(attr))
    };
    Stops { ext: ext_x, size: (date_x - 54.0 * k).max(ext_x + 12.0).min(date_x), size_end, date: date_x, attr: attr_x }
}

/// Where the comment column of the comments list starts.
pub fn comment_x(o: &Opts, list: Rect) -> f32 {
    (list.left() + (o.m.stops[4] * TAB_UNIT).round())
        .clamp(list.left() + 60.0, (list.right() - 40.0).max(list.left() + 60.0))
}

/// The help text of a row: with the settings' tips its comment and what the system knows; else the name when it is cut off.
pub fn tip(e: &Entry, pan: &Panel, o: &Opts, cut: bool) -> Option<String> {
    if !o.m.tips {
        return (o.full_tip && cut).then(|| e.name.clone());
    }
    let mut lines = vec![e.name.clone()];
    if o.m.tip_notes {
        lines.extend(pan.notes.get(&e.name).cloned());
    }
    let field = |f: u8| modes::field_text(e, f, pan, o);
    if o.m.tip_sys && e.name != ".." {
        lines.push(format!("{}  {}", field(0), field(1)).trim().to_string());
    }
    for f in &o.m.tip_fields {
        let name = modes::FIELDS.get(*f as usize).map_or("", |n| n.0);
        lines.push(format!("{name}: {}", field(*f)));
    }
    Some(lines.join("\n"))
}

/// Opens every branch of a tree, down to five levels and 3000 folders.
pub fn tree_full(t: &mut Tree, hidden: bool) {
    let keep = t.rows.get(t.cur).map(|r| r.0.clone());
    let mut n = 0;
    // ponytail: a cap instead of loading in the background; a bigger tree stays closed below it
    while n < t.rows.len() && t.rows.len() < 3000 {
        if !t.rows[n].2 && t.rows[n].1 < 5 {
            t.toggle(n, hidden);
        }
        n += 1;
    }
    if let Some(at) = keep.and_then(|k| t.rows.iter().position(|r| r.0 == k)) {
        t.cur = at;
    }
}

// ---- the settings window ----

/// The name of a font and the sample line below it on the font page: what is picked, in its size.
pub fn font_label(s: &conf::Settings, key: &str, de: bool) -> Option<(String, Option<FontId>)> {
    let (which, part) = key.strip_prefix("schrift.")?.split_once('_')?;
    let n = ["liste", "haupt", "dialog"].iter().position(|w| *w == which)?;
    let f = font_of(s.free(FONT_KEYS[n]));
    match part {
        // the font itself shows once it is in use (Apply)
        "probe" => {
            let line =
                tr(de, "Größere Äpfel für 1234567890 €, Übung & Maß", "Bigger apples for 1234567890 €, just a test");
            Some((line.into(), Some(FontId::new(f.map_or(12.0, |f| px(f.2)), family(n)))))
        }
        "name" => Some((f.map_or("Segoe UI, 9".into(), |f| format!("{}, {}", f.1, f.2)), None)),
        _ => None,
    }
}

/// The font chooser: the fonts of the system and the size in points. Returns (OK, back to the standard font, cancel).
pub fn font_ui(
    ui: &mut egui::Ui,
    de: bool,
    files: &[(String, String)],
    pick: &mut Option<usize>,
    pt: &mut String,
) -> (bool, bool, bool) {
    ui.strong(tr(de, "Schrift wählen", "Pick a font"));
    sheet(ui, |ui| {
        egui::ScrollArea::vertical().max_height(300.0).auto_shrink([false, false]).show(ui, |ui| {
            for (n, f) in files.iter().enumerate() {
                if ui.selectable_label(*pick == Some(n), f.0.as_str()).clicked() {
                    *pick = Some(n);
                }
            }
        })
    });
    ui.horizontal(|ui| {
        ui.label(tr(de, "Größe in Punkt:", "Size in points:"));
        ui.add(egui::TextEdit::singleline(pt).char_limit(4).desired_width(40.0));
    });
    let mut out = (false, false, false);
    buttons(ui, |ui| {
        out.0 = push(ui, "OK");
        out.1 = ui.button(tr(de, "Standardschrift", "Standard font")).clicked();
        out.2 = push(ui, tr(de, "Abbrechen", "Cancel"));
    });
    out
}

/// One row of a table: its cells by their kind, then the Remove button; true when that was pressed.
fn table_row(ui: &mut egui::Ui, de: bool, heads: &[(String, u8)], r: &mut [String], width: f32) -> bool {
    for (cell, h) in r.iter_mut().zip(heads) {
        table_cell(ui, h.1, cell, width);
    }
    ui.button(tr(de, "Entfernen", "Remove")).clicked()
}

/// One cell of a table by its kind: 1 colour with its field, 2 tick box, else a text field.
fn table_cell(ui: &mut egui::Ui, kind: u8, cell: &mut String, width: f32) {
    match kind {
        1 => {
            ui.horizontal(|ui| {
                // look: the colour of a type before one is picked
                let mut c = conf::parse_color(cell).unwrap_or(Color32::BLACK);
                if egui::color_picker::color_edit_button_srgba(ui, &mut c, egui::color_picker::Alpha::Opaque).changed()
                {
                    let [r, g, b, _] = c.to_array();
                    *cell = format!("#{r:02x}{g:02x}{b:02x}");
                }
                ui.add(egui::TextEdit::singleline(cell).char_limit(7).desired_width(60.0));
            });
        }
        2 => {
            let mut on = cell == "1";
            if ui.checkbox(&mut on, "").changed() {
                *cell = (on as u8).to_string();
            }
        }
        _ => {
            ui.add(egui::TextEdit::singleline(cell).char_limit(500).desired_width(width));
        }
    }
}

/// A list of the user's own as a table; per column its caption and kind: 0 text, 1 colour, 2 tick box.
/// Returns (OK, cancel).
pub fn table_ui(
    ui: &mut egui::Ui,
    de: bool,
    title: &str,
    heads: &[(String, u8)],
    rows: &mut Vec<Vec<String>>,
) -> (bool, bool) {
    ui.strong(title);
    let mut gone = None;
    let width = if heads.len() > 3 { 110.0 } else { 190.0 };
    egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
        egui::Grid::new("table").num_columns(heads.len() + 1).show(ui, |ui| {
            for h in heads {
                ui.label(h.0.as_str());
            }
            ui.end_row();
            for (n, r) in rows.iter_mut().enumerate() {
                r.resize(heads.len(), String::new());
                if table_row(ui, de, heads, r, width) {
                    gone = Some(n);
                }
                ui.end_row();
            }
        });
    });
    if let Some(n) = gone {
        rows.remove(n);
    }
    let mut out = (false, false);
    ui.horizontal(|ui| {
        if ui.add_enabled(rows.len() < 200, egui::Button::new(tr(de, "Zeile hinzufügen", "Add row"))).clicked() {
            let fresh = |h: &(String, u8)| ["", "#0000ff", "0"][h.1.min(2) as usize].to_string();
            rows.push(heads.iter().map(fresh).collect());
        }
        at_end(ui, |ui| {
            out.0 = push(ui, "OK");
            out.1 = push(ui, tr(de, "Abbrechen", "Cancel"));
        });
    });
    out
}

impl conf::Win {
    /// Opens the list `name` as a table in front of the settings.
    pub fn table(&mut self, name: &str, title: &str, heads: &[(&str, u8)]) {
        let heads = heads.iter().map(|h| (h.0.to_string(), h.1)).collect();
        self.front =
            Some(confpages::Front::Table { name: name.into(), title: title.into(), heads, rows: self.set.recs(name) });
    }

    fn lock_set(&mut self, n: usize) {
        let pic = modes::tab_icons(true).get(n).map_or(0, |i| i.0);
        self.set.set_free("tab.lock", &if pic == 0 { String::new() } else { pic.to_string() });
    }

    /// A field of the tips: picked once it is in, picked again it is out.
    fn tip_field(&mut self, n: usize) {
        let mut f: Vec<String> =
            self.set.free("tip.fields").split(',').filter(|f| !f.is_empty()).map(String::from).collect();
        let n = n.to_string();
        match f.iter().position(|x| *x == n) {
            Some(at) => drop(f.remove(at)),
            None => f.push(n),
        }
        self.set.set_free("tip.fields", &f.join(","));
    }

    /// The font chooser's OK or "standard font". False = it stays open, with a note why.
    pub fn font_close(
        &mut self,
        n: usize,
        files: &[(String, String)],
        pick: Option<usize>,
        pt: &str,
        reset: bool,
        de: bool,
    ) -> bool {
        let size = pt.trim().replace(',', ".").parse::<f32>().ok().filter(|s| (4.0..=72.0).contains(s));
        match (reset, pick.and_then(|p| files.get(p)), size) {
            (true, ..) => self.set.set_free(FONT_KEYS[n], ""),
            (_, Some(f), Some(size)) => {
                self.set.set_free(FONT_KEYS[n], &format!("{}\t{}\t{size}", f.1, f.0));
                self.note =
                    tr(de, "Die Schrift gilt nach Anwenden oder OK.", "The font is used after Apply or OK.").into();
            }
            _ => {
                self.note =
                    tr(de, "Eine Schrift wählen, Größe 4 bis 72 Punkt.", "Pick a font, size 4 to 72 points.").into();
                return false;
            }
        }
        true
    }

    /// Opens the font chooser for font number `n`.
    pub fn font_front(&mut self, n: usize) {
        let files = font_files();
        let now = font_of(self.set.free(FONT_KEYS[n]));
        let at = now.as_ref().and_then(|f| files.iter().position(|x| x.1 == f.0));
        self.front = Some(confpages::Front::Font { n, files, pick: at, pt: now.map_or(9.0, |f| f.2).to_string() });
    }

    /// The buttons of the pages wired last. False = not one of them.
    pub fn push_more(&mut self, key: &str, de: bool) -> bool {
        let pick = |title: &str, items: Vec<String>, then: fn(&mut conf::Win, usize)| {
            Some(confpages::Front::Pick { title: title.into(), items, then })
        };
        if let Some(n) =
            ["schrift.liste_aendern", "schrift.haupt_aendern", "schrift.dialog_aendern"].iter().position(|k| *k == key)
        {
            self.font_front(n);
            return true;
        }
        match key {
            "tabs.symbole_mehr" => {
                let mut items: Vec<String> = modes::tab_icons(de).into_iter().map(|i| i.1).collect();
                items[0] = tr(de, "Schloss", "Padlock").into();
                self.front =
                    pick(tr(de, "Symbol für gesperrte Tabs", "Symbol for locked tabs"), items, conf::Win::lock_set);
            }
            "ansicht.kommentar_plus" => {
                let have: Vec<&str> = self.set.free("tip.fields").split(',').collect();
                let item = |(n, f): (usize, &(&str, &str))| {
                    format!("{}{}", if have.contains(&n.to_string().as_str()) { "✔ " } else { "" }, tr(de, f.0, f.1))
                };
                let items = modes::FIELDS.iter().enumerate().map(item).collect();
                self.front = pick(
                    tr(de, "Im Tipp zeigen (noch einmal wählen entfernt)", "Show in the tip (pick again to remove)"),
                    items,
                    conf::Win::tip_field,
                );
            }
            "symbole.standard_symbolbibliothek_wa" => {
                let here = std::env::current_dir().unwrap_or_default();
                self.front = Some(confpages::Front::file("icons.lib", self.set.free("icons.lib"), &here));
                self.note = tr(
                    de,
                    "Ein Bild mit quadratischen Symbolen nebeneinander.",
                    "A picture with square icons side by side.",
                )
                .into();
            }
            "farben.nach_typ_definieren" => {
                let heads = [
                    (tr(de, "Dateitypen: *.txt *.md oder >Suche", "File types: *.txt *.md or >search"), 0),
                    (tr(de, "Farbe", "Colour"), 1),
                ];
                self.table("types", tr(de, "Farben nach Dateityp", "Colours by file type"), &heads);
            }
            _ => return self.push_in_window(key, de),
        }
        true
    }
}

/// The sub-folders under a part of the path line the mouse rests on.
pub struct Crumb {
    side: usize,
    dir: PathBuf,
    since: f64,
    at: egui::Pos2,
    rows: Option<Vec<String>>,
}

/// Shows the list once the mouse stayed on `part` (the folder and where its name starts) for a moment.
/// Returns the folder picked from it.
pub fn crumb_pop(
    ui: &egui::Ui,
    st: &mut Option<Crumb>,
    side: usize,
    part: Option<(&Path, egui::Pos2)>,
    hidden: bool,
) -> Option<PathBuf> {
    let now = ui.input(|i| i.time);
    if let Some((d, at)) = part {
        if !st.as_ref().is_some_and(|c| c.side == side && c.dir == d) {
            *st = Some(Crumb { side, dir: d.into(), since: now, at, rows: None });
        }
    }
    let c = st.as_mut().filter(|c| c.side == side)?;
    let Some(rows) = &c.rows else {
        if part.is_none() {
            *st = None;
        } else {
            fill_crumb(ui, c, now, hidden);
        }
        return None;
    };
    let (go, rect) = crumb_list(ui, c, side, rows);
    let away = ui.input(|i| i.pointer.hover_pos()).is_none_or(|q| !rect.expand(6.0).contains(q));
    if go.is_some() || (away && part.is_none()) || ui.input(|i| i.key_pressed(Key::Escape)) {
        *st = None;
    }
    go
}

/// The folders under the part once the mouse rested there long enough; until then a repaint is asked for.
fn fill_crumb(ui: &egui::Ui, c: &mut Crumb, now: f64, hidden: bool) {
    if now - c.since > 0.6 {
        let mut dirs: Vec<String> = fsops::list_dir(&c.dir, hidden)
            .unwrap_or_default()
            .into_iter()
            .filter(|e| e.is_dir && e.name != "..")
            .map(|e| e.name)
            .collect();
        dirs.sort_by_key(|d| d.to_lowercase());
        // ponytail: the first 500 folders; a longer list would need its own search
        dirs.truncate(500);
        c.rows = Some(dirs);
    } else {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
    }
}

/// The list of folders in its popup: the folder clicked is returned, and the popup's rectangle.
fn crumb_list(ui: &egui::Ui, c: &Crumb, side: usize, rows: &[String]) -> (Option<PathBuf>, egui::Rect) {
    let mut go = None;
    let area = egui::Area::new(egui::Id::unique(("crumb", side))).order(egui::Order::Foreground).fixed_pos(c.at).show(
        ui.ctx(),
        |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                egui::ScrollArea::vertical().max_height(300.0).show(ui, |ui| {
                    for name in rows {
                        if ui.selectable_label(false, name).clicked() {
                            go = Some(c.dir.at(name));
                        }
                    }
                    if rows.is_empty() {
                        ui.weak("-");
                    }
                });
            });
        },
    );
    (go, area.response.rect)
}

/// Gives the check boxes in a menu their border back. egui takes it away there, which leaves white on white.
pub fn framed_boxes(ui: &mut egui::Ui) {
    let style = ui.ctx().style_of(ui.theme());
    ui.visuals_mut().widgets.inactive.bg_stroke = style.visuals.widgets.inactive.bg_stroke;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::*;

    #[test]
    fn distances_and_colours_come_from_the_shared_look() {
        look::check::sources(concat!(env!("CARGO_MANIFEST_DIR"), "/src"));
    }

    /// egui takes the border of a check box away in menus.
    #[test]
    fn check_boxes_in_a_menu_have_their_border() {
        let ctx = egui::Context::default();
        look::set_up(&ctx, look::Density::Compact);
        let mut widths = [0.0; 2];
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            egui::containers::menu::menu_style(ui.style_mut());
            widths[0] = ui.visuals().widgets.inactive.bg_stroke.width;
            framed_boxes(ui);
            widths[1] = ui.visuals().widgets.inactive.bg_stroke.width;
        });
        out.textures_delta.clear();
        assert!(widths[0] == 0.0 && widths[1] > 0.0, "{widths:?}");
    }

    #[test]
    fn defaults_keep_the_list_as_it_was() {
        let o = Opts::default();
        assert_eq!((o.m.row, o.m.icon, o.m.name_dx, o.m.scale), (ROW, 16.0, 20.0, 1.0));
        let s = stops(&o, 0.0, 500.0);
        let date = 500.0 - ATTR_W - 89.0 - mech::date_extra(&o.fmt) as f32 * 6.0;
        assert_eq!(
            (s.attr, s.date, s.size, s.ext, s.size_end),
            (500.0 - ATTR_W, date, date - 54.0, date - 92.0, date - 5.5)
        );
        // in a narrow list the names get what the extensions can spare
        let s = stops(&o, 0.0, 250.0);
        assert!(s.ext > s.date - 92.0 && s.size - s.ext >= 28.0, "{} {} {}", s.ext, s.size, s.date);
    }

    #[test]
    fn fonts_have_names() {
        // a name table with one Windows entry "Ab"
        let mut b = vec![0, 1, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0];
        b.extend(b"name");
        b.extend([0, 0, 0, 0, 0, 0, 0, 28, 0, 0, 0, 22]);
        b.extend([0, 0, 0, 1, 0, 18, 0, 3, 0, 1, 4, 9, 0, 4, 0, 4, 0, 0]);
        b.extend([0, b'A', 0, b'b']);
        assert_eq!(font_name(std::io::Cursor::new(&b)).as_deref(), Some("Ab"));
        assert_eq!(font_name(std::io::Cursor::new(&b[..30])), None);
        assert_eq!(font_of("C:\\f.ttf\tSome Font\t11"), Some(("C:\\f.ttf".into(), "Some Font".into(), 11.0)));
        assert_eq!(font_of("C:\\f.ttf\tSome Font\t500"), None);
    }

    #[test]
    fn font_file_names_come_from_the_name_table_alone() {
        // the name table of the test above, behind 100 kB of outline data the scan must not read
        let mut b = vec![0, 1, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0];
        b.extend(b"name");
        b.extend([0, 0, 0, 0]);
        let at = 28 + 100_000u32;
        b.extend(at.to_be_bytes());
        b.extend([0, 0, 0, 22]);
        b.resize(at as usize, 7);
        b.extend([0, 0, 0, 1, 0, 18, 0, 3, 0, 1, 4, 9, 0, 4, 0, 4, 0, 0, 0, b'A', 0, b'b']);
        let p = std::env::temp_dir().join(format!("twin-panel-font-{}.ttf", std::process::id()));
        std::fs::write(&p, &b).unwrap();
        let name = std::fs::File::open(&p).ok().and_then(font_name);
        std::fs::remove_file(&p).ok();
        assert_eq!(name.as_deref(), Some("Ab"));
    }

    #[test]
    #[ignore = "measures the font chooser's scan of the system's font folders"]
    fn font_files_timing() {
        for _ in 0..3 {
            let t = std::time::Instant::now();
            let n = font_files().len();
            println!("font_files: {n} fonts in {:?}", t.elapsed());
        }
    }

    /// It is drawn smaller then, and that needs all of it.
    #[test]
    fn a_dialog_bigger_than_the_window_is_not_cut_off() {
        let ctx = egui::Context::default();
        let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 600.0));
        for big in [vec2(1500.0, 300.0), vec2(300.0, 1500.0)] {
            let mut cut = vec![];
            for _ in 0..3 {
                let input = egui::RawInput { screen_rect: Some(screen), ..Default::default() };
                let mut out = ctx.run_ui(input, |ui| {
                    modal(ui.ctx(), "big").show(ui.ctx(), |ui| {
                        let r = ui.allocate_exact_size(big, egui::Sense::hover()).0;
                        cut.push(!ui.clip_rect().contains_rect(r));
                    });
                });
                out.textures_delta.clear();
            }
            assert!(!cut[2], "{big:?}: {cut:?}");
        }
    }
}
