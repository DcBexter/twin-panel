//! The search on a server: by name, size and time from what the server lists; for a text each file that fits so far is
//! copied to a folder of its own on this computer, read there, and taken away again.
use super::{extra, fs, io, mech, place, tr, viewer, App, Arc, Dlg, Hit, Job, Ordering, Place, Walk};
use crate::ftp::Item;
use crate::ftpcopy::DEPTH;
use crate::ftplink::Link;
use extra::rjoin;

/// A file or folder of a server: the connection, the folder it is in, what the server says about it.
pub type Spot = (Arc<Link>, String, Item);

/// The address of a server is meant, not a path of this computer.
pub fn is_address(s: &str) -> bool {
    let s = s.trim().to_lowercase();
    s.starts_with("ftp://") || s.starts_with("ftps://")
}

pub fn hit(link: &Arc<Link>, dir: &str, it: Item) -> Hit {
    let path = Place::Ftp(link.clone(), dir.into()).text(&it.name).into();
    Hit { path, is_dir: it.is_dir, arch: None, far: Some((link.clone(), dir.into(), it)) }
}

/// The folder a typed address names, on a server that is connected.
pub fn root(app: &App, s: &str) -> Option<Hit> {
    let Some(Place::Ftp(link, path)) = is_address(s).then(|| Place::parse(app, s))? else { return None };
    let (dir, name) = crate::ftp::split_path(&path);
    Some(hit(&link, dir, Item { name: name.into(), is_dir: true, ..Default::default() }))
}

/// F3: the file is fetched and shown; the search window waits behind it.
pub fn view(app: &mut App, (link, dir, it): Spot) {
    if it.is_dir {
        return;
    }
    let title = format!("FTP: {}", rjoin(&dir, &it.name));
    let fetch = move |desk: &mut place::Desk| Place::Ftp(link, dir).head(&it.name, desk);
    app.at_desk(&title, fetch, |app, got| match got.map(|src| viewer::Viewer::open(&app.set, vec![src], 0)) {
        Ok(Ok(v)) => {
            app.over_tool(Dlg::None);
            app.view_show(v);
        }
        Ok(Err(e)) => app.show_job_errors(&[e.to_string()], vec![]),
        Err(e) => app.show_job_errors(&[e.to_string()], vec![]),
    });
}

/// The question before finds on a server go to the panel.
pub fn feed_text(app: &App, files: usize, bytes: u64) -> String {
    let size = mech::thousands(bytes, &app.opts.fmt);
    if app.de {
        format!(
            "{files} Datei(en) mit {size} Bytes liegen auf einem Server. Ins Dateifenster kommen Kopien davon, die mit \
             dem Programmende verschwinden: Was dort geändert oder gelöscht wird, bleibt auf dem Server, wie es ist.\n\n\
             Herunterladen?"
        )
    } else {
        format!(
            "{files} file(s) with {size} bytes are on a server. The panel gets copies of them, which go when the program \
             ends: what is changed or deleted there stays as it is on the server.\n\nDownload?"
        )
    }
}

impl Job {
    /// Err = this search asks for something a server does not tell. Said before it runs, not shown as "nothing found".
    pub fn far_ok(&self, de: bool) -> Result<(), String> {
        if self.plain() && !self.q.dup && !self.q.archives {
            return Ok(());
        }
        Err(tr(
            de,
            "Auf einem Server geht die Suche nach Name, Größe, Datum und Text. Attribute, Angaben der Plugins, doppelte Dateien und die Suche in Archiven bitte ausschalten.",
            "On a server the search goes by name, size, date and text. Please switch off attributes, details of the plugins, files that exist twice and the search in archives.",
        )
        .into())
    }
}

impl Walk {
    /// A root of the search on a server: asked itself (`flat`, or a file), else what is below it.
    pub fn on_server(&mut self, (link, dir, it): Spot, flat: bool) {
        if flat || !it.is_dir {
            return self.asked(&link, &dir, it);
        }
        let limit = usize::try_from(self.job.q.depth).unwrap_or(DEPTH).min(DEPTH);
        let mut stack = vec![(rjoin(&dir, &it.name), 0)];
        while let Some((dir, level)) = stack.pop() {
            *self.sh.at.lock().unwrap() = dir.clone();
            let got = link.run(&self.sh.stop, |c| c.list(&dir));
            // a connection that broke off gives no more answers
            if self.stopped() || (got.is_err() && link.is_closed()) {
                return self.missed(got.is_err() && !self.stopped());
            }
            self.missed(got.is_err());
            let subs = self.listed(&link, &dir, got.unwrap_or_default());
            match level < limit {
                true => stack.extend(subs.into_iter().rev().map(|d| (d, level + 1))),
                false => self.missed(level == DEPTH && !subs.is_empty()),
            }
        }
    }

    /// Looks at what a folder of a server has; returns the folders in it.
    fn listed(&mut self, link: &Arc<Link>, dir: &str, items: Vec<Item>) -> Vec<String> {
        let mut subs = Vec::new();
        for it in items {
            // the panel does not show such a name either; what is below it is not searched
            if !extra::ok_name(&it.name) {
                self.missed(true);
                continue;
            }
            // a link is not followed: it may lead back up
            if it.is_dir && it.link.is_none() {
                subs.push(rjoin(dir, &it.name));
            }
            self.asked(link, dir, it);
        }
        subs
    }

    fn missed(&self, yes: bool) {
        self.sh.failed.fetch_add(yes as usize, Ordering::Relaxed);
    }

    /// The question for one file or folder of a server.
    fn asked(&mut self, link: &Arc<Link>, dir: &str, it: Item) {
        if self.stopped() || !self.job.light(&it.name, it.is_dir, it.size, it.mtime) {
            return;
        }
        if self.job.has_text() {
            let has = self.far_text(link, dir, &it);
            if self.stopped() {
                return;
            }
            self.missed(has.is_err());
            if has.ok() != Some(!self.job.q.not) {
                return;
            }
        }
        let size = it.size;
        self.hit(hit(link, dir, it), size);
    }

    /// Whether the file has the text of the search in it.
    // ponytail: whole files, one after the other; only the first part of big ones once somebody searches videos
    fn far_text(&mut self, link: &Link, dir: &str, it: &Item) -> io::Result<bool> {
        let tmp = crate::ftptemp::private_dir("twin-panel-", None)?;
        let to = tmp.path().join(&it.name);
        let mut flow = self.kit.clone().flow(&self.sh.stop, &self.sh.at);
        flow.begin(it.size);
        flow.down_file(link, &rjoin(dir, &it.name), it.clone(), to.clone())?;
        let md = fs::metadata(&to)?;
        Ok(self.job.text_in(&to, &md))
    }
}
