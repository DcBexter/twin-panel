//! The connection a panel shows its server through. It is used in threads only: the window never waits for a
//! server. Each panel and each tab has its own; copies of a tab share one.
use super::{ftp, ftpdlg, names, tools, tr, work, App, Arc, Busy, Dlg, Duration, Entry, Instant, Mutex, Out, Panel};
use ftp::{split_path, Ftp, Item, Login};
use std::collections::HashSet;
use std::io;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

/// After this time without a command the connection is tried before it is used: servers hang up on idle ones.
const IDLE: Duration = Duration::from_secs(30);
/// Work on the server that is done within this time shows no wait window.
const GRACE: Duration = Duration::from_millis(300);

/// One server with its login. The connection is made at the first use and again when it broke off.
pub struct Link {
    /// the server as addresses name it: "host", "host:port", "ftps://host"
    pub end: String,
    pub login: Mutex<Login>,
    conn: Mutex<Option<Ftp>>,
    used: Mutex<Instant>,
    /// disconnected, or the server could not be reached any more
    closed: AtomicBool,
}

/// A new listing for a panel: the connection, the folder it showed, the folder listed now, what is in it.
pub type Fresh = (Arc<Link>, String, String, Vec<Item>);

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

impl PartialEq for Link {
    fn eq(&self, other: &Link) -> bool {
        self.end == other.end && self.name() == other.name()
    }
}

impl std::fmt::Debug for Link {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&self.end)
    }
}

impl Link {
    pub fn to(login: Login) -> Arc<Link> {
        Arc::new(Link {
            end: login.endpoint(),
            login: Mutex::new(login),
            conn: Mutex::new(None),
            used: Mutex::new(Instant::now()),
            closed: AtomicBool::new(false),
        })
    }

    /// A second connection to the same server, for work beside this one.
    pub fn second(&self) -> Arc<Link> {
        Link::to(lock(&self.login).clone())
    }

    /// The login name.
    pub fn name(&self) -> String {
        lock(&self.login).user.clone()
    }

    /// The login name as addresses have it: "name@", nothing for an anonymous one.
    pub fn user(&self) -> String {
        match self.name() {
            u if ftpdlg::is_anonymous(&u) => String::new(),
            u => u.replace('%', "%25").replace('@', "%40").replace(':', "%3A").replace('/', "%2F") + "@",
        }
    }

    pub fn is_closed(&self) -> bool {
        self.closed.load(Relaxed)
    }

    /// Runs `f` on the connection, never on the window's thread. A connection found broken afterwards is
    /// dropped; the next use makes a new one.
    pub fn run<T>(&self, stop: &AtomicBool, f: impl FnOnce(&mut Ftp) -> io::Result<T>) -> io::Result<T> {
        let mut conn = lock(&self.conn);
        if self.is_closed() {
            return Err(io::Error::new(io::ErrorKind::NotConnected, "FTP: not connected"));
        }
        let login = lock(&self.login).clone();
        if conn.as_mut().is_some_and(|c| c.last.elapsed() > IDLE && c.pwd().is_err()) {
            *conn = None;
        }
        if conn.is_none() {
            *conn = Some(login.connect(stop).inspect_err(|_| self.closed.store(true, Relaxed))?);
        }
        let Some(c) = conn.as_mut() else { unreachable!() };
        // the settings may have changed since the last use
        c.conf = login.conf;
        let res = f(c);
        *lock(&self.used) = Instant::now();
        if res.is_err() && c.pwd().is_err() {
            *conn = None;
        }
        res
    }

    /// Hangs up in a thread of its own; work that still runs ends first.
    pub fn close(self: Arc<Self>) {
        self.closed.store(true, Relaxed);
        std::thread::spawn(move || {
            if let Some(c) = lock(&self.conn).take() {
                c.quit();
            }
        });
    }

    /// Sends the keep-alive command when it is due. Returns the time until it is due (again), None without one.
    fn keep(self: &Arc<Self>) -> Option<Duration> {
        let every = Duration::from_secs(lock(&self.login).conf.keep.as_ref()?.1.max(1));
        let mut used = lock(&self.used);
        let left = every.saturating_sub(used.elapsed());
        if !left.is_zero() {
            return Some(left);
        }
        *used = Instant::now();
        let me = self.clone();
        std::thread::spawn(move || {
            // a connection at work needs none
            let Ok(mut conn) = me.conn.try_lock() else { return };
            if conn.as_mut().is_some_and(|c| c.keep().is_err()) {
                *conn = None;
            }
        });
        Some(every)
    }
}

/// The folder `path`, or the next one above it when it is gone.
fn list_near(c: &mut Ftp, path: &str) -> io::Result<(String, Vec<Item>)> {
    let mut at = path.to_string();
    loop {
        match c.list(&at) {
            Err(e) if at != "/" && e.to_string().starts_with("550") => at = split_path(&at).0.to_string(),
            r => return r.map(|v| (at, v)),
        }
    }
}

