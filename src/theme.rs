//! The pictures of files and folders from the icon theme of a Linux desktop (the Icon Theme and Shared MIME-info specs of
//! freedesktop.org). A thread of its own finds and reads them; until one is there, and where the theme has none that can
//! be read, the program's own pictures stand in the list.
#![cfg(all(unix, not(target_os = "macos")))]

use super::apps::Env;
use super::{egui, more, sys, thumbs, Entry, Rect};
use egui::emath::GuiRounding;
use image::RgbaImage;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{channel, Receiver, Sender};

/// What a row shows: names of icons to try one after the other, or a file whose type decides.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Key {
    Named(&'static str),
    /// the end of the name that tells the type, and whether the file may be run
    File(String, bool),
}

type Asked = (Key, u32);
type Made = (Asked, Option<RgbaImage>);

struct State {
    tx: Sender<Asked>,
    rx: Receiver<Made>,
    /// None = asked for, or the theme has none
    known: HashMap<Asked, Option<egui::TextureHandle>>,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

/// The theme is looked up and read anew.
pub fn forget() {
    STATE.set(None);
}

const FOLDER: &str = "folder";
const FILE: &str = "text-x-generic";

/// The special folders by their usual names.
/// ponytail: the names of the desktop's own folders in German and English, not those of user-dirs.dirs
fn special(name: &str) -> Option<&'static str> {
    Some(match name.to_lowercase().as_str() {
        "desktop" | "schreibtisch" => "user-desktop",
        "documents" | "dokumente" => "folder-documents",
        "downloads" => "folder-download",
        "pictures" | "bilder" => "folder-pictures",
        "music" | "musik" => "folder-music",
        "videos" => "folder-videos",
        "public" | "öffentlich" => "folder-publicshare",
        "templates" | "vorlagen" => "folder-templates",
        _ => return None,
    })
}

/// The end of a name from the last dot but one on (".tar.gz"); a name without an ending is a type of its own.
fn tail(name: &str) -> String {
    let low = name.to_lowercase();
    let mut dots = low.rmatch_indices('.').map(|d| d.0).filter(|i| *i > 0);
    let at = dots.next().map(|last| dots.next().unwrap_or(last));
    at.map_or(low.clone(), |i| low[i..].to_string())
}

/// What the row of `e` shows with these settings.
fn key(e: &Entry, m: &more::More, place: u8) -> Key {
    if e.is_dir {
        return Key::Named(match place {
            _ if e.name == ".." => FOLDER,
            2 | 3 if m.virt => "folder-remote",
            0 | 1 if m.special => special(&e.name).unwrap_or(FOLDER),
            _ => FOLDER,
        });
    }
    if m.kind >= 2 {
        return Key::Named(FILE);
    }
    let program = m.kind == 0 && !(place == 2 && m.exe_net) && e.attr.contains('x');
    Key::File(tail(&e.name), program)
}

/// Draws the theme's picture of a row; false = there is none (yet).
pub fn draw(p: &egui::Painter, b: Rect, e: &Entry, m: &more::More, place: u8) -> bool {
    if !m.std_icons || m.kind > 2 {
        return false;
    }
    let px = (b.width() * p.ctx().pixels_per_point()).round().clamp(8.0, 512.0) as u32;
    STATE.with_borrow_mut(|s| {
        let s = s.get_or_insert_with(|| begin(p.ctx().clone()));
        for (asked, im) in s.rx.try_iter() {
            let tex = im.map(|im| {
                let size = [im.width() as usize, im.height() as usize];
                let im = egui::ColorImage::from_rgba_unmultiplied(size, im.as_raw());
                p.ctx().load_texture("theme", im, Default::default())
            });
            s.known.insert(asked, tex);
        }
        // ponytail: a folder with thousands of different endings makes all pictures be read again now and then
        if s.known.len() > 2000 {
            s.known.clear();
        }
        let asked = (key(e, m, place), px);
        match s.known.get(&asked) {
            Some(Some(tex)) => {
                let size = tex.resolution_vec2() / p.ctx().pixels_per_point();
                let min = (b.center() - size / 2.0).round_to_pixels(p.ctx().pixels_per_point());
                let at = Rect::from_min_size(min, size);
                let whole = Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
                p.image(tex.id(), at, whole, egui::Color32::WHITE);
                true
            }
            Some(None) => false,
            None => {
                let _ = s.tx.send(asked.clone());
                s.known.insert(asked, None);
                false
            }
        }
    })
}

