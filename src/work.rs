//! Work that takes longer than a moment: in front of the panels with a window that waits, or behind them in the queue,
//! and what follows when it is done.
use super::{egui, mpsc, tools, tr, App, Arc, Busy, Dlg, Duration, Instant, Job, Mutex, Ordering, Out, PathBuf};
use std::collections::HashSet;
use std::io;

/// What follows a step of work behind the panels: the same as `PanelX` holds for the one in front.
#[derive(Default)]
pub struct Chain {
    then: Option<super::cmds::JobEnd>,
    packq: Vec<super::pack::Req>,
    gone: super::arch::Gone,
    names: Option<u8>,
    /// it does not wait for the queue, and the queue not for it
    beside: bool,
}

/// Whether this is a step of work that has its place in the queue.
pub fn queued(b: &Busy) -> bool {
    b.chain.as_ref().is_some_and(|c| !c.beside)
}

pub fn say(note: &Mutex<String>, s: impl ToString) {
    if let Ok(mut n) = note.lock() {
        *n = s.to_string();
    }
}

/// A stopped tool says nothing, a failed one shows its error.
pub fn fail(e: io::Error) -> Out {
    if e.kind() == io::ErrorKind::Interrupted {
        Out::Msg(String::new(), String::new(), true)
    } else {
        Out::Err(e.to_string())
    }
}

impl Busy {
    /// Runs `f` in a thread of its own.
    pub fn start(title: &str, f: impl FnOnce(&tools::Stop, &Mutex<String>) -> Out + Send + 'static) -> Busy {
        let (tx, rx) = mpsc::channel();
        let stop = tools::Stop::default();
        let note = Arc::new(Mutex::new(String::new()));
        let (s, n) = (stop.clone(), note.clone());
        std::thread::spawn(move || {
            let _ = tx.send(f(&s, &n));
        });
        Busy { can_background: false, reads: false, chain: None, title: title.into(), note, stop, rx }
    }

    /// Ends all this work, and gives it a moment to take away what it has not finished.
    pub fn end_all(mut works: Vec<Busy>) {
        works.retain(|b| !b.reads);
        works.iter().for_each(|b| b.stop.store(true, Ordering::Relaxed));
        let until = Instant::now() + Duration::from_secs(2);
        for b in works {
            let _ = b.rx.recv_timeout(until.saturating_duration_since(Instant::now()));
        }
    }
}

impl App {
    /// Starts a copy: in front of the panels, or in the background queue when that button was pressed.
    pub fn start(&mut self, job: Job) {
        if std::mem::take(&mut self.queue) {
            self.land = None;
            self.bg.push(job);
            self.bg_open = true;
        } else {
            self.job = Some(job);
        }
    }

    /// Runs `f` in a thread of its own; the window shows `title` and a cancel button meanwhile.
    pub fn spawn(&mut self, title: &str, f: impl FnOnce(&tools::Stop, &Mutex<String>) -> Out + Send + 'static) {
        self.busy = Some(Busy { can_background: self.x.free, ..Busy::start(title, f) });
        self.x.ftp_since = None;
    }

    /// `spawn` for work that only finds out something to show.
    pub fn spawn_reading(&mut self, title: &str, f: impl FnOnce(&tools::Stop, &Mutex<String>) -> Out + Send + 'static) {
        self.spawn(title, f);
        if let Some(b) = &mut self.busy {
            b.reads = true;
        }
    }

    /// Puts work of several steps into the queue; `f` begins it once its turn comes.
    pub fn line_up(&mut self, title: &str, what: String, f: impl FnOnce(&mut App) + 'static) {
        // an empty job waits like the others, and ends as soon as it may begin
        let chain = Chain { then: Some(Box::new(|app: &mut App, _| f(app))), ..Default::default() };
        let mut job = Job::default();
        (job.title, job.current, job.chain) = (title.into(), what, Some(chain.into()));
        self.bg.push(job);
        self.bg_open = true;
    }

