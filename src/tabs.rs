//! The folder tabs of a panel: going to another one and closing them.
use super::{fsops, tr, App, Dlg};

/// Closes the tabs of side `a` except the open one and the locked ones.
pub fn close_other_tabs(app: &mut App, a: usize) {
    let open = app.tab[a];
    let keep: Vec<bool> = (0..app.tabs[a].len()).map(|k| k == open || app.tabs[a][k].x.lock != 0).collect();
    app.tab[a] = keep[..open].iter().filter(|k| **k).count();
    let mut k = 0;
    app.tabs[a].retain(|_| {
        k += 1;
        keep[k - 1]
    });
    if app.tabs[a].len() < 2 {
        app.tabs[a].clear();
        app.tab[a] = 0;
    }
    app.save_conf();
}

impl App {
    /// Shows tab `k` of side `i`: the open tab goes back to its slot, the other one comes out.
    pub fn tab_switch(&mut self, i: usize, k: usize) {
        let cur = self.tab[i];
        if k == cur || k >= self.tabs[i].len() {
            return;
        }
        std::mem::swap(&mut self.panels[i], &mut self.tabs[i][cur]);
        std::mem::swap(&mut self.panels[i], &mut self.tabs[i][k]);
        self.tab[i] = k;
        self.x.last_tab[i] = cur;
        self.rename = None;
        // one file type filter for all tabs unless the settings keep them apart
        if !self.set.on("tabs.angezeigte_dateitypen_separa") {
            let (filter, execs) = (self.tabs[i][cur].x.filter.clone(), self.tabs[i][cur].x.execs);
            (self.panels[i].x.filter, self.panels[i].x.execs) = (filter, execs);
        }
        // a tab locked with folder changes allowed starts again in its own folder
        let back = self.set.on("tabs.zurueck_zum_gesperrten");
        let p = &mut self.panels[i];
        if back && p.x.lock == 2 && fsops::there(&p.x.base) && p.zip.is_none() && p.remote.is_none() {
            p.dir = p.x.base.clone();
        }
        // nobody looked after its rows while it was behind: a slow folder shows none until they are read
        if fsops::on_net(&p.dir) {
            p.rows_of = None;
        }
        self.read_sides(true);
        self.save_conf();
        self.open_far(i);
    }

    pub fn close_other_tabs_cmd(&mut self, a: usize, de: bool) {
        if self.tabs[a].len() < 2 {
            return;
        }
        // locked tabs stay
        let close = move |app: &mut App| close_other_tabs(app, a);
        if self.opts.tab_confirm {
            self.dlg = Dlg::Confirm {
                title: tr(de, "Ordner-Tabs", "Folder tabs").into(),
                text: tr(de, "Alle anderen Tabs schließen?", "Close all other tabs?").into(),
                yes: Some(Box::new(close)),
            };
        } else {
            close(self);
        }
    }

    pub fn close_tab(&mut self, a: usize) {
        let (n, t) = (self.tabs[a].len(), self.tab[a]);
        if n < 2 {
            return;
        }
        let to = if t + 1 < n { t + 1 } else { t - 1 };
        self.tab_switch(a, to);
        self.tabs[a].remove(t);
        if to > t {
            self.tab[a] = to - 1;
        }
        if self.tabs[a].len() < 2 {
            self.tabs[a].clear();
            self.tab[a] = 0;
        }
        self.save_conf();
    }

    pub fn step_tab(&mut self, a: usize, d: i8) {
        let n = self.tabs[a].len() as i64;
        if n > 1 {
            let k = (self.tab[a] as i64 + d as i64).rem_euclid(n) as usize;
            self.tab_switch(a, k);
        }
    }
}