/// Starts the thread that reads the pictures.
fn begin(ctx: egui::Context) -> State {
    let (tx, jobs) = channel::<Asked>();
    let (out, rx) = channel();
    let env = Env::system();
    std::thread::spawn(move || {
        let theme = Theme::of(&env, &name(&env));
        while let Ok((key, px)) = jobs.recv() {
            // a theme that cannot show the two commonest things is left alone: the list would be a mix of two styles
            let im = theme.as_ref().and_then(|t| t.names(&env, &key).iter().find_map(|n| t.picture(&env, n, px)));
            if im.is_some() {
                ctx.request_repaint();
            }
            if out.send(((key, px), im)).is_err() {
                return;
            }
        }
    });
    State { tx, rx, known: HashMap::new() }
}

// ---- which theme ----

/// A value from a file with [sections]. (Also the settings of GTK and KDE.)
fn value<'a>(text: &'a str, section: &str, key: &str) -> Option<&'a str> {
    let mut here = false;
    for l in text.lines().map(str::trim) {
        if let Some(s) = l.strip_prefix('[') {
            here = s.strip_suffix(']') == Some(section);
        } else if let Some((k, v)) = l.split_once('=').filter(|_| here) {
            if k.trim() == key {
                return Some(v.trim()).filter(|v| !v.is_empty());
            }
        }
    }
    None
}