    /// The work in front goes on behind the panels, with all that follows it: beside the queue, or in it at the place `at`.
    pub fn go_behind(&mut self, beside: bool, at: usize) {
        let chain = std::mem::take(&mut self.x.free).then(|| {
            let x = &mut self.x;
            let (then, packq, gone) = (x.then.take(), std::mem::take(&mut x.packq), x.arc_gone.take());
            Box::new(Chain { then, packq, gone, names: x.pack_names.take(), beside })
        });
        self.x.behind = None;
        if let Some(b) = self.busy.take() {
            self.x.checks_bg.push(Busy { chain, ..b });
        } else if let Some(mut j) = self.job.take() {
            (j.beside, j.paused, j.chain) = (beside, false, chain);
            self.bg.insert(at.min(self.bg.len()), j);
        }
        self.bg_open = true;
    }

    /// A step behind the panels is done: `f` ends it in front, where a question can come up, and the next step goes
    /// back behind them.
    // ponytail: it waits for that until nothing else is in front; a state of its own for each work would lift it
    fn step_behind(&mut self, chain: Chain, f: impl FnOnce(&mut App)) {
        let marks = self.marks();
        let x = &mut self.x;
        (x.then, x.packq, x.arc_gone, x.pack_names) = (chain.then, chain.packq, chain.gone, chain.names);
        (x.free, x.behind) = (true, Some(chain.beside));
        f(self);
        self.mark_again(&marks);
        self.back_behind();
    }

    /// Once a frame: what was answered for work behind the panels goes on there; nothing in front ends it.
    fn back_behind(&mut self) {
        let works = self.busy.is_some() || self.job.is_some();
        match self.x.behind {
            Some(beside) if works => self.go_behind(beside, 0),
            _ if !works && matches!(self.dlg, Dlg::None) && self.x.back.is_empty() => {
                (self.x.free, self.x.behind) = (false, None);
                // a question was closed instead of answered: the runs that waited for it are given up
                (self.x.packq, self.x.arc_gone) = (Vec::new(), None);
            }
            _ => {}
        }
    }

    pub fn spawn_checksum(
        &mut self,
        title: &str,
        f: impl FnOnce(&tools::Stop, &Mutex<String>) -> Out + Send + 'static,
    ) {
        self.spawn(title, f);
        if let Some(worker) = &mut self.busy {
            worker.can_background = true;
        }
    }

    fn finish_background_check(&mut self, ctx: &egui::Context) {
        if self.x.checks_bg.is_empty() || !self.idle(ctx) || !self.x.back.is_empty() {
            return;
        }
        ctx.request_repaint_after(Duration::from_millis(100));
        for i in 0..self.x.checks_bg.len() {
            // the step that runs cannot be paused; the one after it waits
            if self.bg_pause && queued(&self.x.checks_bg[i]) {
                continue;
            }
            let result = match self.x.checks_bg[i].rx.try_recv() {
                Err(mpsc::TryRecvError::Empty) => continue,
                Err(mpsc::TryRecvError::Disconnected) => Out::Err(
                    tr(self.de, "Prüfsummenauftrag unerwartet beendet.", "Checksum job ended unexpectedly.").into(),
                ),
                Ok(out) => out,
            };
            if let Some(chain) = self.x.checks_bg.remove(i).chain {
                self.step_behind(*chain, |app| app.busy_done(result));
                break;
            }
            match result {
                Out::Msg(title, text, true) => {
                    self.reload_keep();
                    if !text.is_empty() {
                        self.info(&title, text);
                    }
                }
                Out::Err(e) => {
                    self.reload_keep();
                    self.error(e);
                }
                other => self.busy_done(other),
            }
            break;
        }
    }