/// Lists the folder of a panel again after work on its server, also when that was stopped.
pub fn listed(shown: Option<(Arc<Link>, String)>) -> Option<Fresh> {
    let (link, path) = shown?;
    let got = link.run(&AtomicBool::new(false), |c| {
        c.forget();
        list_near(c, &path)
    });
    got.ok().map(|(at, items)| (link, path, at, items))
}

/// The rights as a Unix listing shows them, e.g. "drwxr-xr-x"; empty when the server gave none.
pub fn rights(it: &Item) -> String {
    let kind = match (&it.link, it.is_dir) {
        (Some(_), _) => 'l',
        (None, true) => 'd',
        _ => '-',
    };
    it.mode.map_or(String::new(), |m| format!("{kind}{}", rwx(m)))
}

/// Nine letters for an octal mode, e.g. 0o644 -> "rw-r--r--".
pub fn rwx(mode: u32) -> String {
    (0..9).map(|i| if mode & (1 << (8 - i)) != 0 { ['r', 'w', 'x'][i % 3] } else { '-' }).collect()
}

/// A listing as rows of a panel; names this computer cannot use are left out.
pub fn entries(items: &[Item]) -> Vec<Entry> {
    let rows = items.iter().filter(|it| names::ok_name(&it.name)).enumerate();
    rows.map(|(n, it)| Entry {
        size: if it.is_dir { 0 } else { it.size },
        name: it.name.clone(),
        is_dir: it.is_dir,
        mtime: it.mtime,
        date: it.date.clone(),
        attr: rights(it),
        order: n,
        ..Default::default()
    })
    .collect()
}

impl Panel {
    /// The connection and the folder while the panel shows a server.
    pub fn server(&self) -> Option<(Arc<Link>, String)> {
        Some((self.link.clone()?, self.remote.as_ref()?.1.clone()))
    }

    /// What is marked (or under the cursor) as the server listed it.
    pub fn picked(&self) -> Vec<Item> {
        let names: HashSet<String> = self.targets().into_iter().collect();
        self.listed.iter().filter(|i| names.contains(&i.name)).cloned().collect()
    }

    /// What is marked, as the server listed it.
    pub fn marked_far(&self) -> impl Iterator<Item = Item> + '_ {
        let on: HashSet<&str> = self.entries.iter().filter(|e| e.selected).map(|e| e.name.as_str()).collect();
        self.listed.iter().filter(move |i| on.contains(i.name.as_str())).cloned()
    }

    /// Lets go of the server; the panel shows its folder of this computer again.
    fn leave(&mut self) {
        (self.link, self.remote) = (None, None);
        self.listed = Default::default();
    }
}

impl App {
    fn all_panels(&mut self) -> impl Iterator<Item = &mut Panel> {
        self.panels.iter_mut().chain(self.tabs.iter_mut().flatten())
    }

    /// Every open connection, each one once.
    pub fn links(&self) -> Vec<Arc<Link>> {
        let mut v: Vec<Arc<Link>> = Vec::new();
        for l in self.panels.iter().chain(self.tabs.iter().flatten()).filter_map(|p| p.link.as_ref()) {
            if !v.iter().any(|x| Arc::ptr_eq(x, l)) {
                v.push(l.clone());
            }
        }
        v
    }

    /// The connection commands mean: the one the active panel shows, else the other panel's, else any open one.
    pub fn link(&self) -> Option<Arc<Link>> {
        let (a, o) = (&self.panels[self.active], &self.panels[1 - self.active]);
        let shown = [a, o].into_iter().find_map(|p| p.server().map(|s| s.0));
        shown.or_else(|| [a, o].into_iter().find_map(|p| p.link.clone())).or_else(|| self.links().pop())
    }

    /// The open connection to the server `end` (as addresses name it), the other panel's first.
    pub fn link_to(&self, end: &str) -> Option<Arc<Link>> {
        let other = self.panels[1 - self.active].link.clone();
        other.into_iter().chain(self.links()).find(|l| l.end.eq_ignore_ascii_case(end))
    }

    /// `f` changes the settings of every open connection.
    pub fn each_conf(&self, f: impl Fn(&mut ftp::Conf)) {
        for l in self.links() {
            f(&mut lock(&l.login).conf);
        }
    }

    pub fn ftp_none(&mut self) {
        self.info("FTP", tr(self.de, "Keine Verbindung.", "Not connected."));
    }

    /// `spawn` for work on a server: a wait window only comes up when it takes a moment.
    pub fn ftp_spawn(&mut self, title: &str, f: impl FnOnce(&tools::Stop, &Mutex<String>) -> Out + Send + 'static) {
        self.spawn(title, f);
        self.x.ftp_since = Some(Instant::now());
    }

    /// The same for work that only finds out something to show.
    pub fn ftp_spawn_reading(
        &mut self,
        title: &str,
        f: impl FnOnce(&tools::Stop, &Mutex<String>) -> Out + Send + 'static,
    ) {
        self.spawn_reading(title, f);
        self.x.ftp_since = Some(Instant::now());
    }

    /// The work that runs is one on a server that has only just begun.
    pub fn ftp_brief(&self) -> bool {
        self.x.ftp_since.is_some_and(|t| t.elapsed() < GRACE)
    }

