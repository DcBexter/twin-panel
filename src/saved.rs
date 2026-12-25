//! What the program remembers from one start to the next beside the settings: lists and columns, folders visited, tabs,
//! buttons, connections and the place of the window. Each is a line `key=value` in the settings file.
use super::{address, bars, egui, favs, fsops, ftpdlg, mech, modes, pos2, startargs, sys, tr, App, Panel, Path, TOOLS};
use crate::raw::{self, Raw};

/// Writes one `key=value` line of the saved settings; line breaks in the value become spaces.
fn put_line(out: &mut String, k: &str, v: String) {
    *out += &format!("{k}={}\n", v.replace(['\n', '\r'], " "));
}

/// The lock and the own title of a tab, as the saved settings keep them.
fn tab_extra(t: &Panel) -> Option<String> {
    (t.x.lock != 0 || !t.x.title.is_empty())
        .then(|| format!("{}\t{}", t.x.lock, t.x.title.replace(['\t', '\r', '\n'], " ")))
}

/// Four numbers "x,y,width,height" of a saved window; x and y are NaN when the place is not known.
pub fn parse_pos(v: &str) -> Option<[f32; 4]> {
    let n: Vec<f32> = v.split(',').map(|s| s.trim().parse().ok()).collect::<Option<_>>()?;
    let [mut x, mut y, w, h] = <[f32; 4]>::try_from(n).ok()?;
    if !(640.0..=20000.0).contains(&w) || !(360.0..=20000.0).contains(&h) {
        return None;
    }
    // whether a screen is there is asked where a window opens, see `sys::on_screen`
    if !(x.abs() <= 100000.0 && y.abs() <= 100000.0) {
        (x, y) = (f32::NAN, f32::NAN);
    }
    Some([x, y, w, h])
}

impl App {
    /// Everything beyond language, hidden files and the two folders; only what differs from the defaults.
    pub fn conf_extra(&self) -> String {
        let mut out = String::new();
        self.conf_views(&mut out);
        self.conf_history(&mut out);
        self.conf_settings(&mut out);
        self.conf_lists(&mut out);
        self.conf_tabs(&mut out);
        out
    }

    /// The list style, columns and view mode of both panels.
    fn conf_views(&self, out: &mut String) {
        for (i, p) in self.panels.iter().enumerate() {
            self.conf_view(i, p, out);
        }
    }

    /// The list style, columns, view mode, order and cursor of panel `i`.
    fn conf_view(&self, i: usize, p: &Panel, out: &mut String) {
        // the list style of program start stays when new ones are not to be saved
        let mode = if self.opts.save_mode { p.mode } else { self.start_state.1[i] };
        if mode != 0 {
            put_line(out, &format!("mode{i}"), mode.to_string());
        }
        if p.x.cols != 0 {
            put_line(out, &format!("cols{i}"), p.x.cols.to_string());
        }
        if p.x.vmode != 0 {
            put_line(out, &format!("vmode{i}"), p.x.vmode.to_string());
        }
        let sort = if self.opts.save_mode { modes::order_text(p) } else { self.x.start_sort[i].clone() };
        if sort != modes::order_text(&Panel::default()) {
            put_line(out, &format!("sort{i}"), sort);
        }
        if let Some(e) = p.cur().filter(|e| e.name != "..") {
            put_line(out, &format!("focus{i}"), e.name.clone());
        }
    }

    /// The command lines and the visited folders.
    fn conf_history(&self, out: &mut String) {
        if self.opts.save_cmds {
            for c in self.cmd_hist.iter().rev() {
                put_line(out, "cmd", c.clone());
            }
        }
        if self.opts.hist_save {
            for (i, p) in self.panels.iter().enumerate() {
                for h in p.hist.iter().filter(|h| **h != p.dir) {
                    put_line(out, &format!("hist{i}"), h.text());
                }
            }
        }
    }

    /// The settings switches, the free settings and the window position.
    fn conf_settings(&self, out: &mut String) {
        if self.vertical {
            put_line(out, "vertical", "1".into());
        }
        // a switch set for this run alone is written as it was before
        let mut set = self.set.clone();
        for (k, (temp, kept)) in self.x.unsaved.iter().filter(|u| *u.0 != "hidden") {
            if set.on(k) == *temp {
                set.set(k, if *kept { "1" } else { "0" });
            }
        }
        for (k, v) in set.lines() {
            put_line(out, &format!("set.{k}"), v);
        }
        for (k, v) in self.set.free_lines() {
            put_line(out, &format!("free.{k}"), v.clone());
        }
        if let Some([x, y, w, h]) = self.pos {
            put_line(out, "pos", format!("{x},{y},{w},{h}"));
        }
        if self.x.maxed {
            put_line(out, "maxed", "1".into());
        }
    }