    pub fn work_more(&mut self, ctx: &egui::Context) {
        self.queue = false;
        if let Some(b) = &self.busy {
            match b.rx.try_recv() {
                Ok(out) => {
                    self.busy = None;
                    self.busy_done(out);
                }
                Err(mpsc::TryRecvError::Empty) => ctx.request_repaint_after(Duration::from_millis(50)),
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.busy = None;
                    self.reload();
                    let text =
                        tr(self.de, "Der Vorgang wurde unerwartet beendet.", "The operation ended unexpectedly.");
                    self.error(text);
                }
            }
        }
        self.back_behind();
        self.finish_background_check(ctx);
        self.work_bg(ctx);
    }

    /// The jobs in the background: one of the queue at a time, and those that run beside it.
    fn work_bg(&mut self, ctx: &egui::Context) {
        if self.bg.is_empty() {
            return;
        }
        // among them those that came behind the panels in this very frame
        self.conf_jobs();
        if let Some(n) = self.step_jobs(ctx) {
            self.job_done(ctx, n);
        }
    }

    /// Lets the background jobs work a little; the place of the first one that is finished.
    fn step_jobs(&mut self, ctx: &egui::Context) -> Option<usize> {
        let free = matches!(self.dlg, Dlg::None);
        let idle = self.idle(ctx) && self.x.back.is_empty();
        // a step of the queue's work that is no job, or its question, holds the others too
        let mut turn = self.x.behind != Some(false) && !self.x.checks_bg.iter().any(queued);
        for (n, j) in self.bg.iter_mut().enumerate() {
            j.paused = self.bg_pause || !(j.beside || std::mem::take(&mut turn));
            if j.ask.is_some() {
                self.bg_open = true; // the question shows in the transfers window
                continue;
            }
            // a finished copy with errors waits until its message can be shown
            if j.step(Duration::from_millis(8)) {
                let ready = [j.errors.is_empty() || free, idle][usize::from(j.chain.is_some())];
                if ready {
                    return Some(n);
                }
                ctx.request_repaint_after(Duration::from_millis(100));
            } else if !j.paused {
                // at once while there is work, a little later while it waits
                ctx.request_repaint_after(Duration::from_millis(40 * u64::from(j.slow())));
            }
        }
        None
    }

    /// Takes the finished job `n` out of the list and tells what went wrong.
    fn job_done(&mut self, ctx: &egui::Context, n: usize) {
        ctx.request_repaint();
        let mut job = self.bg.remove(n);
        self.job_sound(&job);
        if let Some(chain) = job.chain.take() {
            return self.step_behind(*chain, |app| {
                app.reload();
                app.job_end(job);
            });
        }
        self.reload_keep();
        if !job.errors.is_empty() {
            let text = self.job_report(&job.errors);
            super::admin::report(self, text, job.denied);
        }
    }

    fn busy_done(&mut self, out: Out) {
        match out {
            Out::Msg(title, text, reload) => {
                if reload {
                    self.reload();
                }
                if !text.is_empty() {
                    self.info(&title, text);
                }
            }
            Out::Err(e) => {
                self.reload();
                // the window the work was started from comes back once the message is closed
                if matches!(self.dlg, Dlg::Tool(_)) {
                    self.x.back.push(std::mem::replace(&mut self.dlg, Dlg::None));
                }
                self.error(e);
            }
            Out::Then(f) => f(self),
        }
    }

    /// Reads both panels again and keeps what was marked.
    pub fn reload_keep(&mut self) {
        let marks = self.marks();
        self.read_sides(true);
        self.mark_again(&marks);
    }

    /// The names marked in both panels, and where.
    fn marks(&self) -> [(PathBuf, HashSet<String>); 2] {
        [0, 1].map(|i| {
            let marked = self.panels[i].entries.iter().filter(|e| e.selected);
            (self.panels[i].spot(), marked.map(|e| e.name.clone()).collect())
        })
    }

    /// Up from a folder that is gone, files of the same names are others.
    fn mark_again(&mut self, marks: &[(PathBuf, HashSet<String>); 2]) {
        for (p, (_, m)) in self.panels.iter_mut().zip(marks).filter(|(p, m)| p.spot() == m.0) {
            for e in &mut p.entries {
                e.selected = m.contains(&e.name);
            }
        }
    }
}

