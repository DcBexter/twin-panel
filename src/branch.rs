//! The branch view: the files of all folders below one, in one list.
use super::{fsops, tr, App, Dlg, Entry, Ordering, Out, Path};
use std::collections::HashSet;

impl App {
    /// The menu command: the branch view of side `a` on or off.
    pub fn toggle_branch(&mut self, a: usize) {
        let on = !self.panels[a].branch;
        if on && (self.panels[a].tree.is_some() || self.panels[a].zip.is_none() && self.in_zip()) {
            return;
        }
        self.panels[a].branch = on;
        self.panels[a].x.branch_of.clear();
        self.panels[a].x.feed.clear();
        self.panels[a].top = 0;
        self.rename = None;
        self.reload();
    }

    /// A branch view with many files showed the first ones at once: the others are read beside the window's work.
    pub fn branch_frame(&mut self) {
        if self.busy.is_some() || self.job.is_some() || !matches!(self.dlg, Dlg::None) {
            return;
        }
        let Some(i) = (0..2).find(|i| self.panels[*i].x.cut) else { return };
        self.panels[i].x.cut = false;
        let (dir, hidden, de) = (self.panels[i].dir.clone(), self.hidden, self.de);
        self.spawn_reading(tr(de, "Zweigansicht", "Branch view"), move |stop, note| {
            let seen = |n: usize| {
                if let Ok(mut t) = note.lock() {
                    *t = format!("{n} {}", tr(de, "Dateien", "files"));
                }
                !stop.load(Ordering::Relaxed)
            };
            match fsops::list_branch(&dir, hidden, fsops::BRANCH_MOST, seen) {
                Ok(v) => Out::Then(Box::new(move |app: &mut App| app.branch_full(i, &dir, v))),
                // stopped: the first files stay
                Err(_) => Out::Msg(String::new(), String::new(), false),
            }
        });
    }

    fn branch_full(&mut self, i: usize, dir: &Path, v: Vec<Entry>) {
        let hidden = self.hidden;
        let p = &mut self.panels[i];
        if !p.branch || p.dir != dir || p.zip.is_some() || p.remote.is_some() {
            return; // the panel went on in the meantime
        }
        let marked: HashSet<String> = p.entries.iter().filter(|e| e.selected).map(|e| e.name.clone()).collect();
        if let Err(e) = p.load(hidden, None, Some((std::time::SystemTime::now(), Ok(v)))) {
            return self.error(e);
        }
        for e in &mut p.entries {
            e.selected = marked.contains(&e.name);
        }
    }
}