    /// The button bars that differ from the built-in ones, the hotlist, the menu starts and the connections.
    fn conf_lists(&self, out: &mut String) {
        // a bar that is not the built-in one: its number first, then its buttons
        for (k, bar) in self.bars.iter().enumerate() {
            if *bar != bars::standard(k) {
                put_line(out, "barset", k.to_string());
                for b in bar {
                    put_line(out, "btn", b.line(k));
                }
            }
        }
        for h in &self.hot {
            put_line(out, "hot", h.join("\t"));
        }
        for s in &self.starts {
            put_line(out, "start", s.join("\t"));
        }
        // Saved credentials are sealed by the connection editor.
        if startargs::SERVERS.get().is_none() {
            out.push_str(&self.servers_text());
        }
        for l in &self.x.servers_kept {
            put_line(out, "ftp", l.clone());
        }
    }

    /// The saved connections, one a line.
    pub fn servers_text(&self) -> String {
        let mut out = String::new();
        for f in &self.ftps {
            put_line(&mut out, "ftp", f.line());
        }
        out
    }

    /// The tabs of both sides; a single tab keeps its lock and title too.
    fn conf_tabs(&self, out: &mut String) {
        for (i, tabs) in self.tabs.iter().enumerate() {
            if tabs.len() > 1 {
                self.conf_tab_list(out, i, tabs);
            } else if let Some(x) = tab_extra(&self.panels[i]) {
                put_line(out, &format!("tabx{i}"), x);
            }
        }
    }

    /// The tabs of side `i` with more than one tab: each folder with its lock and title, and the open tab.
    fn conf_tab_list(&self, out: &mut String, i: usize, tabs: &[Panel]) {
        // lock and own title follow the tab they belong to
        for (k, t) in tabs.iter().enumerate() {
            let t = if k == self.tab[i] { &self.panels[i] } else { t };
            put_line(out, &format!("tab{i}"), t.dir.text());
            if let Some(far) = t.far() {
                put_line(out, &format!("tabr{i}"), far);
            }
            if let Some(x) = tab_extra(t) {
                put_line(out, &format!("tabx{i}"), x);
            }
            // the open tab's list is the panel's own, saved with it
            if self.opts.save_mode && k != self.tab[i] {
                let view = format!("{}\t{}\t{}\t{}", t.mode, t.x.cols, t.x.vmode, modes::order_text(t));
                put_line(out, &format!("tabv{i}"), view);
            }
        }
        put_line(out, &format!("tabpos{i}"), self.tab[i].to_string());
    }

    /// One saved line; anything that does not fit is left at its default.
    pub fn conf_line(&mut self, k: &str, v: &str) {
        let side = k.ends_with('1') as usize;
        match k {
            "mode0" | "mode1" | "cols0" | "cols1" | "vmode0" | "vmode1" | "vertical" | "sort0" | "sort1" | "focus0"
            | "focus1" => self.conf_view_line(k, side, v),
            "cmd" | "hist0" | "hist1" => self.conf_history_line(k, side, v),
            _ if k.starts_with("set.") => self.set.load(&k[4..], v),
            _ if k.starts_with("free.") => self.set.set_free(&k[5..], v),
            "trash" | "rmb" | "brackets" | "showbar" | "showcmd" | "showfkeys" | "sizefmt" | "editor" => {
                self.conf_old_line(k, v)
            }
            "pos" => self.pos = parse_pos(v),
            "maxed" => self.x.maxed = v == "1",
            "bar" | "barset" | "btn" => self.conf_bar_line(k, v),
            "hot" | "start" | "ftp" => self.conf_list_line(k, v),
            "tab0" | "tab1" | "tabpos0" | "tabpos1" | "tabr0" | "tabr1" | "tabx0" | "tabx1" | "tabv0" | "tabv1" => {
                self.conf_tab_line(k, side, v)
            }
            _ => {}
        }
    }

    /// The list style, columns, view mode of a panel and the vertical layout.
    fn conf_view_line(&mut self, k: &str, side: usize, v: &str) {
        match k {
            "mode0" | "mode1" => {
                if let Some(m) = v.parse::<u8>().ok().filter(|m| *m < 5) {
                    self.panels[side].mode = m;
                }
            }
            "cols0" | "cols1" => self.panels[side].x.cols = v.parse().unwrap_or(0).min(200),
            "vmode0" | "vmode1" => self.panels[side].x.vmode = v.parse().unwrap_or(0).min(200),
            "vertical" => self.vertical = v == "1",
            "sort0" | "sort1" => {
                modes::order_read(&mut self.panels[side], v);
                self.x.start_sort[side] = v.into();
            }
            "focus0" | "focus1" => self.x.start_at[side] = Some(v.into()),
            _ => {}
        }
    }

