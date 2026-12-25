//! What a panel lists: the names it leaves out, the quick filter that works while its text is typed, saved searches as
//! filters, and the colours that saved searches give.
use super::{
    address, cmds, conf, ctl, egui, find, fsops, mech, more, pos2, text, tools, tr, vec2, Align2, App, Arc, Cmd,
    Duration, Entry, HashMap, Instant, ListOpts, Panel, Path, PathBuf, Rect, Sense, Stroke, StrokeKind,
};
use crate::raw::At;
use std::collections::{HashSet, VecDeque};
use std::sync::{atomic::Ordering, Mutex, MutexGuard};

/// What saved searches say about the text in files. A thread of its own reads the files; who asks gets the answer
/// that is known, or none yet and a place in the queue.
#[derive(Clone, Default)]
pub struct Looks(Arc<Mutex<Seen>>);

impl PartialEq for Looks {
    fn eq(&self, o: &Looks) -> bool {
        Arc::ptr_eq(&self.0, &o.0)
    }
}

/// So many answers are remembered at most.
const KNOWN_MAX: usize = 200_000;

#[derive(Default)]
struct Seen {
    /// by the search, the file, its size and its time
    known: HashMap<u64, bool>,
    queue: VecDeque<(u64, PathBuf, Arc<find::Query>)>,
    waiting: HashSet<u64>,
    /// the search the last question was about: the next one is mostly the same
    last: Option<Arc<find::Query>>,
    /// the file that is being read, and what stops that
    now: Option<(PathBuf, tools::Stop)>,
    working: bool,
    news: bool,
}

impl Looks {
    fn seen(&self) -> MutexGuard<'_, Seen> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Whether the text in `file` is what `q` looks for.
    // ponytail: a file written again within the clock's step and with the same size keeps its old answer
    pub fn ask(&self, q: &find::Query, file: PathBuf, md: &std::fs::Metadata) -> Option<bool> {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (q.rec(""), &file, md.len(), md.modified().ok()).hash(&mut h);
        let key = h.finish();
        let mut s = self.seen();
        if let Some(v) = s.known.get(&key) {
            return Some(*v);
        }
        if s.waiting.insert(key) {
            let q = match &s.last {
                Some(l) if **l == *q => l.clone(),
                _ => Arc::new(q.clone()),
            };
            s.last = Some(q.clone());
            s.queue.push_back((key, file, q));
            if !std::mem::replace(&mut s.working, true) {
                let looks = self.clone();
                std::thread::spawn(move || looks.work());
            }
        }
        None
    }

    /// The thread: file after file, until none waits.
    fn work(&self) {
        let mut job: Option<(Arc<find::Query>, find::Job)> = None;
        loop {
            let stop = tools::Stop::default();
            let (key, file, q) = {
                let mut s = self.seen();
                let Some(next) = s.queue.pop_front() else {
                    s.working = false;
                    return;
                };
                s.now = Some((next.1.clone(), stop.clone()));
                next
            };
            if job.as_ref().is_none_or(|j| !Arc::ptr_eq(&j.0, &q)) {
                job = find::Job::new(&q, false).ok().map(|j| (q, j));
            }
            let hit = job.as_mut().is_some_and(|(_, j)| {
                j.stop = stop.clone();
                std::fs::metadata(&file).is_ok_and(|m| j.inside(&file, &m))
            });
            let mut s = self.seen();
            s.now = None;
            s.waiting.remove(&key);
            // a file whose reading was stopped has no answer
            if !stop.load(Ordering::Relaxed) {
                if s.known.len() >= KNOWN_MAX {
                    s.known.clear();
                }
                s.known.insert(key, hit);
                s.news = true;
            }
        }
    }

    /// Forgets the questions about files outside `dirs`: nobody looks at them any more.
    fn only(&self, dirs: [&Path; 2]) {
        let mut s = self.seen();
        let here = |f: &Path| dirs.iter().any(|d| f.starts_with(d));
        if let Some((_, stop)) = s.now.as_ref().filter(|n| !here(&n.0)) {
            stop.store(true, Ordering::Relaxed);
        }
        let Seen { queue, waiting, .. } = &mut *s;
        queue.retain(|q| {
            let keep = here(&q.1);
            if !keep {
                waiting.remove(&q.0);
            }
            keep
        });
    }
}

