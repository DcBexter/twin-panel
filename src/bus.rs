//! The door other programs of a Linux desktop knock at (D-Bus): "show in folder" of a browser arrives here when Twin
//! Panel is the program for folders. A second start of Twin Panel itself comes in through `startargs`.
#![cfg(all(unix, not(target_os = "macos")))]

use super::{apps, clip, egui, App, Path};
use crate::raw::Raw;
use std::path::PathBuf;
use std::sync::{mpsc, Mutex};

const PATH: &str = "/org/freedesktop/FileManager1";
/// What the desktops call their file manager.
const MANAGER: &str = "org.freedesktop.FileManager1";
/// The name of the first copy of this program.
const OWN: &str = "io.github.DcBexter.TwinPanel";

/// Folders and files to show, as addresses, and whether the properties are asked for.
type Ask = (Vec<String>, bool);

struct Door {
    tx: Mutex<mpsc::Sender<Ask>>,
    ctx: egui::Context,
}

impl Door {
    fn forward(&self, uris: Vec<String>, props: bool) {
        let _ = self.tx.lock().unwrap_or_else(|e| e.into_inner()).send((uris, props));
        self.ctx.request_repaint();
    }
}

#[zbus::interface(name = "org.freedesktop.FileManager1")]
impl Door {
    fn show_folders(&self, uris: Vec<String>, _startup_id: String) {
        self.forward(uris, false);
    }

    fn show_items(&self, uris: Vec<String>, _startup_id: String) {
        self.forward(uris, false);
    }

    fn show_item_properties(&self, uris: Vec<String>, _startup_id: String) {
        self.forward(uris, true);
    }
}

/// Opens the door in a thread; without a session bus it stays shut and nothing else changes.
pub fn serve(app: &mut App, ctx: &egui::Context) {
    let (tx, rx) = mpsc::channel();
    app.x.bus = Some(rx);
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let door = Door { tx: Mutex::new(tx), ctx };
        let open = || -> zbus::Result<()> {
            let bus = zbus::blocking::connection::Builder::session()?.serve_at(PATH, door)?.build()?;
            // a name somebody has already stays with him
            let flags = zbus::fdo::RequestNameFlags::DoNotQueue.into();
            let own = bus.request_name_with_flags(OWN, flags).is_ok();
            let ours = |p: apps::Program| p.id == "twin-panel.desktop";
            let named = apps::Env::system().default_for("inode/directory", false).is_some_and(ours);
            if (named && bus.request_name_with_flags(MANAGER, flags).is_ok()) || own {
                // the connection lives as long as the program
                std::mem::forget(bus);
            }
            Ok(())
        };
        if let Err(e) = open() {
            super::oplog::log(0, 1, &format!("D-Bus: {e}"));
        }
    });
}

impl App {
    /// Shows a folder, or the folder of a file with the cursor on it.
    fn reveal(&mut self, side: usize, path: &Path) {
        if path.is_dir() {
            return self.goto(side, path.to_path_buf(), None, None);
        }
        if let (Some(dir), Some(name)) = (path.parent(), path.file_name()) {
            self.goto(side, dir.to_path_buf(), None, Some(&name.text()));
        }
    }

    /// Files and folders another program names: the first goes to the active panel, a second to the other one.
    fn open_args(&mut self, paths: &[PathBuf]) {
        let a = self.active;
        for (side, p) in [a, 1 - a].into_iter().zip(paths) {
            self.reveal(side, p);
        }
    }

    /// Once a frame: what other programs asked for, and what became of those started here.
    pub fn bus_frame(&mut self, ctx: &egui::Context) {
        if matches!(self.dlg, super::Dlg::None) {
            if let Some(text) = super::lnx::told() {
                self.error(text);
            }
        }
        let Some((uris, props)) = self.x.bus.as_ref().and_then(|rx| rx.try_recv().ok()) else { return };
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        // where a program may not raise itself (Wayland) the taskbar shows that something waits
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(egui::UserAttentionType::Informational));
        let paths: Vec<PathBuf> = uris.iter().filter_map(|u| clip::from_uri(u)).filter(|p| p.exists()).collect();
        self.open_args(&paths);
        if props && !paths.is_empty() {
            self.todo.push(super::Cmd::Props);
        }
        ctx.request_repaint();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::e2e::*;

    #[test]
    fn a_folder_from_outside_is_shown() {
        let mut r = Rig::new("bus", &[("d/a b.txt", "x")]);
        let (tx, rx) = mpsc::channel();
        r.app.x.bus = Some(rx);
        let door = Door { tx: Mutex::new(tx), ctx: egui::Context::default() };
        door.show_items(vec![clip::uri(&r.p("d/a b.txt")), "file:///no/such/file".into()], String::new());
        r.settle();
        assert_eq!((r.app.panels[0].dir.clone(), r.cur(0)), (r.p("d"), "a b.txt"));
    }

    /// Hands folders to the copy that runs already. Without any it only comes to the front.
    fn hand_over(paths: &[PathBuf]) -> zbus::Result<()> {
        let uris: Vec<String> = paths.iter().map(|p| clip::uri(p)).collect();
        let bus = zbus::blocking::Connection::session()?;
        bus.call_method(Some(OWN), PATH, Some(MANAGER), "ShowItems", &(uris, "")).map(|_| ())
    }

    /// By hand, in a session of its own: dbus-run-session -- cargo test over_the_bus -- --ignored
    #[test]
    #[ignore = "needs a session bus of its own"]
    fn over_the_bus() {
        let mut app = App::new(Some(PathBuf::from("unused.png")));
        assert!(hand_over(&[]).is_err());
        serve(&mut app, &egui::Context::default());
        std::thread::sleep(std::time::Duration::from_secs(1));
        hand_over(&["/usr/share".into()]).unwrap();
        assert_eq!(app.x.bus.unwrap().recv().unwrap(), (vec!["file:///usr/share".to_string()], false));
    }
}