    /// The command lines and the folders visited.
    fn conf_history_line(&mut self, k: &str, side: usize, v: &str) {
        match k {
            "cmd" => {
                self.cmd_hist.insert(0, v.into());
                self.cmd_hist.truncate(mech::CMD_HISTORY);
            }
            // earlier folders stand before the one the panel shows
            "hist0" | "hist1" => {
                let p = &mut self.panels[side];
                if (Path::new(v).is_absolute() || address::is_address(v)) && p.hist.len() < 10000 {
                    p.hist.insert(p.hist.len() - 1, raw::path(v));
                    p.hist_pos = p.hist.len() - 1;
                }
            }
            _ => {}
        }
    }

    /// Lines of the earlier, small settings window.
    fn conf_old_line(&mut self, k: &str, v: &str) {
        let on = v == "1";
        match k {
            "trash" => self.set.load("kopieren.f8_entf_loescht", v),
            "rmb" => self.set.load("operation.markieren_mit_der", if on { "0" } else { "1" }),
            "brackets" => self.set.load("ansicht.zeige_eckige_klammern", v),
            "showbar" => self.set.load("layout.buttonbar", v),
            "showcmd" => self.set.load("layout.kommandozeile", v),
            "showfkeys" => self.set.load("layout.funktionstastenknoepfe", v),
            "sizefmt" => self.set.load("format.groesse_liste", if v == "2" { "3" } else { v }),
            "editor" => self.set.load("viewer.editor", v),
            _ => {}
        }
    }

    /// The button bars: the built-in one replaced by the saved ids, or the buttons of a bar.
    fn conf_bar_line(&mut self, k: &str, v: &str) {
        match k {
            "bar" => {
                let known = |id: &u8| *id == 255 || TOOLS.iter().any(|t| t.0 == *id);
                let ids: Option<Vec<u8>> =
                    v.split(',').filter(|s| !s.is_empty()).map(|s| s.parse().ok().filter(known)).collect();
                if let Some(ids) = ids {
                    self.bars[0] = bars::from_ids(&ids);
                }
            }
            "barset" => {
                if let Some(k) = v.parse::<usize>().ok().filter(|k| *k < 3) {
                    self.bars[k].clear();
                }
            }
            "btn" => {
                if let Some((k, b)) = bars::Btn::parse(v).filter(|(k, _)| self.bars[*k].len() < bars::MAX) {
                    self.bars[k].push(b);
                }
            }
            _ => {}
        }
    }

    /// The hotlist, the menu starts and the saved connections.
    fn conf_list_line(&mut self, k: &str, v: &str) {
        match k {
            "hot" => {
                let f = match v.split('\t').collect::<Vec<_>>()[..] {
                    [t, c, d] => favs::fav(t, c, d),
                    // earlier versions kept the folder alone
                    _ if Path::new(v).is_absolute() => favs::fav(&v.replace('&', "&&"), v, ""),
                    _ => return,
                };
                if self.hot.len() < favs::MAX {
                    self.hot.push(f);
                }
            }
            "start" => {
                let mut p = v.splitn(3, '\t').map(str::to_string);
                if let (Some(t), Some(c)) = (p.next(), p.next()) {
                    self.starts.push([t, c, p.next().unwrap_or_default()]);
                }
            }
            // another file holds the connections in use: these are only kept
            "ftp" if startargs::SERVERS.get().is_some() => self.x.servers_kept.push(v.into()),
            "ftp" => {
                if let Some(e) = ftpdlg::Entry::parse(v) {
                    self.ftps.push(e);
                }
            }
            _ => {}
        }
    }

    /// The tabs of a side: their folders, the open one, and the lock and title of the last tab.
    fn conf_tab_line(&mut self, k: &str, side: usize, v: &str) {
        match k {
            "tab0" | "tab1" => {
                if fsops::worth_a_try(Path::new(v)) {
                    self.tabs[side].push(Panel { dir: v.into(), hist: vec![v.into()], ..Default::default() });
                }
            }
            // the open tab stays on this computer: a start of the program connects to nothing
            "tabr0" | "tabr1" if address::is_address(v) => {
                if let Some(p) = self.tabs[side].last_mut() {
                    p.x.far = Some(v.into());
                }
            }
            "tabpos0" | "tabpos1" => self.tab[side] = v.parse().unwrap_or(0),
            "tabx0" | "tabx1" => {
                if let Some((lock, title)) = v.split_once('\t') {
                    let p = match self.tabs[side].last_mut() {
                        Some(p) => p,
                        None => &mut self.panels[side],
                    };
                    p.x.lock = lock.parse::<u8>().unwrap_or(0).min(2);
                    p.x.title = title.chars().take(100).collect();
                    p.x.base = p.dir.clone();
                }
            }
            "tabv0" | "tabv1" => {
                let Some(p) = self.tabs[side].last_mut() else { return };
                let f: Vec<&str> = v.split('\t').collect();
                let num = |n: usize| f.get(n).and_then(|t| t.parse::<usize>().ok()).unwrap_or(0);
                p.mode = num(0).min(4) as u8;
                (p.x.cols, p.x.vmode) = (num(1).min(200), num(2).min(200));
                modes::order_read(p, f.get(3).copied().unwrap_or_default());
            }
            _ => {}
        }
    }

