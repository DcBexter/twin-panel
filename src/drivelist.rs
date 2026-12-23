//! The list of drives with their names and sizes, and what a right click on a drive offers.
use super::{
    cmds, cmds::with_sep, drive_name, egui, fsops, mech, tr, App, Arc, Ask, Duration, HashMap, Instant, Mutex, Path,
    PathBuf,
};

type Known = HashMap<PathBuf, (String, u64, u64)>;

/// Label, free and whole size of the drives, as far as they have answered.
#[derive(Default)]
pub struct Drives {
    known: Arc<Mutex<Known>>,
    asked: Option<Instant>,
}

const PICKED: &str = "drive.right";
/// The user's own texts for drives: name of the drive, text.
pub const TEXTS: &str = "drivetexts";

/// A right click on a drive's button; the menu for it opens after the frame. `i`: the panel it belongs to.
pub fn right_click(resp: &egui::Response, i: usize, drive: &Path) -> bool {
    let hit = resp.secondary_clicked();
    if hit {
        resp.ctx.data_mut(|d| d.insert_temp(egui::Id::unique(PICKED), (i, drive.to_path_buf())));
    }
    hit
}

impl App {
    /// Asks the drives for their names and sizes, each in a thread of its own: one that sleeps holds up nobody.
    fn drives_ask(&mut self, ctx: &egui::Context) {
        if self.x.drives.asked.is_some_and(|t| t.elapsed() < Duration::from_secs(10)) {
            return;
        }
        self.x.drives.asked = Some(Instant::now());
        for d in self.drives.clone() {
            let (known, ctx) = (self.x.drives.known.clone(), ctx.clone());
            std::thread::spawn(move || {
                let info = fsops::vol_info(&d);
                if let Ok(mut k) = known.lock() {
                    k.insert(d, info);
                }
                ctx.request_repaint();
            });
        }
    }

    /// The rows of the drive list of panel `i`.
    pub fn drive_rows(&mut self, ui: &mut egui::Ui, i: usize) {
        self.drives_ask(ui.ctx());
        let known = self.x.drives.known.lock().map(|k| k.clone()).unwrap_or_default();
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
        let own = self.set.recs(TEXTS);
        for d in &self.drives {
            let (mut label, free, all) = known.get(d).cloned().unwrap_or_default();
            if let Some(r) = own.iter().find(|r| r[0] == drive_name(d)) {
                label = r.get(1).cloned().unwrap_or_default();
            } else if label == drive_name(d) {
                label.clear(); // a mounted disk is often called like its folder
            }
            let size = |n| mech::size_text(n, 7, &self.opts.fmt);
            let mut row = egui::Button::new(format!("[-{}-]  {label}", drive_name(d)).trim_end().to_string());
            if all > 0 {
                row = row.right_text(format!("{} {} {}", size(free), tr(self.de, "frei von", "free of"), size(all)));
            }
            let resp = ui.add(row);
            if resp.clicked() {
                self.drive_to = Some((i, d.clone()));
            }
            if resp.clicked() || right_click(&resp, i, d) {
                ui.close();
            }
        }
    }

    /// Once a frame: the menu of the drive that was clicked with the right button.
    pub fn drive_frame(&mut self, ctx: &egui::Context) {
        let picked = ctx.data_mut(|d| d.remove_temp::<(usize, PathBuf)>(egui::Id::unique(PICKED)));
        let Some((i, d)) = picked else { return };
        let de = self.de;
        let mut rows = vec![
            tr(de, "Öffnen", "Open"),
            tr(de, "In neuem Tab öffnen", "Open in a new tab"),
            tr(de, "Im anderen Fenster öffnen", "Open in the other panel"),
            tr(de, "Text in der Laufwerksliste...", "Text in the drive list..."),
        ];
        if self.live() {
            rows.push(tr(de, "Menü des Systems...", "Menu of the system..."));
        }
        let title = with_sep(d.display().to_string());
        self.choose(&title, rows.into_iter().map(String::from).collect(), move |app, n| match n {
            0 => app.drive_to = Some((i, d)),
            1 => {
                let p = app.tab_for(i, app.drive_dir(&d));
                app.tab_add(i, p, true);
            }
            2 => app.drive_to = Some((1 - i, d)),
            3 => app.drive_text_ask(&d),
            _ => {
                app.system_menu(&[d]);
            }
        });
    }

    fn drive_text_ask(&mut self, d: &Path) {
        let (de, name) = (self.de, drive_name(d));
        let now = self.set.recs(TEXTS).into_iter().find(|r| r[0] == name).and_then(|r| r.get(1).cloned());
        let label = format!("[-{name}-] {}", tr(de, "(leer: Name des Datenträgers)", "(empty: name of the volume)"));
        self.x.ask_word = name;
        let title = tr(de, "Text in der Laufwerksliste", "Text in the drive list");
        self.input(Ask::X(cmds::Q::DriveText), title, label, now.unwrap_or_default());
    }

    /// The answer: `text` stands for the drive in the list from now on.
    pub fn drive_text(&mut self, text: &str) {
        let (name, mut all) = (std::mem::take(&mut self.x.ask_word), self.set.recs(TEXTS));
        all.retain(|r| r[0] != name);
        if !text.trim().is_empty() {
            all.push(vec![name, text.trim().chars().take(100).collect()]);
        }
        self.set.set_recs(TEXTS, &all);
        self.save_conf();
    }
}