    /// Shows the folder `path` of a server in panel `i`, once the server has listed it.
    pub fn ftp_show(&mut self, i: usize, link: Arc<Link>, path: &str, focus: Option<String>) {
        let (l, p) = (link.clone(), path.to_string());
        self.ftp_spawn_reading(&format!("FTP: {path}"), move |stop, _| match l.run(stop, |c| c.list(&p)) {
            Ok(items) => Out::Then(Box::new(move |app| app.ftp_shown(i, link, p, items, focus.as_deref()))),
            Err(e) if stop.load(Relaxed) => work::fail(io::Error::new(io::ErrorKind::Interrupted, e)),
            Err(e) => Out::Err(format!("{p}\n{e}")),
        });
    }

    /// The listing of a folder arrived: panel `i` shows it.
    pub fn ftp_shown(&mut self, i: usize, link: Arc<Link>, path: String, items: Vec<Item>, focus: Option<&str>) {
        // the connection the panel had before ends when nothing else uses it
        if let Some(old) = self.panels[i].link.clone().filter(|l| !Arc::ptr_eq(l, &link)) {
            self.panels[i].leave();
            if !self.links().iter().any(|l| Arc::ptr_eq(l, &old)) {
                old.close();
            }
        }
        let p = &mut self.panels[i];
        (p.tree, p.listed) = (None, Arc::new(items));
        let end = link.end.clone();
        p.link = Some(link);
        let dir = p.dir.clone();
        self.goto_to(i, dir, None, Some((end, path)), focus);
    }

    /// Does `work` in a thread, lists the server folders of both panels again, then runs `then`.
    pub fn ftp_work(
        &mut self,
        title: &str,
        work: impl FnOnce(&tools::Stop, &Mutex<String>) -> io::Result<()> + Send + 'static,
        then: impl FnOnce(&mut App) + Send + 'static,
    ) {
        let shown = [0, 1].map(|i| self.panels[i].server());
        self.ftp_spawn(title, move |stop, note| {
            let res = work(stop, note);
            let fresh = shown.map(listed);
            let stopped = stop.load(Relaxed);
            Out::Then(Box::new(move |app| {
                app.ftp_fresh(fresh);
                match res {
                    Err(e) if !stopped => app.error(e),
                    Err(_) => {}
                    Ok(()) => then(app),
                }
            }))
        });
    }

    /// Puts new listings into the panels that still show those folders.
    pub fn ftp_fresh(&mut self, fresh: [Option<Fresh>; 2]) {
        for (p, f) in self.panels.iter_mut().zip(fresh) {
            let Some((link, path, at, items)) = f else { continue };
            if p.server().is_some_and(|(l, now)| Arc::ptr_eq(&l, &link) && now == path) {
                p.remote = Some((link.end.clone(), at));
                p.listed = Arc::new(items);
            }
        }
        self.reload();
    }

    /// Reads the server folders of both panels again, and the local ones with them.
    pub fn ftp_reread(&mut self) {
        if self.panels.iter().any(|p| p.server().is_some()) {
            self.ftp_work("FTP", |_, _| Ok(()), |_| {});
            self.busy.iter_mut().for_each(|b| b.reads = true);
        } else {
            self.reload();
        }
    }

    /// Ends the connection `link`: all panels and tabs that use it go back to this computer.
    pub fn ftp_close(&mut self, link: &Arc<Link>) {
        for p in self.all_panels().filter(|p| p.link.as_ref().is_some_and(|l| Arc::ptr_eq(l, link))) {
            p.leave();
        }
        link.clone().close();
        self.reload();
    }

    /// Work beside the window's own, over a second connection; the transfers window shows it.
    pub fn ftp_beside(&mut self, title: &str, f: impl FnOnce(&tools::Stop, &Mutex<String>) -> Out + Send + 'static) {
        self.x.ftp_bg.push(Busy::start(title, f));
        self.bg_open = true;
    }

    /// Work for which nobody has to wait: beside the window's own when the page "FTP" says so.
    pub fn ftp_run(&mut self, title: &str, f: impl FnOnce(&tools::Stop, &Mutex<String>) -> Out + Send + 'static) {
        match self.set.on("ftp.alle_transfers_im") {
            true => self.ftp_beside(title, f),
            false => self.ftp_spawn(title, f),
        }
    }

    /// Once a frame: connections that ended leave their panels, idle ones get their keep-alive command.
    pub fn ftp_links(&mut self, ctx: &super::egui::Context) {
        for l in self.links() {
            if let Some(left) = l.keep() {
                ctx.request_repaint_after(left.max(Duration::from_millis(50)));
            }
            // work that still runs reports its own error first
            if l.is_closed() && self.busy.is_none() {
                self.ftp_close(&l);
                if matches!(self.dlg, Dlg::None) {
                    let text = tr(
                        self.de,
                        "Die Verbindung zum Server ist abgebrochen.",
                        "The connection to the server broke off.",
                    );
                    self.error(text);
                }
            }
        }
    }
}