/// What the desktop keeps its icon theme under: program, arguments.
fn ask(desktop: &str) -> Option<(&'static str, &'static [&'static str])> {
    Some(match desktop {
        "xfce" => ("xfconf-query", &["-c", "xsettings", "-p", "/Net/IconThemeName"]),
        "x-cinnamon" | "cinnamon" => ("gsettings", &["get", "org.cinnamon.desktop.interface", "icon-theme"]),
        "mate" => ("gsettings", &["get", "org.mate.interface", "icon-theme"]),
        "kde" | "lxqt" => return None,
        _ => ("gsettings", &["get", "org.gnome.desktop.interface", "icon-theme"]),
    })
}

/// The name of the desktop's icon theme.
fn name(env: &Env) -> String {
    let desktops = env.desktops();
    let file = |rel: &str, section: &str, key: &str| {
        let texts = env.config.iter().filter_map(|c| std::fs::read_to_string(c.join(rel)).ok());
        texts.into_iter().find_map(|t| value(&t, section, key).map(str::to_string))
    };
    let kde = || file("kdeglobals", "Icons", "Theme").or_else(|| file("kdedefaults/kdeglobals", "Icons", "Theme"));
    let asked = || {
        let (prog, args) = desktops.first().and_then(|d| ask(d)).or_else(|| ask(""))?;
        // tests read files only
        let text = if cfg!(test) { None } else { sys::output(Command::new(prog).args(args)).ok() }?;
        Some(text.trim_matches(['\'', '"']).to_string())
    };
    let gtk = || file("gtk-3.0/settings.ini", "Settings", "gtk-icon-theme-name");
    let is = |d: &str| desktops.iter().any(|x| x == d);
    let found = if is("kde") {
        kde().or_else(|| Some("breeze".into()))
    } else if is("lxqt") {
        file("lxqt/lxqt.conf", "General", "icon_theme").or_else(gtk)
    } else {
        asked().or_else(gtk).or_else(kde)
    };
    // the name is part of a path
    found.filter(|n| !n.is_empty() && !n.contains('/') && !n.starts_with('.')).unwrap_or_else(|| "Adwaita".into())
}

// ---- the theme ----

/// One folder of a theme with pictures of one size.
#[derive(Clone, Debug)]
struct Dir {
    path: PathBuf,
    size: u32,
    /// the smallest and the biggest size its pictures are good for
    fits: (u32, u32),
}

impl Dir {
    /// How far a wanted size lies outside of what these pictures are good for.
    fn off(&self, px: u32) -> u32 {
        self.fits.0.saturating_sub(px) + px.saturating_sub(self.fits.1)
    }
}

/// A theme with the ones it builds on, the nearest first; each with its folders.
struct Theme {
    layers: Vec<Vec<Dir>>,
    /// types with the icon named for them, and with the one for their kind
    icons: HashMap<String, String>,
}

/// The folders of a theme as its index.theme lists them, below every place that has the theme.
fn dirs_of(index: &str, places: &[PathBuf]) -> Vec<Dir> {
    let lists = ["Directories", "ScaledDirectories"].map(|k| value(index, "Icon Theme", k).unwrap_or_default());
    let mut out = Vec::new();
    for sub in lists.iter().flat_map(|l| l.split(',')).map(str::trim) {
        let num = |k: &str| value(index, sub, k).and_then(|v| v.parse::<u32>().ok());
        let Some(size) = num("Size").filter(|_| !sub.contains("..")) else { continue };
        // pictures for a screen of twice the points have twice as many
        let scale = num("Scale").unwrap_or(1).clamp(1, 8);
        let (lo, hi) = match value(index, sub, "Type").unwrap_or("Threshold") {
            "Fixed" => (size, size),
            "Scalable" => (num("MinSize").unwrap_or(size), num("MaxSize").unwrap_or(size)),
            _ => {
                let t = num("Threshold").unwrap_or(2);
                (size.saturating_sub(t), size.saturating_add(t))
            }
        };
        let times = |n: u32| n.saturating_mul(scale);
        let of = |p: &PathBuf| Dir { path: p.join(sub), size: times(size), fits: (times(lo), times(hi)) };
        out.extend(places.iter().map(of));
    }
    out
}

impl Theme {
    /// Reads a theme with all it inherits. None = it has no picture for a folder or a file that can be read.
    fn of(env: &Env, name: &str) -> Option<Theme> {
        let mut bases: Vec<PathBuf> = env.data.iter().map(|d| d.join("icons")).collect();
        bases.extend(super::fsops::home().filter(|_| !cfg!(test)).map(|h| h.join(".icons")));
        let mut names = vec![name.to_string()];
        let mut layers = Vec::new();
        let mut at = 0;
        // a theme can inherit from itself by a detour
        while at < names.len() && at < 20 {
            let places: Vec<PathBuf> = bases.iter().map(|b| b.join(&names[at])).filter(|p| p.is_dir()).collect();
            let index = places.iter().find_map(|p| std::fs::read_to_string(p.join("index.theme")).ok());
            if let Some(index) = index {
                layers.push(dirs_of(&index, &places));
                let more = value(&index, "Icon Theme", "Inherits").unwrap_or_default();
                names.extend(
                    more.split(',').map(|n| n.trim().to_string()).filter(|n| !n.is_empty() && !n.contains('/')),
                );
                let mut seen = HashSet::new();
                names.retain(|n| seen.insert(n.clone()));
            }
            at += 1;
            // what every theme builds on comes last
            if at == names.len() && !names.iter().any(|n| n == "hicolor") {
                names.push("hicolor".into());
            }
        }
        let mut icons = HashMap::new();
        for (file, sign) in [("generic-icons", '~'), ("icons", '=')] {
            for d in &env.data {
                let text = std::fs::read_to_string(d.join("mime").join(file)).unwrap_or_default();
                for (mime, icon) in text.lines().filter_map(|l| l.split_once(':')) {
                    icons.entry(format!("{sign}{mime}")).or_insert_with(|| icon.to_string());
                }
            }
        }
        let t = Theme { layers, icons };
        [FOLDER, FILE].iter().all(|n| t.picture(env, n, 16).is_some()).then_some(t)
    }

    /// The icon names for what a row shows, the most fitting first.
    fn names(&self, env: &Env, key: &Key) -> Vec<String> {
        let (tail, program) = match key {
            Key::Named(n) => {
                let plain = (*n != FOLDER && *n != FILE).then(|| FOLDER.to_string());
                return std::iter::once(n.to_string()).chain(plain).collect();
            }
            Key::File(tail, program) => (tail, *program),
        };
        let Some(mime) = env.mime_of_name(tail) else {
            let own: &[&str] = if program { &["application-x-executable", FILE] } else { &["unknown", FILE] };
            return own.iter().map(|s| s.to_string()).collect();
        };
        let mut out = Vec::new();
        for m in env.family(&mime) {
            out.extend(self.icons.get(&format!("={m}")).cloned());
            out.push(m.replace('/', "-"));
            out.extend(self.icons.get(&format!("~{m}")).cloned());
        }
        out.push(format!("{}-x-generic", mime.split('/').next().unwrap_or_default()));
        out.push(FILE.into());
        // it is part of a path
        out.retain(|n| !n.contains('/'));
        out.dedup();
        out
    }

    /// The files of an icon, the best size first, from the nearest theme that has it.
    fn files(&self, name: &str, px: u32) -> Vec<PathBuf> {
        for dirs in &self.layers {
            let mut hits: Vec<(&Dir, PathBuf, bool)> = Vec::new();
            for d in dirs {
                let of = |ext: &str| Some(d.path.join(format!("{name}.{ext}"))).filter(|f| f.is_file());
                hits.extend(of("png").map(|f| (d, f, false)));
                hits.extend(of("svg").map(|f| (d, f, true)));
            }
            if !hits.is_empty() {
                // of two equally far the bigger one: making it smaller blurs less
                hits.sort_by_key(|(d, _, svg)| (d.off(px), *svg, u32::MAX - d.size));
                return hits.into_iter().map(|h| h.1).collect();
            }
        }
        vec![]
    }

    /// The icon as a picture, at most `px` points wide and high.
    fn picture(&self, env: &Env, name: &str, px: u32) -> Option<RgbaImage> {
        // ponytail: a drawing (SVG) needs a program of the desktop that makes pictures of it; three tries are enough
        self.files(name, px).iter().take(3).find_map(|f| read(env, f, px))
    }
}

fn read(env: &Env, file: &Path, px: u32) -> Option<RgbaImage> {
    if std::fs::metadata(file).ok()?.len() > 4 << 20 {
        return None;
    }
    let im = match file.extension()?.to_str()? {
        "png" => image::open(file).ok()?,
        // bigger than needed: small drawings come out sharper that way
        _ => thumbs::by_maker(env, "image/svg+xml", file, px.max(32) * 2)?,
    };
    let big = im.width().max(im.height()) > px;
    Some(if big { im.resize(px, px, image::imageops::FilterType::Triangle) } else { im }.to_rgba8())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ends_of_names() {
        let t = ["a.TXT", "b.tar.gz", "x.y.b.md", ".bashrc", ".x.conf", "README", "a."].map(tail);
        assert_eq!(t, [".txt", ".tar.gz", ".b.md", ".bashrc", ".conf", "readme", "."]);
    }

    fn write(at: &Path, text: &str) {
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        std::fs::write(at, text).unwrap();
    }

    fn pic(at: &Path, size: u32) {
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        RgbaImage::new(size, size).save(at).unwrap();
    }

    #[test]
    fn the_nearest_theme_and_size_win() {
        let t = tempfile::tempdir().unwrap();
        let (own, sys) = (t.path().join("own"), t.path().join("sys"));
        let env = Env::below(t.path());
        let index = "[Icon Theme]\nName=Mine\nInherits=Base,Mine\nDirectories=16/places,48/places,48/none,x/scalable\n\
                     [16/places]\nSize=16\nType=Fixed\n[48/places]\nSize=48\n[x/scalable]\nSize=64\nMinSize=8\nMaxSize=512\nType=Scalable\n";
        write(&sys.join("icons/Mine/index.theme"), index);
        let base = "[Icon Theme]\nDirectories=22/mimetypes,16@2x/mimetypes\n[22/mimetypes]\nSize=22\n\
                    [16@2x/mimetypes]\nSize=16\nScale=2\n";
        write(&sys.join("icons/Base/index.theme"), base);
        write(&sys.join("mime/globs2"), "50:text/markdown:*.md\n50:application/x-tar:*.tar.gz\n50:image/png:*.png\n");
        write(&sys.join("mime/subclasses"), "text/markdown text/plain\n");
        write(&sys.join("mime/generic-icons"), "application/x-tar:package-x-generic\n");
        // without a picture for files the theme is left alone
        pic(&sys.join("icons/Mine/16/places/folder.png"), 16);
        assert!(Theme::of(&env, "Mine").is_none());
        pic(&sys.join("icons/Base/22/mimetypes/text-x-generic.png"), 22);
        pic(&sys.join("icons/Base/16@2x/mimetypes/text-x-generic.png"), 32);
        // a folder of the person's own adds to the theme
        pic(&own.join("icons/Mine/48/places/folder.png"), 48);
        write(&sys.join("icons/Mine/x/scalable/folder.svg"), "<svg/>");
        let theme = Theme::of(&env, "Mine").unwrap();
        let first = |n: &str, px| theme.files(n, px).remove(0).strip_prefix(t.path()).unwrap().display().to_string();
        assert_eq!(first("folder", 16), "sys/icons/Mine/16/places/folder.png");
        assert_eq!(first("folder", 47), "own/icons/Mine/48/places/folder.png");
        assert_eq!(first("text-x-generic", 16), "sys/icons/Base/22/mimetypes/text-x-generic.png");
        assert_eq!(first("text-x-generic", 32), "sys/icons/Base/16@2x/mimetypes/text-x-generic.png");
        assert!(theme.files("nothing", 16).is_empty());
        // what is bigger than its place is made smaller, never bigger; the drawing has no maker here
        let size = |n: &str, px| theme.picture(&env, n, px).unwrap().width();
        assert_eq!((size("text-x-generic", 16), size("text-x-generic", 64), size("folder", 64)), (16, 32, 48));
        let names = |f: &str, x| theme.names(&env, &Key::File(tail(f), x)).join(" ");
        assert_eq!(names("a.md", false), "text-markdown text-plain text-x-generic");
        assert_eq!(
            names("b.tar.gz", false),
            "application-x-tar package-x-generic application-x-generic text-x-generic"
        );
        assert_eq!(names("tool", true), "application-x-executable text-x-generic");
    }

    #[test]
    fn the_list_shows_the_pictures_of_the_desktop() {
        use crate::e2e::*;
        let mut r = Rig::new("theme", &[("Musik/x", ""), ("a.txt", ""), ("b.png", "")]);
        let sys = r.p("xdg/sys");
        write(&sys.join("icons/Mine/index.theme"), "[Icon Theme]\nDirectories=16\n[16]\nSize=16\n");
        write(&sys.join("mime/globs2"), "50:text/plain:*.txt\n50:image/png:*.png\n");
        write(&r.p("xdg/config/gtk-3.0/settings.ini"), "[Settings]\ngtk-icon-theme-name=Mine\n");
        for n in ["folder", "folder-music", "text-x-generic"] {
            pic(&sys.join("icons/Mine/16").join(format!("{n}.png")), 16);
        }
        crate::apps::FAKE.with(|f| *f.borrow_mut() = Some(Env::below(&r.p("xdg"))));
        // which of the pictures asked for came
        let shown = |r: &mut Rig, n: usize| {
            for _ in 0..500 {
                r.run(vec![], NONE);
                let v = STATE.with_borrow(|s| {
                    let known = s.iter().flat_map(|s| &s.known).filter(|k| k.1.is_some());
                    known.map(|((k, px), _)| (format!("{k:?}"), *px)).collect::<Vec<_>>()
                });
                if v.len() >= n {
                    return v;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            panic!("the pictures did not come")
        };
        r.app.run_line("cm_ReloadFileIcons");
        let v = shown(&mut r, 4);
        assert!(v.contains(&("Named(\"folder-music\")".into(), 16)), "{v:?}");
        assert!(v.contains(&("File(\".png\", false)".into(), 16)), "{v:?}");
        // another size is read for its own sake; without the setting nothing is asked for
        r.set("symbole.groesse", "32x32");
        assert!(shown(&mut r, 5).iter().any(|k| k.1 == 32));
        r.set("symbole.zeige_standard_ordner", "0");
        forget();
        r.settle();
        assert!(STATE.with_borrow(Option::is_none));
    }

    #[test]
    fn the_settings_of_the_desktop_name_the_theme() {
        let t = tempfile::tempdir().unwrap();
        let mut env = Env::below(t.path());
        let named = |env: &Env, desktop: &str| {
            crate::apps::DESKTOP.with(|d| *d.borrow_mut() = desktop.into());
            name(env)
        };
        assert_eq!((named(&env, "GNOME"), named(&env, "KDE")), ("Adwaita".into(), "breeze".into()));
        write(&t.path().join("config/gtk-3.0/settings.ini"), "[Settings]\ngtk-icon-theme-name = Yaru\n");
        write(&t.path().join("config/kdeglobals"), "[General]\nTheme=no\n[Icons]\nTheme=breeze-dark\n");
        assert_eq!((named(&env, "ubuntu:GNOME"), named(&env, "KDE")), ("Yaru".into(), "breeze-dark".into()));
        // a name that leads elsewhere is none
        write(&t.path().join("config/kdeglobals"), "[Icons]\nTheme=../../x\n");
        assert_eq!(named(&env, "KDE"), "Adwaita");
        env.config.clear();
        assert_eq!(named(&env, ""), "Adwaita");
        crate::apps::DESKTOP.with(|d| d.borrow_mut().clear());
    }
}