impl Panel {
    /// The list holds only files that fit the quick filter `typed`. The rows left out wait in `x.all`: nothing is read
    /// again while the person types.
    fn quick_rows(&mut self, typed: &str) {
        let mut all = self.x.all.take().unwrap_or_default();
        let keep = self.cur().map(|e| e.name.clone());
        // marks and counted sizes go back to the whole list first
        let mut now: HashMap<String, Entry> =
            std::mem::take(&mut self.entries).into_rows().into_iter().map(|e| (e.name.clone(), e)).collect();
        for e in &mut all {
            if let Some(row) = now.remove(&e.name) {
                *e = row;
            }
        }
        self.x.quick = typed.to_string();
        self.x.at = self.dir.clone();
        let rows: Vec<Entry> = {
            let show = self.x.visibility(&self.dir, self.branch);
            all.iter().filter(|e| e.name == ".." || show(e)).cloned().collect()
        };
        self.entries = rows.into();
        self.x.all = Some(all);
        self.top = 0;
        self.sort_keep(keep.as_deref());
        // the cursor's file is gone: the first one that fits
        if self.cur().is_none_or(|e| keep.as_deref() != Some(e.name.as_str())) {
            self.cursor = usize::from(self.entries.len() > 1 && self.entries[0].name == "..");
        }
        self.reveal();
    }

    /// Files that the panel's own filter leaves out go, when it is a saved search or a regular expression.
    pub fn filter_special(&mut self, v: &mut Vec<Entry>, list: &ListOpts, dir: Option<&Path>) {
        self.x.looking = false;
        if !find::special(&self.x.filter) {
            return;
        }
        // the search was deleted since: everything is shown
        let Ok(mut f) = find::Filter::with(&list.saved, &self.x.filter, false) else { return };
        let mut open = false;
        v.retain(|e| {
            // a file comes in when its text was read; where no text can be read the name, the size and the time decide
            let known = if e.is_dir { Some(true) } else { f.look(e, dir, &list.looks) };
            open |= known.is_none() && dir.is_some();
            known.unwrap_or(dir.is_none())
        });
        self.x.looking = open;
    }
}

/// Notes on each row which colour a saved search or a regular expression gives it; wildcards are looked at while drawing.
pub fn tint(v: &mut [Entry], list: &ListOpts, dir: Option<&Path>) {
    for (n, pat) in list.types.iter().enumerate().filter(|t| find::special(t.1)) {
        let Ok(mut f) = find::Filter::with(&list.saved, pat, false) else { continue };
        for e in v.iter_mut().filter(|e| e.tint.is_none() && e.name != "..") {
            if f.look(e, dir, &list.looks) == Some(true) {
                e.tint = Some(n);
            }
        }
    }
}

impl App {
    /// Once a frame: new answers about the text in files go into the lists, a few times a second at most.
    pub fn looks_frame(&mut self, ctx: &egui::Context) {
        const PAUSE: Duration = Duration::from_millis(300);
        let looks = self.panels[0].list.looks.clone();
        let (working, news) = {
            let s = looks.seen();
            (s.working, s.news)
        };
        if working {
            looks.only([&self.panels[0].dir, &self.panels[1].dir]);
            ctx.request_repaint_after(PAUSE);
        }
        let now = Instant::now();
        if !news || self.job.is_some() || self.busy.is_some() || (working && self.x.look_next.is_some_and(|t| now < t))
        {
            return;
        }
        self.x.look_next = Some(now + PAUSE);
        looks.seen().news = false;
        for i in 0..2 {
            let p = &self.panels[i];
            // reading a big tree again takes a while: once, at the end
            if super::watch::local(p) && !(p.branch && working) {
                self.reread(i, false);
                if self.panels[i].x.mode_open {
                    self.mode_auto(i);
                }
            }
        }
    }

    /// Puts the quick filter of side `i` on; an empty text shows everything again.
    pub fn quick_set(&mut self, i: usize, typed: &str) {
        if self.panels[i].x.all.is_none() {
            if !self.panels[i].x.quick.is_empty() {
                self.panels[i].x.quick.clear();
                self.reload_keep();
            }
            let p = &mut self.panels[i];
            p.x.all = Some(p.entries.to_vec());
        }
        self.panels[i].quick_rows(typed);
        self.qcache = None;
        if typed.is_empty() {
            self.panels[i].x.all = None;
        } else {
            self.x.last_quick = typed.to_string();
        }
    }

