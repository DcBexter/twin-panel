//! The page "Aktualisieren": the panels are read again when the program comes to the
//! front and when their folders change on the disk.
use super::{egui, fsops, mpsc, App, Duration, Entry, Instant, Panel, Path, PathBuf};
use std::collections::HashSet;

/// ponytail: the folders are looked at again and again instead of the system reporting changes;
/// the system's change notices are the upgrade when a second is too slow or costs too much
pub const POLL: Duration = Duration::from_millis(if cfg!(test) { 30 } else { 1000 });

/// A folder, whether sizes, times and attributes were looked at, and the picture of it.
type Seen = (PathBuf, bool, u64);
/// How long a look at both folders took, and what it found.
type Scan = (Duration, [Option<Seen>; 2]);

#[derive(Default)]
pub struct Watch {
    /// whether the window was in front in the last frame; nothing before the first one
    front: Option<bool>,
    seen: [Option<Seen>; 2],
    rx: Option<mpsc::Receiver<Scan>>,
    next: Option<Instant>,
}

impl Watch {
    /// Both sides have a picture taken with or without sizes.
    #[cfg(test)]
    pub fn ready(&self, deep: bool) -> bool {
        self.seen.iter().all(|s| s.as_ref().is_some_and(|s| s.1 == deep))
    }
}

/// A panel that is read from the disk itself: not a server, an archive or the folder tree.
fn local(p: &Panel) -> bool {
    p.remote.is_none() && p.zip.is_none() && p.tree.is_none()
}

/// Whether a list of drives names where this folder is: letters, a "\" for network paths, a "*" for everything.
/// ponytail: where drives have no letters only the "*" says anything
pub fn listed(spec: &str, dir: &Path) -> bool {
    let s = dir.to_string_lossy();
    if s.starts_with("\\\\") && !s.starts_with("\\\\?\\") {
        return spec.contains(['\\', '*']);
    }
    let m = fsops::letters(spec);
    m == u32::MAX || fsops::letter(dir).is_some_and(|l| m >> l & 1 == 1)
}

/// A number that changes when names come or go; with `deep` also when a size, time or attribute changes.
fn picture(dir: &Path, deep: bool) -> u64 {
    use std::hash::{Hash, Hasher};
    let Ok(rd) = std::fs::read_dir(dir) else {
        return 0;
    };
    rd.flatten().fold(1, |sum: u64, e| {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        e.file_name().hash(&mut h);
        if deep {
            if let Ok(m) = e.metadata() {
                (m.len(), m.modified().ok(), m.permissions().readonly()).hash(&mut h);
                #[cfg(windows)]
                std::os::windows::fs::MetadataExt::file_attributes(&m).hash(&mut h);
            }
        }
        sum.wrapping_add(h.finish())
    })
}

impl App {
    /// Reads one side again; marks and cursor stay. The watcher can put new names below the others
    /// and leaves the counts of the status line and the free room of the head alone unless told otherwise.
    fn reread(&mut self, i: usize, watcher: bool) {
        let on = |k: &str| self.set.on(k);
        let (at_end, foot, head) = (
            on("refresh.neue_dateien_am"),
            on("refresh.fusszeile_anpassen_totale"),
            on("refresh.kopfzeile_anpassen_freier"),
        );
        let hidden = self.hidden;
        let p = &mut self.panels[i];
        if watcher && p.branch && p.entries.len() >= fsops::BRANCH_FIRST {
            return; // reading a big tree again takes a while: only on request
        }
        let names = |p: &Panel, marked: bool| -> HashSet<String> {
            p.entries.iter().filter(|e| e.selected || !marked).map(|e| e.name.clone()).collect()
        };
        let marked = names(p, true);
        let old = (watcher && at_end).then(|| names(p, false));
        let totals = (watcher && !foot).then(|| p.x.totals.unwrap_or_else(|| p.entries.counts().0));
        let vol = p.vol.clone();
        if p.load(hidden, None, None).is_err() {
            // the folder is gone: the usual way up
            return self.reload();
        }
        if !marked.is_empty() {
            for e in &mut p.entries {
                e.selected = marked.contains(&e.name);
            }
        }
        if watcher {
            if let Some(old) = old {
                let keep = p.cur().map(|e| e.name.clone());
                let (mut known, new): (Vec<Entry>, Vec<Entry>) =
                    std::mem::take(&mut p.entries).into_rows().into_iter().partition(|e| old.contains(&e.name));
                known.extend(new);
                p.entries = known.into();
                p.cursor = keep.and_then(|k| p.entries.iter().position(|e| e.name == k)).unwrap_or(p.cursor);
            }
            p.x.totals = totals;
            if !head {
                p.vol = vol;
            }
        }
        self.qcache = None;
    }