/// What a job counted before it began, for its progress window.
pub fn job_scope(de: bool, job: &Job) -> Option<String> {
    let mb = |n: u64| format!("{:.1} MB", n as f64 / 1048576.0).replace('.', if de { "," } else { "." });
    if let Some((done, all)) = job.size {
        return Some(format!("{} {} {}", mb(done), tr(de, "von", "of"), mb(all)));
    }
    let (files, dirs, bytes) = job.found?;
    Some(format!(
        "{files} {}, {dirs} {}, {}",
        tr(de, "Datei(en)", "file(s)"),
        tr(de, "Verzeichnis(se)", "folder(s)"),
        mb(bytes)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Work in front and behind the panels ends while the window is minimized, with the steps that follow it.
    #[test]
    fn work_goes_on_in_a_minimized_window() {
        let names: Vec<String> = (0..200).map(|n| format!("in/{n}.txt")).collect();
        let files: Vec<(&str, &str)> = names.iter().map(|n| (n.as_str(), "x")).chain([("a/", "")]).collect();
        let mut r = crate::e2e::Rig::new("minimized", &files);
        let copy = |r: &crate::e2e::Rig, to: &str| Job::copy("t", vec![(r.p("in"), r.p(to))], false);
        // a thread, then a job of several runs, then what follows the job
        let (from, to, next) = (r.p("in"), r.p("a/one"), copy(&r, "a/two"));
        r.app.x.then = Some(Box::new(|app: &mut App, whole| {
            assert!(whole);
            app.start(next);
        }));
        let first = move |app: &mut App| app.start(Job::copy("t", vec![(from, to)], false));
        r.app.spawn("t", |_, _| Out::Then(Box::new(first)));
        r.app.bg.push(copy(&r, "a/three"));
        r.hidden(|app| app.busy.is_none() && app.job.is_none() && app.bg.is_empty());
        for to in ["a/one", "a/two", "a/three"] {
            assert_eq!(std::fs::read_dir(r.p(to)).unwrap().count(), 200, "{to}");
        }
        assert!(r.calm());
    }

    /// Closing the minimized window does not break off a copy: it comes back and asks.
    #[test]
    fn a_minimized_window_asks_before_it_ends_a_copy() {
        use egui::ViewportCommand as V;
        let mut r = crate::e2e::Rig::new("minimized-end", &[("in/a.txt", "x"), ("a/", "")]);
        let mut input = egui::RawInput::default();
        let me = input.viewports.entry(egui::ViewportId::ROOT).or_default();
        (me.minimized, me.events) = (Some(true), vec![egui::ViewportEvent::Close]);
        assert!(r.hidden_frame(&input).is_empty(), "nothing runs: it may close");
        let mut job = Job::copy("t", vec![(r.p("in"), r.p("a/in"))], false);
        job.paused = true;
        r.app.start(job);
        assert_eq!(r.hidden_frame(&input), [V::CancelClose, V::Minimized(false)]);
        r.settle();
        assert!(r.find(egui::Role::Button, "Weiterarbeiten", 0).is_some());
    }

    /// Work in a thread is asked about, too, wherever it runs, and takes its unfinished file away before the program
    /// ends. What only reads something for the panels holds nobody up.
    #[test]
    fn work_in_a_thread_is_asked_about_and_ends_clean() {
        let mut input = egui::RawInput::default();
        input.viewports.entry(egui::ViewportId::ROOT).or_default().events.push(egui::ViewportEvent::Close);
        let wait = |stop: &tools::Stop| {
            while !stop.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        let mut r = crate::e2e::Rig::plain("quit-read", &[]);
        r.app.spawn_reading("t", move |stop, _| {
            wait(stop);
            Out::Err(String::new())
        });
        assert!(r.hidden_frame(&input).is_empty());
        r.app.busy.take().unwrap().stop.store(true, Ordering::Relaxed);

        for place in 0..3 {
            let mut r = crate::e2e::Rig::plain("quit-work", &[("part", "x")]);
            let part = r.p("part");
            let work = move |stop: &tools::Stop, _: &Mutex<String>| {
                wait(stop);
                std::thread::sleep(Duration::from_millis(100));
                std::fs::remove_file(part).unwrap();
                fail(io::ErrorKind::Interrupted.into())
            };
            match place {
                0 => r.app.spawn("t", work),
                1 => r.app.x.checks_bg.push(Busy::start("t", work)),
                _ => r.app.ftp_beside("t", work),
            }
            assert_eq!(r.hidden_frame(&input), [egui::ViewportCommand::CancelClose], "{place}");
            r.settle();
            r.click(egui::Role::Button, "Weiterarbeiten", 0);
            assert!(!r.closed && r.has("part"), "{place}");
            r.hidden_frame(&input);
            r.settle();
            r.click(egui::Role::Button, "Beenden", 0);
            assert!(r.closed && !r.has("part"), "{place}");
        }
    }
}
