//! Updates and the window about the program come from rust-bausteine. Here is what this program tells it: its files,
//! its texts and where its settings are.
use super::{app_icon, conf::Settings as Conf, egui, folder, tr, App};
use rust_bausteine::update::{is_newer, Event, Program, Settings as Kept, Updater, TEXTS};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

/// Given to the new version, which starts while the old one still runs.
pub const FLAG: &str = "--updated";
/// `https://github.com/<owner>/<repo>`
const REPO: &str = env!("CARGO_PKG_REPOSITORY");
const ABOUT: &str = "File manager with two panels for Windows and Linux.";
/// The language of the windows: the library asks for its texts without the program at hand.
static GERMAN: AtomicBool = AtomicBool::new(false);
#[cfg(test)]
thread_local! {
    /// The tests run side by side and some switch the language, so each has its own.
    static OWN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub const PROGRAM: Program = Program {
    name: "Twin Panel",
    about: ABOUT,
    repo: REPO,
    // the number comes in when a release is built; to the library 0.0.0 has nothing newer, the tests want to see it
    version: if cfg!(test) { "1.0.0" } else { env!("CARGO_PKG_VERSION") },
    licence: include_str!("../LICENSE"),
    exe: "Twin-Panel.exe",
    tar_gz: "Twin-Panel-Linux-x86_64.tar.gz",
    deb: "Twin-Panel-Linux-amd64.deb",
    rpm: "Twin-Panel-Linux-x86_64.rpm",
    licences: "LIZENZEN.txt",
    in_archive: "bin/twin-panel",
    packaged: "/usr/bin/twin-panel",
    companions: &[],
    start_args: &[FLAG],
    terminal: false,
    special: || None,
    translate,
};

fn german() -> bool {
    #[cfg(test)]
    return OWN.get();
    #[cfg(not(test))]
    GERMAN.load(Relaxed)
}

fn translate(english: &'static str) -> &'static str {
    if !german() {
        return english;
    }
    if english == ABOUT {
        return "Dateimanager mit zwei Fenstern für Windows und Linux.";
    }
    TEXTS.iter().find(|text| text.0 == english).map_or(english, |text| text.1)
}

/// Where the language of the program changes; the windows follow it.
pub fn set_german(de: bool) {
    GERMAN.store(de, Relaxed);
    #[cfg(test)]
    OWN.set(de);
}

/// What the program keeps while it runs: the library's window and the look for updates that began.
pub struct State {
    pub begun: bool,
    pub updater: Updater,
    logo: Option<egui::TextureHandle>,
}

impl Default for State {
    fn default() -> Self {
        Self { begun: false, updater: Updater::new(PROGRAM), logo: None }
    }
}

// The settings, kept beside those of the settings window: "1" = do not look at start, the time of the last look
// (Unix seconds), the newer version it found and what is new in it. The text is one line in the file: its line
// breaks are tabs there.
const OFF: &str = "update.aus";
const LAST: &str = "update.zuletzt";
const FOUND: &str = "update.neu";
const NOTES: &str = "update.neuerungen";

fn read(set: &Conf) -> Kept {
    Kept {
        off: set.free(OFF) == "1",
        last: set.free(LAST).parse().unwrap_or(0),
        found: set.free(FOUND).into(),
        notes: set.free(NOTES).replace('\t', "\n"),
    }
}

fn write(set: &mut Conf, kept: &Kept) {
    set.set_free(OFF, if kept.off { "1" } else { "" });
    set.set_free(LAST, &kept.last.to_string());
    set.set_free(FOUND, &kept.found);
    // gone first: a text too long for the file is left out, and the one before must not stay
    set.set_free(NOTES, "");
    set.set_free(NOTES, &kept.notes.replace('\t', " ").replace('\n', "\t"));
}

/// Windows: the icon beside the program. Up to 0.4.1 the setup put it there, where the shortcuts still look for it,
/// and an update replaces the program only. Any other icon.ico stays as it is.
#[cfg(windows)]
fn renew_icon(exe: &std::path::Path) {
    let file = exe.with_file_name("icon.ico");
    let old = "sha256:1631b1bd725270fc5ddfb904ed6b6d6f03ccd1b591b40b13133959f5e4a28fd5";
    let same = std::fs::read(&file).is_ok_and(|data| rust_bausteine::update::checksum_matches(&data, old));
    if same && std::fs::write(&file, include_bytes!("../packaging/icon.ico")).is_ok() {
        super::sys::assoc_changed(); // Explorer draws its icons anew
    }
}

impl App {
    /// Once after the start: the icon is renewed, the files of an update go and the look for a newer version begins.
    pub fn update_start(&mut self, ctx: &egui::Context) {
        // the tests never go to the internet, with --shot nothing is changed, and what someone built from the source
        // is not offered the released program
        if self.x.update.begun || self.shot.is_some() || cfg!(test) || PROGRAM.version == "0.0.0" {
            return;
        }
        self.x.update.begun = true;
        #[cfg(windows)]
        if let Ok(exe) = std::env::current_exe() {
            renew_icon(&exe);
        }
        self.x.update.updater.start(ctx, &read(&self.set));
    }

    /// Every frame, after the rest of the program: the windows for updates and the one about the program.
    pub fn update_window(&mut self, ctx: &egui::Context) {
        let logo = self.logo(ctx);
        let before = read(&self.set);
        let mut kept = before.clone();
        let event = self.x.update.updater.show(ctx, logo, &mut kept);
        if kept != before {
            write(&mut self.set, &kept);
        }
        match event {
            Some(Event::Save) => self.save_conf(),
            Some(Event::Install(version)) => self.update_install(ctx, version),
            None => {}
        }
    }

    fn logo(&mut self, ctx: &egui::Context) -> egui::TextureId {
        let load = || {
            let i = app_icon();
            let size = [i.width as usize, i.height as usize];
            ctx.load_texture("about", egui::ColorImage::from_rgba_unmultiplied(size, &i.rgba), Default::default())
        };
        self.x.update.logo.get_or_insert_with(load).id()
    }

    /// A newer version was found: a button beside the help menu offers it.
    pub fn update_button(&mut self, ui: &mut egui::Ui) {
        self.x.update.updater.button(ui, &read(&self.set));
    }

    /// 0 looks for an update, 1 offers all versions, 2 shows on the web what is new.
    pub fn update_cmd(&mut self, ctx: &egui::Context, what: u8) {
        match what {
            0 => self.x.update.updater.look(ctx),
            1 => self.x.update.updater.list_versions(ctx),
            _ => self.web(&format!("{REPO}/releases")),
        }
    }

    /// The version is wanted: first what is open is saved and the older versions find their settings, then it loads.
    fn update_install(&mut self, ctx: &egui::Context, version: String) {
        let de = self.de;
        if self.job.is_some() || !self.bg.is_empty() || !self.x.checks_bg.is_empty() || !self.x.ftp_bg.is_empty() {
            let text = "Im Hintergrund wird noch gearbeitet. Bitte danach noch einmal versuchen.";
            return self
                .info("Update", tr(de, text, "Work is still going on in the background. Please try again after it."));
        }
        // saved before the start, so that the new version reads the latest state
        self.save_conf();
        if is_newer(folder::JSON, &version) && self.shot.is_none() {
            if let Err(e) = folder::leave(&version) {
                let text = "Die frühere Version findet die Einstellungen nicht:";
                self.error(format!("{} {e}", tr(de, text, "The earlier version does not find the settings:")));
            }
        }
        self.x.update.updater.install(ctx, version);
    }

    fn web(&mut self, url: &str) {
        if self.shot.is_none() {
            if let Err(e) = open::that_detached(url) {
                self.error(e);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::e2e::{Rig, NONE};
    use crate::Key;
    use egui::accesskit::Role;

    #[test]
    fn the_settings_keep_their_keys_and_lines() {
        let mut set = Conf::default();
        set.set_free("update.neu", "old");
        let kept = Kept { off: true, last: 1_800_000_000, found: "0.5.0".into(), notes: "## Neu\n\n- **A:** b".into() };
        write(&mut set, &kept);
        assert_eq!(read(&set), kept);
        assert_eq!(set.free("update.aus"), "1");
        // a text left out of the file does not stay from the one before
        write(&mut set, &Kept { notes: "x".repeat(9000), ..kept.clone() });
        assert_eq!(read(&set).notes, "");
        write(&mut set, &Kept { found: String::new(), off: false, ..kept });
        assert_eq!((set.free("update.neu"), set.free("update.aus")), ("", ""));
    }

    #[cfg(windows)]
    #[test]
    fn a_foreign_icon_beside_the_program_stays() {
        let dir = tempfile::tempdir().unwrap();
        let (exe, file) = (dir.path().join("Twin Panel.exe"), dir.path().join("icon.ico"));
        renew_icon(&exe);
        assert!(!file.exists());
        std::fs::write(&file, "mine").unwrap();
        renew_icon(&exe);
        assert_eq!(std::fs::read(&file).unwrap(), b"mine");
    }

    #[test]
    fn the_button_beside_the_help_menu_opens_the_window_for_the_newer_version() {
        let mut r = Rig::new("updates", &[]);
        assert!(!r.sees(Role::Button, "Version 99.0.0 ist da"));
        r.app.set.set_free(FOUND, "99.0.0");
        r.settle();
        r.click(Role::Button, "Version 99.0.0 ist da", 0);
        assert!(r.sees(Role::Button, "Jetzt installieren"));
        r.key(Key::Escape, NONE);
        assert!(r.calm());
    }

    #[test]
    fn the_window_about_the_program_saves_the_look_at_start() {
        let mut r = Rig::new("about", &[]);
        r.menu("Hilfe", "Über Twin Panel...");
        assert!(r.sees(Role::Label, &format!("Version {}", PROGRAM.version)));
        r.click(Role::CheckBox, "Beim Start nach Updates suchen (höchstens alle 6 Stunden)", 0);
        assert_eq!(r.app.set.free(OFF), "1");
        r.key(Key::Escape, NONE);
        assert!(r.calm());
    }
}