    /// Once a frame. `focused`: the window is in front.
    /// Servers, archives and the folder tree are left alone: they are read again on request only.
    pub fn watch_frame(&mut self, ctx: &egui::Context, focused: bool) {
        let working = self.job.is_some() || self.busy.is_some();
        if focused && self.x.watch.front == Some(false) && !working {
            self.reread_on_focus();
        }
        self.x.watch.front = Some(focused);
        if self.x.watch_off || !self.set.on("refresh.refresh_beim_erzeugen") {
            self.x.watch.seen = Default::default();
            return;
        }
        ctx.request_repaint_after(POLL);
        if working || (!focused && self.set.on("refresh.im_hintergrund_nicht")) {
            return;
        }
        match self.x.watch.rx.as_ref().map(|rx| rx.try_recv()) {
            Some(Ok((took, found))) => {
                // a folder that is slow to read is looked at less often: at most a twentieth of the time goes into it
                self.x.watch.next = self.x.watch.next.max(Some(Instant::now() + took * 20));
                self.x.watch.rx = None;
                self.take_found(found);
            }
            Some(Err(mpsc::TryRecvError::Disconnected)) => self.x.watch.rx = None,
            _ => {}
        }
        if self.x.watch.rx.is_none() && self.x.watch.next.is_none_or(|t| Instant::now() >= t) {
            self.start_scan();
        }
    }

    /// The panels that are watched and local are read again when the window comes to the front.
    fn reread_on_focus(&mut self) {
        for i in 0..2 {
            if local(&self.panels[i]) && !listed(self.set.get("refresh.nicht_lesen"), &self.panels[i].dir) {
                self.reread(i, false);
            }
        }
        self.x.watch.seen = Default::default();
    }

    /// The pictures a scan found: a folder whose picture changed is read again.
    fn take_found(&mut self, found: [Option<Seen>; 2]) {
        for (i, f) in found.into_iter().enumerate() {
            let p = &self.panels[i];
            let Some(f) = f.filter(|f| local(p) && p.dir == f.0) else {
                self.x.watch.seen[i] = None;
                continue;
            };
            let changed = self.x.watch.seen[i].as_ref().is_some_and(|s| s.0 == f.0 && s.1 == f.1 && s.2 != f.2);
            self.x.watch.seen[i] = Some(f);
            if changed {
                self.reread(i, true);
            }
        }
    }

    /// Starts a scan of the watched folders in a thread of its own, and sets the next time to look.
    fn start_scan(&mut self) {
        let (deep, skip) = (self.set.on("refresh.auch_bei_aenderungen"), self.set.get("refresh.nicht_auto"));
        let dirs =
            [0, 1].map(|i| Some(&self.panels[i]).filter(|p| local(p) && !listed(skip, &p.dir)).map(|p| p.dir.clone()));
        // a side that is not watched has no picture
        for (seen, _) in self.x.watch.seen.iter_mut().zip(&dirs).filter(|(_, d)| d.is_none()) {
            *seen = None;
        }
        if dirs.iter().any(Option::is_some) {
            let (tx, rx) = mpsc::channel();
            std::thread::spawn(move || {
                let start = Instant::now();
                let [a, b] = dirs;
                let same = a == b;
                let scan = |dir: PathBuf| {
                    let hash = picture(&dir, deep);
                    (dir, deep, hash)
                };
                let left = a.map(scan);
                let right = if same { left.clone() } else { b.map(scan) };
                let _ = tx.send((start.elapsed(), [left, right]));
            });
            self.x.watch.rx = Some(rx);
        }
        self.x.watch.next = Some(Instant::now() + POLL);
    }
}