    /// Ctrl+S: what is typed now filters the list.
    pub fn quick_start(&mut self, i: usize) {
        let p = &mut self.panels[i];
        if p.tree.is_none() {
            p.find = Some(p.x.quick.clone());
            p.x.live = true;
        }
    }

    pub fn quick_end(&mut self, i: usize) {
        self.panels[i].find = None;
        self.panels[i].x.live = false;
        if !self.panels[i].x.quick.is_empty() {
            self.quick_set(i, "");
        }
    }

    /// The box over the end of the list: the quick search, or the quick filter as long as it is on. A click on it goes
    /// on with the filter, the cross ends it.
    pub fn find_box(&self, ui: &mut egui::Ui, i: usize, active: bool, list: Rect, todo: &mut Vec<Cmd>) {
        let pan = &self.panels[i];
        let typing = pan.find.as_ref().filter(|_| active);
        let filter = if typing.is_some() { pan.x.live } else { pan.x.at == pan.dir };
        let label = match typing {
            Some(f) if !pan.x.live => format!("{} {f}", tr(self.de, "Suche:", "Search:")),
            Some(f) => format!("Filter: {f}"),
            None if filter && !pan.x.quick.is_empty() => format!("Filter: {}", pan.x.quick),
            None => return,
        };
        let size = vec2(180.0f32.min(list.width() - 2.0), 20.0);
        let b = Rect::from_min_size(pos2(list.left() + 1.0, list.bottom() - 21.0), size);
        let p = ui.painter().clone();
        let edge = if typing.is_some() { more::pal().ink } else { more::pal().edge };
        p.rect(b, 0.0, more::pal().paper, Stroke::new(1.0, edge), StrokeKind::Inside);
        let ink = more::pal().ink;
        let show = |at: f32, clip: Rect, s: &str| {
            text(&p.with_clip_rect(clip), at, b.center().y - 1.0, Align2::LEFT_CENTER, s, ink);
        };
        if !filter {
            ctl(ui, b, ("find", i), Sense::hover(), egui::Role::Label, &label);
            return show(b.left() + 4.0, b.shrink(2.0), &label);
        }
        let (words, cross) = b.split_left_right_at_x(b.right() - 20.0);
        let mut push = |ui: &mut egui::Ui, r: Rect, key: &str, name: &str, x: cmds::X| {
            if ctl(ui, r, (key, i), Sense::click(), egui::Role::Button, name).clicked() {
                todo.push(Cmd::X(cmds::X::Focus(i as u8)));
                todo.push(Cmd::X(x));
            }
        };
        push(ui, words, "find", &label, cmds::X::Filter(5));
        push(ui, cross, "find_off", tr(self.de, "Filter aus", "Filter off"), cmds::X::Filter(7));
        show(words.left() + 4.0, words.shrink(2.0), &label);
        show(cross.left() + 5.0, cross, "×");
    }
}

/// The names the lists leave out: the lines of the file the settings name, else of the list kept in the settings.
pub fn ignore_lines(s: &conf::Settings) -> Vec<String> {
    let file = fsops::read_small(&address::expand(s.get("ignorier.datei").trim()))
        .filter(|_| !s.get("ignorier.datei").trim().is_empty());
    file.as_deref().unwrap_or(s.get("ignorier.liste")).lines().map(str::to_string).collect()
}

/// Ignore list: an entry with a path separator is held against the whole path, any other against the name.
pub fn ignored(list: &[String], dir: &Path, name: &str) -> bool {
    let norm = |s: &str| s.replace('\\', "/");
    list.iter().map(|l| l.trim()).filter(|l| !l.is_empty()).any(|l| {
        if l.contains(['\\', '/']) {
            mech::wild_one(&norm(l), &norm(&dir.at(name).to_string_lossy()))
        } else {
            mech::wild_one(l, name)
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ignore_list_names_and_paths() {
        let list = vec!["*.bak".to_string(), "".into(), "c:/work/secret*".into()];
        assert!(ignored(&list, Path::new("c:/x"), "a.BAK"));
        assert!(ignored(&list, Path::new("c:/work"), "Secret.txt"));
        assert!(!ignored(&list, Path::new("c:/else"), "secret.txt"));
        assert!(!ignored(&[], Path::new("c:/x"), "a.bak"));
    }
}
