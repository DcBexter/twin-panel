//! The list behind the history button: the folders visited, and the often used ones, which are kept in a file.
use super::{address, conf, egui, fsops, icon_at, mech, more, tr, vec2, App, Path, PathBuf};
use crate::conf::Win;
use crate::raw::{self, Raw};

/// The folder of the settings; the tests never touch the person's own.
pub fn own_folder() -> Option<PathBuf> {
    #[cfg(test)]
    {
        // each test has its own, which goes with the test's thread
        thread_local!(static OWN: tempfile::TempDir = tempfile::Builder::new().prefix("twin-panel-test-data-").tempdir().unwrap());
        Some(OWN.with(|d| d.path().to_path_buf()))
    }
    #[cfg(not(test))]
    super::conf_path()?.parent().map(Path::to_path_buf)
}

/// Where the often used folders are kept; none when the settings turn that off.
pub fn often_file(set: &conf::Settings) -> Option<PathBuf> {
    let v = set.get("verlauf.oft_ort").trim();
    // the words of the list, also those of earlier versions; anything else is a folder
    let beside = ["Neben ", "Gleicher Ordner", "Standard", "Vorgabe", "Benutzerdefiniert"];
    let dir = if v == "Aus" || v.starts_with("Deaktiviert") {
        return None;
    } else if v.is_empty() || beside.iter().any(|b| v.starts_with(b)) {
        own_folder()?
    } else {
        PathBuf::from(address::expand(v))
    };
    Some(dir.join("twin-panel.often"))
}

pub fn often_read(file: &Path) -> Vec<(PathBuf, u32)> {
    let text = fsops::read_small(&file.to_string_lossy()).unwrap_or_default();
    let row = |l: &str| l.split_once('\t').and_then(|(n, p)| Some((raw::path(p), n.parse().ok()?)));
    text.lines().filter_map(row).filter(|r: &(PathBuf, u32)| r.0.is_absolute()).take(10000).collect()
}

pub fn often_write(file: &Path, often: &[(PathBuf, u32)]) -> std::io::Result<()> {
    std::fs::create_dir_all(file.parent().unwrap_or(Path::new(".")))?;
    let lines: Vec<String> = often.iter().map(|o| format!("{}\t{}", o.1, o.0.text())).collect();
    std::fs::write(file, lines.join("\n"))
}

/// One more visit of `dir`; of more than `max` folders the least visited ones go.
pub fn often_count(often: &mut Vec<(PathBuf, u32)>, dir: &Path, max: usize) {
    match often.iter_mut().find(|o| o.0 == dir) {
        Some(o) => o.1 = o.1.saturating_add(1),
        None => often.push((dir.to_path_buf(), 1)),
    }
    if often.len() > max.max(1) {
        // the new one stays even among many: it is the last of its count
        let at = often.iter().enumerate().rev().skip(1).min_by_key(|o| o.1 .1).map_or(0, |o| o.0);
        often.remove(at);
    }
}

/// `s` in at most `max` characters, the middle left out.
pub fn shorten(s: &str, max: usize) -> String {
    let n = s.chars().count();
    if n <= max.max(8) {
        return s.to_string();
    }
    let keep = max.max(8) - 1;
    let (head, tail) = (keep / 2, keep - keep / 2);
    s.chars().take(head).chain(['…']).chain(s.chars().skip(n - tail)).collect()
}

/// `v` with its first entry in the middle and the others in turn below and above it.
fn around<T>(v: Vec<T>) -> Vec<T> {
    let mut out = std::collections::VecDeque::new();
    for (n, x) in v.into_iter().enumerate() {
        if n % 2 == 1 {
            out.push_back(x);
        } else {
            out.push_front(x);
        }
    }
    out.into()
}

pub struct HistRows {
    /// what the row shows and where it leads
    pub rows: Vec<(String, PathBuf)>,
    /// that many rows are the history; the often used folders follow
    pub split: usize,
    /// the row the list scrolls to
    pub focus: usize,
}