    /// After the last saved line.
    pub fn conf_done(&mut self) {
        for i in 0..2 {
            let n = self.tabs[i].len();
            if n < 2 {
                self.tabs[i].clear();
                self.tab[i] = 0;
            } else {
                self.tab[i] = self.tab[i].min(n - 1);
                // the open tab lives in the panel, its slot only carried the saved lines
                let x = &self.tabs[i][self.tab[i]].x;
                let (lock, title) = (x.lock, x.title.clone());
                (self.panels[i].x.lock, self.panels[i].x.title) = (lock, title);
            }
            self.panels[i].x.base = self.panels[i].dir.clone();
        }
        self.opts_changed();
        self.often_load();
        self.reload();
        // the cursor goes back to where it stood when the program ended
        for i in 0..2 {
            if let Some(n) = self.x.start_at[i].take() {
                self.panels[i].resort(Some(&n));
            }
        }
    }

    /// The first frame: a window restored onto a screen that is gone moves to the middle of the screen.
    pub fn place_window(&mut self, ctx: &egui::Context) {
        self.x.scale = ctx.pixels_per_point();
        if self.x.placed {
            return;
        }
        let Some(outer) = ctx.input(|i| i.viewport().outer_rect) else { return };
        self.x.placed = true;
        if !sys::on_screen(outer.min.x, outer.min.y, ctx.pixels_per_point()) {
            if let Some(cmd) = egui::ViewportCommand::center_on_screen(ctx) {
                ctx.send_viewport_cmd(cmd);
            }
        }
    }

    pub fn save_position(&mut self, ctx: &egui::Context, de: bool) {
        let (outer, inner) = ctx.input(|i| (i.viewport().outer_rect, i.viewport().inner_rect));
        let size = inner.map_or(ctx.content_rect().size(), |r| r.size());
        // not every system tells where a window is
        let at = outer.map_or(pos2(f32::NAN, f32::NAN), |r| r.min);
        self.x.maxed = ctx.input(|i| i.viewport().maximized).unwrap_or(false);
        // of a window that fills the screen the size before stays
        if !self.x.maxed {
            self.pos = Some([at.x, at.y, size.x, size.y]);
        }
        self.save_conf();
        let text =
            tr(de, "Position und Größe des Fensters sind gespeichert.", "The window's position and size are saved.");
        self.info(tr(de, "Position speichern", "Save position"), text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A window restored to a place without a screen moves to the middle, once; one on a screen stays.
    #[test]
    fn window_of_a_missing_screen_comes_back() {
        let moves = |x: f32| {
            let mut app = App::new(Some(std::env::temp_dir().join("unused.png")));
            let ctx = egui::Context::default();
            let mut input = egui::RawInput::default();
            let me = input.viewports.entry(egui::ViewportId::ROOT).or_default();
            me.outer_rect = Some(egui::Rect::from_min_size(pos2(x, 10.0), egui::vec2(800.0, 600.0)));
            me.monitor_size = Some(egui::vec2(1920.0, 1080.0));
            let mut sent = 0;
            for _ in 0..2 {
                let mut out = ctx.run_ui(input.clone(), |ui| app.place_window(ui.ctx()));
                out.textures_delta.clear();
                let all = &out.viewport_output[&egui::ViewportId::ROOT].commands;
                sent += all.iter().filter(|c| matches!(c, egui::ViewportCommand::OuterPosition(_))).count();
            }
            sent
        };
        assert_eq!(moves(10.0), 0);
        // elsewhere the system itself places windows
        assert_eq!(moves(-90000.0), usize::from(cfg!(windows)));
    }

    #[test]
    fn saved_window_positions() {
        assert_eq!(parse_pos("10,20,1024,768"), Some([10.0, 20.0, 1024.0, 768.0]));
        assert_eq!(parse_pos("10,20,100,768"), None); // too small to use
        assert_eq!(parse_pos("10,20,1024"), None);
        assert_eq!(parse_pos("a,b,c,d"), None);
        let p = parse_pos("NaN,NaN,1024,768").unwrap();
        assert!(p[0].is_nan() && p[1].is_nan() && p[2] == 1024.0);
        assert!(parse_pos("1e9,0,1024,768").unwrap()[0].is_nan());
    }
}
