//! The sizes of the folders in a list, counted by themselves when the settings ask for that.
use super::{egui, fastsearch, fsops, mpsc, App, Arc, Entry, HashMap, Ordering, Panel, Path, PathBuf};
use crate::raw::At;
use std::sync::atomic::AtomicBool;

/// One side's folders being counted in the background.
pub struct Sizes {
    dir: PathBuf,
    rx: mpsc::Receiver<(String, u64)>,
    stop: Arc<AtomicBool>,
    got: HashMap<String, u64>,
    /// names sent for counting
    asked: usize,
}

impl Sizes {
    /// Begins to count the folders `names` of `dir` in a thread of its own; see `count_names`.
    fn count(dir: PathBuf, names: Vec<String>, es: Option<PathBuf>, own: bool, ctx: egui::Context) -> Sizes {
        let (tx, rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let sizes = Sizes { dir: dir.clone(), rx, stop: stop.clone(), got: HashMap::new(), asked: names.len() };
        std::thread::spawn(move || count_names(&dir, names, es.as_deref(), &stop, own, &tx, &ctx));
        sizes
    }

    /// The panel shows another folder, or one of its folders was not counted although the count is over.
    fn outdated(&self, pan: &Panel) -> bool {
        let new = |e: &Entry| e.is_dir && e.name != ".." && !self.got.contains_key(&e.name);
        self.dir != pan.dir || self.got.len() == self.asked && pan.entries.iter().any(new)
    }
}

impl Drop for Sizes {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// Like `fsops::count`, but gives up when told to.
fn count_until(dir: &Path, stop: &AtomicBool) -> Option<u64> {
    let (mut sum, mut todo) = (0, vec![dir.to_path_buf()]);
    while let Some(d) = todo.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            if stop.load(Ordering::Relaxed) {
                return None;
            }
            match e.file_type() {
                Ok(t) if t.is_dir() => todo.push(e.path()),
                Ok(t) if t.is_file() => sum += e.metadata().map_or(0, |m| m.len()),
                _ => {}
            }
        }
    }
    Some(sum)
}

/// Counts the folders `names` of `dir` one by one and sends each size; the search program's size first,
/// else counted here when `own` is set. Stops when asked or when nobody listens any more.
fn count_names(
    dir: &Path,
    names: Vec<String>,
    es: Option<&Path>,
    halt: &AtomicBool,
    own: bool,
    tx: &mpsc::Sender<(String, u64)>,
    ctx: &egui::Context,
) {
    for n in names {
        let p = dir.at(&n);
        let size = match es.and_then(|e| fastsearch::es_size(e, &p)) {
            Some(s) => s,
            // what the search program does not know is counted here, unless only it was asked for
            None if own => match count_until(&p, halt) {
                Some(s) => s,
                None => return,
            },
            None => continue,
        };
        if halt.load(Ordering::Relaxed) || tx.send((n, size)).is_err() {
            return;
        }
        ctx.request_repaint();
    }
}

impl App {
    /// Once a frame: the folders of both sides get their sizes when the settings ask for that.
    /// ponytail: a size stays as counted until the folder is left or a file operation ends; a list sorted by size is not sorted again
    pub fn sizes_frame(&mut self, ctx: &egui::Context) {
        let mode = self.set.num("operation.platz_auto", 0, 3);
        if mode == 0 || self.job.is_some() {
            self.x.sizes = Default::default();
            return;
        }
        let es = if mode == 3 || self.set.on("operation.everything") {
            self.x.es.get_or_insert_with(fastsearch::es_exe).clone()
        } else {
            None
        };
        for i in 0..2 {
            self.size_side(ctx, i, mode, &es);
        }
    }

    /// One side of the sizes: counts its folders again when they changed, and takes in what the count found.
    fn size_side(&mut self, ctx: &egui::Context, i: usize, mode: usize, es: &Option<PathBuf>) {
        let pan = &mut self.panels[i];
        let plain = pan.remote.is_none() && pan.zip.is_none() && pan.tree.is_none() && !pan.branch;
        if !plain || (mode == 3 && es.is_none()) {
            self.x.sizes[i] = None;
            return;
        }
        if self.x.sizes[i].as_ref().is_none_or(|s| s.outdated(pan)) {
            self.x.sizes[i] = None;
            if mode == 1 && fsops::on_net(&pan.dir) {
                return;
            }
            let dirs = pan.entries.iter().filter(|e| e.is_dir && e.name != "..");
            let names: Vec<String> = dirs.map(|e| e.name.clone()).collect();
            self.x.sizes[i] = Some(Sizes::count(pan.dir.clone(), names, es.clone(), mode != 3, ctx.clone()));
        }
        let Some(s) = &mut self.x.sizes[i] else { return };
        s.got.extend(s.rx.try_iter());
        for e in pan.entries.iter_mut().filter(|e| e.is_dir && !e.sized) {
            if let Some(n) = s.got.get(&e.name) {
                (e.size, e.sized) = (*n, true);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_count_stops_when_told_to() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir(d.path().join("sub")).unwrap();
        std::fs::write(d.path().join("sub/all.txt"), "x").unwrap();
        let stop = AtomicBool::new(false);
        assert_eq!(count_until(d.path(), &stop), Some(1));
        stop.store(true, Ordering::Relaxed);
        assert_eq!(count_until(d.path(), &stop), None);
    }
}