/// The list behind the history button: the folders visited (`hist`, oldest first, `pos` the one shown now),
/// then the often used ones, as the page "Verlauf" asks.
pub fn hist_rows(hist: &[PathBuf], pos: usize, often: &[(PathBuf, u32)], set: &conf::Settings, thin: bool) -> HistRows {
    let cur = hist.get(pos);
    let mut seen = std::collections::HashSet::new();
    // thinned out: a folder only passed on the way down into the next one is left out
    let passed =
        |i: usize, h: &PathBuf| thin && i != pos && hist.get(i + 1).is_some_and(|n| n.parent() == Some(h.as_path()));
    let mut list: Vec<&PathBuf> =
        hist.iter().enumerate().rev().filter(|(i, h)| !passed(*i, h) && seen.insert(*h)).map(|h| h.1).collect();
    let show = set.num("verlauf.verlauf_zeigen", 0, usize::MAX).min(mech::HISTORY_MAX);
    let mid = set.on("verlauf.das_zuletzt_benutzte");
    if mid {
        // the folder shown now in the middle, newer ones above it
        let at = cur.and_then(|c| list.iter().position(|h| *h == c)).unwrap_or(0);
        let from = at.saturating_sub(show / 2).min(list.len().saturating_sub(show));
        list = list.into_iter().skip(from).collect();
    }
    list.truncate(show);
    let mut top: Vec<&(PathBuf, u32)> = often.iter().collect();
    top.sort_by_key(|o| std::cmp::Reverse(o.1));
    top.truncate(set.num("verlauf.oft_zeigen", 0, 999));
    let best = top.first().map(|o| &o.0);
    if set.on("verlauf.das_meistbenutzte_verzeichni") {
        top = around(top);
    }
    let split = list.len();
    let width = set.num("verlauf.breite", 8, 2000);
    let rows: Vec<(String, PathBuf)> =
        list.into_iter().chain(top.into_iter().map(|o| &o.0)).map(|h| (shorten(&h.text(), width), h.clone())).collect();
    let at = |d: Option<&PathBuf>, from: usize, to: usize| {
        d.and_then(|d| rows[from..to].iter().position(|r| r.1 == *d)).map(|n| n + from)
    };
    let focus = match set.num("verlauf.scrollen", 0, 5) {
        0 => at(cur, 0, split).unwrap_or(0),
        1 => at(best, split, rows.len()).unwrap_or(0),
        2 => 0,
        3 => rows.len().saturating_sub(1),
        4 => split / 2,
        _ => split + (rows.len() - split) / 2,
    };
    HistRows { focus: focus.min(rows.len().saturating_sub(1)), rows, split }
}

/// Draws the list into a menu; `scroll` is set while it has to find its place. Returns the folder picked.
pub fn hist_menu(ui: &mut egui::Ui, h: &HistRows, set: &conf::Settings, scroll: &mut bool) -> Option<PathBuf> {
    let font = more::font_n(match set.num("verlauf.schrift", 0, 2) {
        0 => 0,
        1 => 1,
        _ => 3,
    });
    let icons = set.on("verlauf.symbole");
    let mut out = None;
    let spot = egui::IdSalt::new("pic");
    egui::ScrollArea::vertical().max_height(420.0).show(ui, |ui| {
        for (n, (label, dir)) in h.rows.iter().enumerate() {
            if n == h.split && n > 0 {
                ui.separator();
            }
            if hist_row(ui, label, &font, icons, spot, *scroll && n == h.focus) {
                out = Some(dir.clone());
                ui.close();
            }
        }
    });
    *scroll = false;
    out
}

/// One folder of the history menu, with its icon. True when it is clicked; `to_focus` brings it into view.
fn hist_row(
    ui: &mut egui::Ui,
    label: &str,
    font: &egui::FontId,
    icons: bool,
    spot: egui::IdSalt,
    to_focus: bool,
) -> bool {
    let label = egui::RichText::new(label).font(font.clone());
    let button = if icons {
        egui::Button::new((egui::Atom::custom(spot, vec2(16.0, 16.0)), label))
    } else {
        egui::Button::new(label)
    };
    let r = button.atom_ui(ui);
    if let Some(b) = r.rect(spot) {
        icon_at(ui.painter(), b, 23, 1.0);
    }
    if to_focus {
        r.response.scroll_to_me(Some(egui::Align::Center));
    }
    r.response.clicked()
}

impl App {
    /// The often used folders are read at the start and written with the settings.
    pub fn often_load(&mut self) {
        if let Some(f) = often_file(&self.set).filter(|_| self.shot.is_none()) {
            self.x.often = often_read(&f);
        }
    }

    pub fn often_save(&self) {
        if let Some(f) =
            often_file(&self.set).filter(|_| self.shot.is_none() && self.set.on("verlauf.haeufig_verwendete_ordner"))
        {
            let _ = often_write(&f, &self.x.often);
        }
    }

    /// Side `i` shows another folder: one more visit for the list of often used ones.
    pub fn often_went(&mut self, i: usize) {
        let p = &self.panels[i];
        if p.zip.is_none() && p.dir.is_absolute() && !self.x.plain_move {
            let max = self.set.num("verlauf.oft_max", 1, 10000);
            often_count(&mut self.x.often, &p.dir, max);
        }
    }

    /// Writes the often used folders into their file.
    pub fn save_often(&self, win: &mut Win, de: bool) {
        let done = often_file(&win.set).map(|f| often_write(&f, &self.x.often));
        win.note = match done {
            Some(Ok(())) => tr(de, "Gespeichert.", "Saved.").into(),
            Some(Err(e)) => e.to_string(),
            None => tr(de, "Das Speichern ist oben abgeschaltet.", "Saving is turned off above.").into(),
        };
    }

    /// Forgets the often used folders, in memory and in their file.
    pub fn clear_often(&mut self, win: &mut Win, de: bool) {
        self.x.often.clear();
        if let Some(f) = often_file(&win.set).filter(|f| f.exists()) {
            let _ = often_write(&f, &[]);
        }
        win.note =
            tr(de, "Die häufig verwendeten Ordner sind vergessen.", "The often used folders are forgotten.").into();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_rows_follow_the_page() {
        let p = |s: &str| PathBuf::from(s);
        let hist = [p("/a"), p("/a/b"), p("/a/b/c"), p("/x"), p("/a/b/c"), p("/y")];
        let mut set = conf::Settings::default();
        let names = |h: &HistRows| h.rows.iter().map(|r| r.0.replace('\\', "/")).collect::<Vec<_>>().join(" ");
        // thinned out: /a and /a/b were only passed; the newest stands first, nothing twice
        let h = hist_rows(&hist, 5, &[], &set, true);
        assert_eq!((names(&h).as_str(), h.split, h.focus), ("/y /a/b/c /x", 3, 0));
        assert_eq!(names(&hist_rows(&hist, 5, &[], &set, false)), "/y /a/b/c /x /a/b /a");
        // the often used ones below, by visits; the most used one in the middle when asked for
        let often = [(p("/o1"), 1), (p("/o9"), 9), (p("/o5"), 5)];
        set.set("verlauf.scrollen", "1");
        let h = hist_rows(&hist, 5, &often, &set, true);
        assert_eq!((names(&h).as_str(), h.split, h.focus), ("/y /a/b/c /x /o9 /o5 /o1", 3, 3));
        set.set("verlauf.das_meistbenutzte_verzeichni", "1");
        let h = hist_rows(&hist, 5, &often, &set, true);
        assert_eq!((names(&h).as_str(), h.focus), ("/y /a/b/c /x /o1 /o9 /o5", 4));
        assert_eq!(shorten("C:/a/very/long/path", 8), "C:/…path");
        // counting: the least visited folder makes room
        let mut o = vec![(p("/a"), 3), (p("/b"), 1), (p("/c"), 2)];
        often_count(&mut o, Path::new("/d"), 3);
        often_count(&mut o, Path::new("/a"), 3);
        assert_eq!(o, [(p("/a"), 4), (p("/c"), 2), (p("/d"), 1)]);
    }
}
