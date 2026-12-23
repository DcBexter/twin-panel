//! The two button bars: buttons of the user's own, bar files, and the window that changes them.
use super::{
    cmds, conf, conf_path, ctl, dnd, egui, extra, favs, icons, mech, more, picks, pos2, rgb, runas, sys, text, tr,
    vec2, wire, wired, Align2, App, Ask, Cmd, Color32, Dlg, FontId, HashMap, Path, PathBuf, Pos2, Rect, Sense, Stroke,
    StrokeKind, Tool, GAP, SIDE, TOOLS,
};
use std::{fs, io};

pub const MAX: usize = 100;
/// the picture of a button that has none of its own
const PLAIN: u8 = 30;
const HELP: (&str, &str) = (
    "Kommando: ein Programm, ein Befehl wie cm_CopyNamesToClip, cd Ordner oder eine Symbolleisten-Datei. \
In den Parametern: %P Quellordner, %N Datei unter dem Cursor, %T Zielordner, %M Datei im Ziel, %O Name ohne Endung, \
%E Endung, %S alle markierten Namen, %R die im Ziel, %L eine Datei mit der Liste der markierten Dateien samt Ordner, \
%F nur mit den Namen (%UL, %UF in UTF-8, %WL, %WF in UTF-16), %% ein Prozentzeichen. Kleine Buchstaben geben die kurzen DOS-Namen. Ein ? am Anfang fragt vor dem Start. \
Ein leeres Kommando ergibt einen Abstand.",
    "Command: a program, a command such as cm_CopyNamesToClip, cd folder, or a toolbar file. \
In the parameters: %P source folder, %N file under the cursor, %T target folder, %M file in the target, %O name without ending, \
%E ending, %S all marked names, %R those in the target, %L a file that lists the marked files with their folder, \
%F with the names alone (%UL, %UF in UTF-8, %WL, %WF in UTF-16), %% a percent sign. Small letters give the short names of DOS. A ? in front asks before the start. \
An empty command makes a gap.",
);

/// A button. No command = a gap.
#[derive(Clone, Default, PartialEq)]
pub struct Btn {
    pub cmd: String,
    pub par: String,
    pub dir: String,
    /// a number = one of the built-in pictures; else a picture file or a program; empty = the command's own
    pub icon: String,
    pub tip: String,
    /// 0 normal, 1 as a symbol, 2 maximised
    pub show: u8,
    /// what a command of the user's own is called (`em_...`); empty on a bar
    pub name: String,
    /// the built-in command behind `cmd`, looked up and never saved
    pub hit: Option<Cmd>,
}

impl Btn {
    fn of(t: &Tool) -> Btn {
        let cmd = t.1.and_then(cmds::name_of).unwrap_or_default().to_string();
        let icon = if cmd.is_empty() { String::new() } else { t.0.to_string() };
        Btn { cmd, icon, ..Default::default() }.fix()
    }

    pub fn gap(&self) -> bool {
        self.cmd.trim().is_empty()
    }

    fn fix(mut self) -> Btn {
        self.hit = if self.par.trim().is_empty() { cmds::cmd_of(self.cmd.trim()) } else { None };
        self
    }

    fn tool(&self) -> Option<&'static Tool> {
        // a command on both bars has a picture and a name on each
        let all = || TOOLS.iter().chain(SIDE).filter(|t| t.1 == self.hit && t.1.is_some());
        all().find(|t| t.0.to_string() == self.icon.trim()).or_else(|| all().next())
    }

    pub fn tip(&self, de: bool) -> String {
        match (self.tip.trim(), self.tool()) {
            ("", _) if self.gap() => tr(de, "(Abstand)", "(gap)").into(),
            ("", Some(t)) => tr(de, t.2, t.3).into(),
            ("", None) => format!("{} {}", self.cmd.trim(), self.par.trim()).trim().into(),
            (t, _) => t.into(),
        }
    }

    /// A button for a file or folder that was dropped on the bar.
    pub fn for_path(p: &Path) -> Btn {
        let tip = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let path = p.display().to_string();
        let cmd = if p.is_dir() { format!("cd {path}") } else { path };
        Btn { cmd, tip, ..Default::default() }
    }

    /// The folder a button goes to, when that is all it does.
    pub fn folder(&self) -> Option<PathBuf> {
        let line = format!("{} {}", self.cmd.trim(), self.par.trim());
        favs::folder(line.trim()).map(|d| PathBuf::from(wire::expand(d))).filter(|d| d.is_dir())
    }

    /// The button works on the marked files by itself: a command of the program, or a program told their names.
    pub fn takes_names(&self) -> bool {
        self.internal() || self.par.replace("%%", "").contains('%')
    }

    /// A command of this program or of the user's own, not a program that is started.
    fn internal(&self) -> bool {
        let cmd = self.cmd.trim().to_ascii_lowercase();
        self.hit.is_some() || ["cm_", "em_", "cd "].iter().any(|p| cmd.starts_with(p))
    }

    /// One line of the settings file.
    pub fn line(&self, k: usize) -> String {
        let f = |s: &str| s.trim().replace(['\t', '\r', '\n'], " ");
        let own = if k == 2 { format!("\t{}", f(&self.name)) } else { String::new() };
        format!(
            "{k}\t{}\t{}\t{}\t{}\t{}\t{}{own}",
            f(&self.cmd),
            f(&self.par),
            f(&self.dir),
            f(&self.icon),
            f(&self.tip),
            self.show
        )
    }

    pub fn parse(v: &str) -> Option<(usize, Btn)> {
        match v.split('\t').collect::<Vec<_>>()[..] {
            [k, cmd, par, dir, icon, tip, show, ref name @ ..] => {
                // only a command of the user's own has a name
                let k = k.parse().ok().filter(|k: &usize| *k < 3 && name.len() == usize::from(*k == 2))?;
                let name = name.concat();
                let [cmd, par, dir, icon, tip] = [cmd, par, dir, icon, tip].map(String::from);
                Some((
                    k,
                    Btn { cmd, par, dir, icon, tip, show: show.parse().ok().filter(|s| *s < 3)?, name, hit: None }
                        .fix(),
                ))
            }
            _ => None,
        }
    }
}

/// The bars as they come: 0 the row below the menu, 1 the column between the panels.
pub fn standard(k: usize) -> Vec<Btn> {
    [TOOLS, SIDE, &[]][k].iter().map(Btn::of).collect()
}

/// A bar from the numbers an older settings file kept.
pub fn from_ids(ids: &[u8]) -> Vec<Btn> {
    ids.iter().map(|id| Btn::of(TOOLS.iter().find(|t| t.0 == *id).unwrap_or(&GAP))).collect()
}

/// A bar file: `[Buttonbar]`, `Buttoncount=`, then per button `buttonN=` (picture), `cmdN=`, `paramN=`,
/// `pathN=`, `iconicN=` (1 as a symbol, -1 maximised) and `menuN=` (the tip).
pub fn file_text(list: &[Btn]) -> String {
    let mut s = format!("[Buttonbar]\r\nButtoncount={}\r\n", list.len());
    for (n, b) in list.iter().enumerate() {
        let n = n + 1;
        let iconic = [0, 1, -1][b.show.min(2) as usize];
        for (key, v) in [("button", &b.icon), ("cmd", &b.cmd), ("param", &b.par), ("path", &b.dir), ("menu", &b.tip)] {
            s += &format!("{key}{n}={}\r\n", v.trim().replace(['\r', '\n'], " "));
        }
        s += &format!("iconic{n}={iconic}\r\n");
    }
    s
}

pub fn file_read(text: &str) -> Vec<Btn> {
    let map: HashMap<String, &str> = text
        .lines()
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.trim().trim_start_matches('\u{feff}').to_lowercase(), v.trim()))
        .collect();
    let n = map.get("buttoncount").and_then(|n| n.parse::<usize>().ok()).unwrap_or(0).min(MAX);
    (1..=n)
        .map(|i| {
            let g = |k: &str| map.get(&format!("{k}{i}")).copied().unwrap_or_default().to_string();
            let show = match g("iconic").as_str() {
                "1" => 1,
                "-1" => 2,
                _ => 0,
            };
            Btn {
                cmd: g("cmd"),
                par: g("param"),
                dir: g("path"),
                icon: g("button"),
                tip: g("menu"),
                show,
                ..Default::default()
            }
            .fix()
        })
        .collect()
}

/// Text behind a mark: one that goes on right behind a folder belongs to its path.
fn join(out: &mut String, text: &str, open: bool) {
    if open && !text.is_empty() && !text.starts_with([' ', '"', '/', '\\', '\t', ',', ';']) {
        // the quote moves behind the folder's separator
        let quote = out.ends_with('"');
        if quote {
            out.pop();
        }
        // a backslash before the quote would keep it from closing
        out.push(if quote && cfg!(windows) { '/' } else { std::path::MAIN_SEPARATOR });
        if quote {
            out.push('"');
        }
    }
    out.push_str(text);
}

/// How a bar looks: the size of a button, the size of small pictures, flat until the mouse is over it, soft edges.
struct Look {
    size: f32,
    small: Option<f32>,
    flat: bool,
    xp: bool,
}

fn look(set: &conf::Settings, k: usize) -> Look {
    let num = |key: &str, d: f32| set.free(&format!("bar.{key}{k}")).parse::<f32>().map_or(d, |v| v.clamp(16.0, 64.0));
    let on = |key: &str| set.free(&format!("bar.{key}{k}")) != "0";
    Look { size: num("size", 24.0), small: on("small").then(|| num("smallpx", 16.0)), flat: on("flat"), xp: on("xp") }
}

fn frame(p: &egui::Painter, r: Rect, lk: &Look, down: bool, hover: bool) {
    let pal = more::pal();
    if lk.xp {
        if down || hover {
            p.rect(r, 2.0, pal.hot, Stroke::new(1.0, pal.hot_edge), StrokeKind::Inside);
        } else if !lk.flat {
            p.rect_stroke(r, 2.0, Stroke::new(1.0, pal.edge), StrokeKind::Inside);
        }
    } else if down || hover || !lk.flat {
        // an edge of two shades: raised, or pressed in
        let (a, b) = if down { (rgb(110, 110, 110), Color32::WHITE) } else { (Color32::WHITE, rgb(110, 110, 110)) };
        let e = r.shrink(0.5);
        p.line_segment([e.left_bottom(), e.left_top()], Stroke::new(1.0, a));
        p.line_segment([e.left_top(), e.right_top()], Stroke::new(1.0, a));
        p.line_segment([e.right_top(), e.right_bottom()], Stroke::new(1.0, b));
        p.line_segment([e.right_bottom(), e.left_bottom()], Stroke::new(1.0, b));
    }
}

/// A program by its name alone is looked for where the system looks for programs.
fn whole(file: &str) -> Option<PathBuf> {
    let p = PathBuf::from(wire::expand(file.trim().trim_matches('"')));
    if p.is_absolute() {
        return p.is_file().then_some(p);
    }
    if p.components().count() != 1 {
        return None;
    }
    std::env::split_paths(&std::env::var_os("PATH")?).map(|d| d.join(&p)).find(|f| f.is_file())
}

/// The picture in a file, or on Windows the symbol the system shows for it.
fn load_pic(ctx: &egui::Context, file: &str) -> Option<egui::TextureHandle> {
    // "file,3" is a symbol inside a program or library
    let (file, nth) = match file.rsplit_once(',').and_then(|(f, n)| Some((f, n.trim().parse::<i32>().ok()?))) {
        Some((f, n)) => (f, Some(n)),
        None => (file, None),
    };
    let path = whole(file)?;
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or_default().to_lowercase();
    let img = if ["png", "jpg", "jpeg", "gif", "bmp"].contains(&ext.as_str()) {
        fs::metadata(&path).ok().filter(|m| m.len() < 5 << 20)?;
        let im = image::open(&path).ok()?.thumbnail(64, 64).to_rgba8();
        egui::ColorImage::from_rgba_unmultiplied([im.width() as usize, im.height() as usize], im.as_raw())
    } else {
        #[cfg(windows)]
        {
            // the system's own picture of the file, unless one of its symbols is asked for by number
            let (w, h, px) = match nth {
                Some(n) => sys::icon_at(&path, n, 32)?,
                None => sys::shell_image(&path, 32, 4)?,
            };
            egui::ColorImage::from_rgba_premultiplied([w as usize, h as usize], &px)
        }
        #[cfg(not(windows))]
        {
            let _ = nth;
            return None;
        }
    };
    Some(ctx.load_texture("button", img, Default::default()))
}

pub enum Pic {
    N(u8),
    Tex(egui::TextureHandle),
}

/// The window that changes a bar.
pub struct Edit {
    pub k: usize,
    pub file: String,
    pub list: Vec<Btn>,
    pub pick: usize,
    /// as typed: the size of a button, the size of small pictures
    pub nums: [String; 2],
    /// soft edges, flat, small pictures
    pub on: [bool; 3],
    /// the built-in pictures are shown to pick from
    pub pics: bool,
    pub note: String,
}

impl App {
    /// Parameters with the panels' names in place of their marks (see `value`); names of the
    /// environment stay. Err: a name that a command line would take apart.
    pub fn fill(&self, text: &str) -> Result<String, String> {
        let (mut out, mut rest) = (String::new(), text);
        // the text ends with a folder that nothing followed yet
        let mut open = false;
        while let Some((head, tail)) = rest.split_once('%') {
            join(&mut out, head, open);
            open &= head.is_empty();
            if let Some((var, after)) =
                tail.split_once('%').filter(|(v, _)| !v.is_empty() && std::env::var_os(v).is_some())
            {
                out += &format!("%{var}%");
                (rest, open) = (after, false);
                continue;
            }
            let Some((len, vals)) = self.value(tail).map_err(|e| e.to_string())? else {
                out.push('%');
                rest = tail.strip_prefix('%').unwrap_or(tail);
                open = false;
                continue;
            };
            // between quotes the line has already, the name stands as it is
            let quoted = out.matches('"').count() % 2 == 1;
            let q = if quoted { "" } else { "\"" };
            for (n, v) in vals.iter().enumerate() {
                let v = self.shell_text(v)?;
                if n == 0 && open {
                    // a name right behind its folder: one path
                    out.truncate(out.len() - q.len());
                    let sep = if out.ends_with(['/', '\\']) { "" } else { std::path::MAIN_SEPARATOR_STR };
                    out += &format!("{sep}{v}{q}");
                } else {
                    out += &format!("{}{q}{v}{q}", if n > 0 { " " } else { "" });
                }
            }
            open = "PpTt".contains(&tail[..1]);
            rest = &tail[len..];
        }
        join(&mut out, rest, open);
        Ok(out)
    }

    /// A name as it may stand between double quotes on a command line.
    pub fn shell_text(&self, v: &str) -> Result<String, String> {
        if cfg!(windows) && !extra::shell_safe(v) {
            let why = tr(
                self.de,
                "Der Name enthält Zeichen, die in einer Befehlszeile etwas anderes bedeuten. Der Befehl wurde nicht gestartet.",
                "The name contains characters that mean something else on a command line. The command was not started.",
            );
            return Err(format!("{v}\n{why}"));
        }
        if cfg!(windows) {
            // a quote right after a backslash would not close
            return Ok(if v.ends_with('\\') { format!("{v}.") } else { v.to_string() });
        }
        Ok(v.chars().flat_map(|c| "\"$`\\".contains(c).then_some('\\').into_iter().chain([c])).collect())
    }

    /// What the mark at the start of `t` stands for, and how long the mark is. None = not a mark.
    /// P T folders, N M names under the cursor, O E name and ending, S R marked names (left: source, right:
    /// target), L F D and with U or W in front: a file that lists them. Small letters: the short names of DOS.
    fn value(&self, t: &str) -> io::Result<Option<(usize, Vec<String>)>> {
        let a = self.active;
        let name = |i: usize| self.panels[i].cur().map(|e| e.name.clone()).filter(|n| n != "..").unwrap_or_default();
        let short = |i: usize, n: &str| {
            let p = sys::short_path(&self.panels[i].dir.join(n));
            p.file_name().filter(|_| !n.is_empty()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
        };
        let folder = |i: usize| self.panels[i].dir.display().to_string();
        let mut c = t.chars();
        let first = c.next();
        let v = match first {
            Some('P') => vec![folder(a)],
            Some('T') => vec![folder(1 - a)],
            Some('p') => vec![sys::short_path(&self.panels[a].dir).display().to_string()],
            Some('t') => vec![sys::short_path(&self.panels[1 - a].dir).display().to_string()],
            Some('N') => vec![name(a)],
            Some('M') => vec![name(1 - a)],
            Some('n') => vec![short(a, &name(a))],
            Some('m') => vec![short(1 - a, &name(1 - a))],
            Some('O') => vec![mech::split_name(&name(a)).0.to_string()],
            Some('E') => vec![mech::split_name(&name(a)).1.to_string()],
            Some('o') => vec![mech::split_name(&short(a, &name(a))).0.to_string()],
            Some('e') => vec![mech::split_name(&short(a, &name(a))).1.to_string()],
            Some('S') => self.panels[a].targets(),
            Some('s') => self.panels[a].targets().iter().map(|n| short(a, n)).collect(),
            Some('R') => self.panels[1 - a].targets(),
            Some('r') => self.panels[1 - a].targets().iter().map(|n| short(1 - a, n)).collect(),
            Some(k @ ('L' | 'l' | 'F' | 'f' | 'D' | 'd')) => vec![self.name_list(k, 'A')?],
            Some(set @ ('U' | 'W')) => match c.next() {
                Some(k @ ('L' | 'l' | 'F' | 'f')) => return Ok(Some((2, vec![self.name_list(k, set)?]))),
                _ => return Ok(None),
            },
            _ => return Ok(None),
        };
        Ok(Some((1, v)))
    }

    /// Writes the marked names into a file for the program that is started; its path.
    /// `kind`: L with folder, F names, D names in the letters of DOS. `set`: A the system's, U UTF-8, W UTF-16.
    /// ponytail: the files stay in the temp folder, the program reads them after we return
    fn name_list(&self, kind: char, set: char) -> io::Result<String> {
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let p = &self.panels[self.active];
        let mut text = String::new();
        for n in p.targets() {
            let mut full = p.dir.join(&n);
            if kind.is_lowercase() {
                full = sys::short_path(&full);
            }
            let file = full.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or(n);
            text += &if kind.eq_ignore_ascii_case(&'L') { full.display().to_string() } else { file };
            text += if cfg!(windows) { "\r\n" } else { "\n" };
        }
        let data = match set {
            'W' => [0xFEFF].into_iter().chain(text.encode_utf16()).flat_map(u16::to_le_bytes).collect(),
            'A' if cfg!(windows) => {
                sys::encode(u32::from(kind.eq_ignore_ascii_case(&'D')), &text).unwrap_or(text.into_bytes())
            }
            _ => text.into_bytes(),
        };
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("twin-panel-{}-{n}.lst", std::process::id()));
        fs::write(&path, data)?;
        Ok(path.display().to_string())
    }

    /// A bar file by its name: as it stands, or beside the settings file.
    fn bar_path(&self, file: &str) -> PathBuf {
        let p = PathBuf::from(wire::expand(file.trim().trim_matches('"')));
        match conf_path() {
            Some(c) if p.is_relative() => c.with_file_name(p),
            _ => p,
        }
    }

    fn bar_read(&self, file: &str) -> io::Result<Vec<Btn>> {
        let path = self.bar_path(file);
        let text = wired::read_small(&path.display().to_string());
        let list = file_read(&text.ok_or_else(|| {
            io::Error::other(format!(
                "{}: {}",
                path.display(),
                tr(self.de, "keine Symbolleisten-Datei", "not a toolbar file")
            ))
        })?);
        if list.is_empty() {
            return Err(io::Error::other(format!(
                "{}: {}",
                path.display(),
                tr(self.de, "keine Buttons darin", "no buttons in it")
            )));
        }
        Ok(list)
    }

    /// Bar `k` shows the buttons of a file from now on.
    pub fn bar_open(&mut self, k: usize, file: &str) -> io::Result<()> {
        self.bars[k] = self.bar_read(file)?;
        let path = self.bar_path(file).display().to_string();
        self.set.set_free(&format!("bar.file{k}"), &path);
        self.save_conf();
        Ok(())
    }

    /// The buttons of a file as a list to pick from.
    pub fn bar_menu(&mut self, file: &str) -> io::Result<()> {
        let list: Vec<Btn> = self.bar_read(file)?.into_iter().filter(|b| !b.gap()).collect();
        let options = list.iter().map(|b| b.tip(self.de)).collect();
        self.choose(tr(self.de, "Symbolleiste", "Toolbar"), options, move |app, n| app.bar_run(0, &list[n]));
        Ok(())
    }

    /// The buttons of bar `k` as a list, for the keyboard.
    pub fn bar_list(&mut self, k: usize) {
        let list: Vec<Btn> = self.bars[k].iter().filter(|b| !b.gap()).cloned().collect();
        let options = list.iter().map(|b| b.tip(self.de)).collect();
        self.choose(tr(self.de, "Symbolleiste", "Toolbar"), options, move |app, n| app.bar_run(k, &list[n]));
    }

    /// A click on a button of bar `k`.
    pub fn bar_run(&mut self, k: usize, b: &Btn) {
        let cmd = b.cmd.trim();
        if cmd.is_empty() {
            return;
        }
        if cmd.to_lowercase().ends_with(".bar") {
            // a button that shows another bar: as a list, or in the place of its own, with a way back in the menu
            let back = (self.set.free(&format!("bar.file{k}")).to_string(), self.bars[k].clone());
            let done = if b.show == 1 { self.bar_menu(cmd) } else { self.bar_open(k, cmd) };
            match done {
                Ok(()) if b.show != 1 => self.x.bar_back[k].push(back),
                Ok(()) => {}
                Err(e) => self.error(e),
            }
            return;
        }
        match b.par.trim().strip_prefix('?') {
            Some(par) => {
                self.x.bar_wait = Some(b.clone());
                self.input(
                    Ask::X(cmds::Q::BarPar),
                    &b.tip(self.de),
                    tr(self.de, "Parameter:", "Parameters:").into(),
                    par.trim().into(),
                );
            }
            None => self.bar_go(b, b.par.trim()),
        }
    }

    pub fn bar_go(&mut self, b: &Btn, par: &str) {
        let par = match self.fill(par) {
            Ok(p) => p,
            Err(e) => return self.error(e),
        };
        let cmd = b.cmd.trim();
        let line = format!("{cmd} {par}").trim().to_string();
        if self.command(&line) {
            return;
        }
        if cmd.eq_ignore_ascii_case("cd")
            || cmd.to_lowercase().starts_with("cd ")
            || cmd.to_lowercase().starts_with("cd.")
        {
            return self.run_line(&line);
        }
        self.bar_start(b, &par);
    }

    /// Starts the program of a button; `par` is ready for the command line.
    pub fn bar_start(&mut self, b: &Btn, par: &str) {
        let cmd = b.cmd.trim();
        // a leading `*` starts the program as administrator; a window size cannot go with that
        let admin = cmd.starts_with('*');
        // a program whose path has blanks in it goes between quotes
        let prog = wire::expand(cmd.trim_start_matches('*'));
        let prog = if prog.contains(' ') && !prog.contains('"') && Path::new(&prog).exists() {
            format!("\"{prog}\"")
        } else {
            prog
        };
        let mut line = format!("{prog} {par}").trim().to_string();
        if cfg!(windows) && b.show > 0 && !admin {
            line = format!("{} {line}", ["/min", "/max"][b.show as usize - 1]);
        }
        if admin {
            line.insert(0, '*');
        }
        let dir = match b.dir.trim() {
            "" => self.panels[self.active].dir.clone(),
            d => PathBuf::from(wire::expand(d)),
        };
        if let Err(e) = runas::start(&dir, &line, self.de) {
            self.error(e);
        }
    }

    /// What a button shows: the picture it names, the one of its command, or the symbol of its program.
    fn bar_pic(&mut self, ctx: &egui::Context, b: &Btn) -> Pic {
        let icon = b.icon.trim();
        if let Some(n) = icon.parse().ok().filter(|n| *n < icons::PICS) {
            return Pic::N(n);
        }
        let own = b.hit.and_then(icons::pic_of);
        for file in [icon, b.cmd.trim()] {
            if file.is_empty() || (own.is_some() && file != icon) {
                continue;
            }
            if !self.x.bar_pics.contains_key(file) {
                // ponytail: read once while the bar is drawn; a slow drive holds the window up for that moment
                self.x.bar_pics.insert(file.into(), load_pic(ctx, file));
            }
            if let Some(t) = self.x.bar_pics.get(file).and_then(|t| t.clone()) {
                return Pic::Tex(t);
            }
        }
        Pic::N(own.unwrap_or(PLAIN))
    }

    pub fn bar_h(&self) -> f32 {
        look(&self.set, 0).size + 8.0
    }

    pub fn side_w(&self) -> f32 {
        look(&self.set, 1).size + 8.0
    }

    /// The buttons of bar `k`: in a row from `at` with narrow gaps, or one below the other with a gap as an empty place.
    pub fn bar_draw(&mut self, ui: &egui::Ui, k: usize, at: Pos2) {
        let lk = look(&self.set, k);
        let (s, px) = (lk.size, lk.small.unwrap_or(lk.size));
        let list = std::mem::take(&mut self.bars[k]);
        let mut hit = None;
        let mut x = at.x + 1.0;
        // the free place of the bar takes a button at the end
        let room = if k == 0 {
            vec2(ui.max_rect().right() - at.x, s + 10.0)
        } else {
            vec2(s + 8.0, ui.max_rect().bottom() - at.y)
        };
        let room = Rect::from_min_size(at, room);
        dnd::zone(room, dnd::Zone::Btn(k, list.len()));
        let state = (self.de, self.x.bar_clip.is_some(), !self.x.bar_back[k].is_empty());
        let mut act = None;
        // the column between the panels lies on the line that divides them, and the line has a menu of its own
        if k == 0 {
            ctl(ui, room, "toolroom", Sense::click(), egui::Role::Toolbar, tr(self.de, "Symbolleiste", "Toolbar"))
                .context_menu(|ui| button_menu(ui, None, state, list.len(), &mut act));
        }
        for (n, b) in list.iter().enumerate() {
            let rect = if k == 0 {
                if b.gap() {
                    ui.painter().vline(
                        (x + 4.5).floor() + 0.5,
                        (at.y + 5.0)..=(at.y + s + 5.0),
                        Stroke::new(1.0, more::pal().edge),
                    );
                    let gap = Rect::from_min_size(pos2(x, at.y + 2.0), vec2(9.0, s + 6.0));
                    self.bar_gap(ui, gap, (k, n), b, state, &mut act);
                    x += 9.5;
                    continue;
                }
                x += s + 5.0;
                Rect::from_min_size(pos2((x - s - 5.0).round(), at.y + 2.0), vec2(s + 5.0, s + 6.0))
            } else {
                Rect::from_min_size(pos2(at.x + 1.0, at.y + 1.0 + n as f32 * (s + 8.0)), vec2(s + 6.0, s + 6.0))
            };
            if b.gap() {
                self.bar_gap(ui, rect, (k, n), b, state, &mut act);
                continue;
            }
            let tip = b.tip(self.de);
            let resp = ctl(ui, rect, ("tool", k * 100 + n), Sense::click(), egui::Role::Button, &tip);
            dnd::zone(rect, dnd::Zone::Btn(k, n));
            let resp = if self.opts.tips { more::hint(resp, &tip) } else { resp };
            frame(ui.painter(), rect, &lk, b.hit.is_some_and(|c| self.checked(c)), resp.hovered());
            self.bar_paint(ui, rect, b, px);
            resp.context_menu(|ui| button_menu(ui, Some(b), state, n, &mut act));
            if resp.clicked() {
                hit = Some(n);
            }
        }
        self.bars[k] = list;
        if let Some((n, what)) = act {
            self.bar_act(k, n, what);
        }
        if k == 0 {
            self.panel_shortcuts(ui, &lk, at.y, x);
        }
        if let Some(b) = hit.and_then(|n| self.bars[k].get(n).cloned()) {
            self.bar_run(k, &b);
        }
    }

    /// The place of a gap: it takes drops and has the menu of the buttons.
    fn bar_gap(
        &self,
        ui: &egui::Ui,
        rect: Rect,
        (k, n): (usize, usize),
        b: &Btn,
        state: (bool, bool, bool),
        act: &mut Option<(usize, Act)>,
    ) {
        dnd::zone(rect, dnd::Zone::Btn(k, n));
        ctl(ui, rect, ("tool", k * 100 + n), Sense::click(), egui::Role::Splitter, &b.tip(self.de))
            .context_menu(|ui| button_menu(ui, Some(b), state, n, act));
    }

    /// What the menu of a button was asked for.
    fn bar_act(&mut self, k: usize, n: usize, what: Act) {
        let at = n.min(self.bars[k].len());
        match what {
            Act::Edit => {
                self.bar_edit(k);
                if let Dlg::Bar(ed) = &mut self.dlg {
                    ed.pick = n;
                }
                return;
            }
            Act::Copy => return self.x.bar_clip = self.bars[k].get(n).cloned(),
            Act::Admin => {
                let Some(mut b) = self.bars[k].get(n).cloned() else { return };
                b.cmd = format!("*{}", b.cmd.trim().trim_start_matches('*'));
                return self.bar_run(k, &b);
            }
            Act::List => {
                let file = self.bars[k].get(n).map(|b| b.cmd.trim().to_string()).unwrap_or_default();
                if let Err(e) = self.bar_menu(&file) {
                    self.error(e);
                }
                return;
            }
            Act::Back => {
                if let Some((file, list)) = self.x.bar_back[k].pop() {
                    self.bars[k] = list;
                    self.set.set_free(&format!("bar.file{k}"), &file);
                    self.save_conf();
                }
                return;
            }
            Act::Cut | Act::Delete if at < self.bars[k].len() => {
                let b = self.bars[k].remove(at);
                if what == Act::Cut {
                    self.x.bar_clip = Some(b);
                }
            }
            Act::Cut | Act::Delete => return,
            Act::Paste => {
                let Some(b) = self.x.bar_clip.clone() else { return };
                self.bars[k].insert(at, b);
            }
            Act::Gap => self.bars[k].insert(at, Btn::default()),
        }
        self.bar_save(k);
    }

    // Keep both file lists usable from launch. The numbered controls are shortcuts
    // for the existing divider menu, with the current share highlighted.
    fn panel_shortcuts(&mut self, ui: &egui::Ui, lk: &Look, top: f32, used: f32) {
        let right = ui.max_rect().right() - 4.0;
        let y = top + self.bar_h() / 2.0;
        let space = right - used;
        let buttons = [
            ("1", Cmd::X(cmds::X::Split(30))),
            ("2", Cmd::X(cmds::X::Split(50))),
            ("3", Cmd::X(cmds::X::Split(70))),
            (tr(self.de, "Programm-Information", "Program information"), Cmd::About),
        ];
        let height = (lk.size + 2.0).min(28.0);
        let wide = space >= 169.0;
        let pitch = if wide { 41.0 } else { 24.0 };
        let start = right - 36.0 - pitch * 3.0;
        let first = if start >= used + 5.0 {
            0
        } else if space >= 38.0 {
            3
        } else {
            return;
        };
        for (i, (name, cmd)) in buttons.into_iter().enumerate().skip(first) {
            let (left, width) = if i < 3 { (start + pitch * i as f32, pitch) } else { (right - 28.0, 28.0) };
            let r = Rect::from_min_size(pos2(left, y - height / 2.0), vec2(width - 1.0, height));
            let resp = ctl(ui, r, ("panel_shortcut", i), Sense::click(), egui::Role::Button, name);
            let s = Shortcut { r, name, wide };
            if let Cmd::X(cmds::X::Split(share)) = cmd {
                self.split_shortcut(ui, lk, &resp, &s, share);
            } else {
                self.info_shortcut(ui, lk, &resp, &s, pos2(left, y));
            }
            if resp.clicked() {
                self.todo.push(cmd);
            }
        }
    }

    /// A split button: the share it sets is shown as a small bar with the share's number.
    fn split_shortcut(&self, ui: &egui::Ui, lk: &Look, resp: &egui::Response, s: &Shortcut, share: u8) {
        let p = ui.painter();
        let pal = more::pal();
        let center = s.r.center().round();
        let active = (self.split() * 100.0).round() == share as f32;
        let tip = format!("{} {} / {}", tr(self.de, "Aufteilung", "Panel split"), share, 100 - share);
        ui.ctx().accesskit_node_builder(resp.id, |node| {
            node.set_description(tip.clone());
            node.set_toggled(egui::accesskit::Toggled::from(active));
        });
        frame(p, s.r, lk, active, resp.hovered());
        let off = if s.wide { 9.0 } else { 0.0 };
        text(p, center.x - off, center.y - 1.0, Align2::CENTER_CENTER, s.name, pal.ink);
        if s.wide {
            let icon = Rect::from_center_size(center + vec2(6.0, 0.0), vec2(16.0, 12.0));
            p.rect(icon, 1.0, pal.paper, Stroke::new(1.0, pal.edge), StrokeKind::Inside);
            let mut fill = icon.shrink(1.0);
            if self.vertical {
                fill.set_height((fill.height() * share as f32 / 100.0).round());
            } else {
                fill.set_width((fill.width() * share as f32 / 100.0).round());
            }
            p.rect_filled(fill, 0.0, pal.bar[0].0);
        }
        if self.opts.tips {
            more::hint(resp.clone(), &tip);
        }
    }

    /// The program information; `anchor` = where its divider line starts.
    fn info_shortcut(&self, ui: &egui::Ui, lk: &Look, resp: &egui::Response, s: &Shortcut, anchor: Pos2) {
        let p = ui.painter();
        let center = s.r.center().round();
        frame(p, s.r, lk, false, resp.hovered());
        p.vline(anchor.x - 4.5, (anchor.y - 10.0)..=(anchor.y + 10.0), Stroke::new(1.0, more::pal().edge));
        p.circle_filled(center, 7.5, rgb(44, 108, 183));
        p.text(center - vec2(0.0, 0.5), Align2::CENTER_CENTER, "i", FontId::proportional(14.0), Color32::WHITE);
        if self.opts.tips {
            more::hint(resp.clone(), s.name);
        }
    }

    fn bar_paint(&mut self, ui: &egui::Ui, rect: Rect, b: &Btn, px: f32) {
        match self.bar_pic(ui.ctx(), b) {
            Pic::N(i) => icons::icon_at(ui.painter(), rect, i, px / 16.0),
            Pic::Tex(t) => {
                let to = Rect::from_center_size(rect.center().round(), vec2(px, px));
                ui.painter().image(t.id(), to, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
            }
        }
    }

    /// Bar `k` was changed outside its window: into its file, if it has one, and into the settings.
    pub fn bar_save(&mut self, k: usize) {
        let file = self.set.free(&format!("bar.file{k}")).trim().to_string();
        if !file.is_empty() {
            let path = self.bar_path(&file);
            if let Err(e) = fs::write(&path, file_text(&self.bars[k])) {
                self.error(format!("{}: {e}", path.display()));
            }
        }
        self.save_conf();
    }

    pub fn bar_edit(&mut self, k: usize) {
        let f = |key: &str| self.set.free(&format!("bar.{key}{k}"));
        let lk = look(&self.set, k);
        self.dlg = Dlg::Bar(Box::new(Edit {
            k,
            file: f("file").to_string(),
            list: self.bars[k].clone(),
            pick: 0,
            nums: [lk.size.to_string(), f("smallpx").parse::<f32>().map_or(16.0, |v| v.clamp(16.0, 64.0)).to_string()],
            on: [lk.xp, lk.flat, lk.small.is_some()],
            pics: false,
            note: String::new(),
        }));
    }

    /// OK in the window: the bar, how it looks, and its file if it has one. Err: what to say instead.
    fn bar_keep(&mut self, ed: &mut Edit) -> Result<(), String> {
        let de = self.de;
        let mut nums = [0.0f32; 2];
        for (n, t) in ed.nums.iter().enumerate() {
            nums[n] = t.trim().parse().ok().filter(|v| (16.0..=64.0).contains(v)).ok_or(tr(
                de,
                "Die Größen sind Zahlen von 16 bis 64.",
                "The sizes are numbers from 16 to 64.",
            ))?;
        }
        let mut list: Vec<Btn> = ed.list.iter().cloned().map(Btn::fix).collect();
        if ed.k == 2 {
            for b in &mut list {
                b.name = favs::own_name(&b.name);
            }
            if list.iter().any(|b| b.name.is_empty() || b.gap()) {
                return Err(tr(
                    de,
                    "Jeder Befehl braucht einen Namen und ein Kommando.",
                    "Every command needs a name and a command.",
                )
                .into());
            }
            self.bars[2] = list;
            self.save_conf();
            return Ok(());
        }
        let file = ed.file.trim();
        if !file.is_empty() {
            let path = self.bar_path(file);
            fs::write(&path, file_text(&list)).map_err(|e| format!("{}: {e}", path.display()))?;
        }
        let k = ed.k;
        let dflt = |on: bool| if on { "" } else { "0" };
        let size = |v: f32, d: f32| if v == d { String::new() } else { v.to_string() };
        for (key, v) in [
            ("file", file.to_string()),
            ("size", size(nums[0], 24.0)),
            ("smallpx", size(nums[1], 16.0)),
            ("xp", dflt(ed.on[0]).into()),
            ("flat", dflt(ed.on[1]).into()),
            ("small", dflt(ed.on[2]).into()),
        ] {
            self.set.set_free(&format!("bar.{key}{k}"), &v);
        }
        self.bars[k] = list;
        self.save_conf();
        Ok(())
    }

    pub fn bar_dialog(&mut self, ctx: &egui::Context, ed: &mut Edit, keep: &mut bool) {
        let de = self.de;
        let (mut ok, mut load, mut pick_cmd) = (false, false, false);
        let r = more::modal(ctx, "bar").show(ctx, |ui| {
            ui.set_width(600.0);
            ui.strong(match ed.k {
                0 => tr(de, "Symbolleiste bearbeiten", "Edit the toolbar"),
                1 => tr(de, "Vertikale Symbolleiste ändern", "Change vertical toolbar"),
                _ => tr(de, "Eigene Befehle", "Your own commands"),
            });
            if ed.k < 2 {
                bar_file_row(ui, de, &mut ed.file, &mut load);
                bar_look_row(ui, de, ed);
            }
            bar_list_buttons(ui, de, ed);
            if ed.k < 2 {
                self.bar_strip(ui, de, ed);
            } else {
                own_rows(ui, ed);
            }
            ui.separator();
            let any = ed.pick < ed.list.len();
            let mut blank = Btn::default();
            let b = ed.list.get_mut(ed.pick).unwrap_or(&mut blank);
            if ed.k == 2 {
                ui.add_enabled_ui(any, |ui| ui.horizontal(|ui| bar_wide(ui, "Name (em_...):", &mut b.name)));
            }
            ui.add_enabled_ui(any, |ui| bar_fields(ui, de, b, &mut ed.pics, &mut pick_cmd));
            if !ed.note.is_empty() {
                ui.label(ed.note.as_str());
            }
            ui.separator();
            bar_buttons(ui, de, &mut ok, keep, &mut ed.note);
        });
        *keep &= !r.should_close();
        if pick_cmd {
            self.bar_pick_command(ed.pick);
        }
        if load {
            self.bar_load(ed);
        }
        if ok {
            match self.bar_keep(ed) {
                Ok(()) => *keep = false,
                Err(e) => ed.note = e,
            }
        }
    }

    /// The chooser writes its command into the button it was opened for, once the bar is back in front.
    fn bar_pick_command(&mut self, idx: usize) {
        picks::pick_command(self, move |app, name| {
            if let Some(Dlg::Bar(ed)) = app.x.back.last_mut() {
                if let Some(b) = ed.list.get_mut(idx) {
                    b.cmd = name.to_string();
                }
            }
        });
    }

    /// Reads the bar from its file into the window; a file that cannot be read is said in the note.
    fn bar_load(&mut self, ed: &mut Edit) {
        match self.bar_read(&ed.file) {
            Ok(list) => {
                ed.list = list;
                ed.pick = 0;
                ed.note.clear();
            }
            Err(e) => ed.note = e.to_string(),
        }
    }

    /// The buttons of the bar in a strip; a click picks one, the gaps are lines.
    fn bar_strip(&mut self, ui: &mut egui::Ui, de: bool, ed: &mut Edit) {
        egui::ScrollArea::horizontal().id_salt("bar_strip").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 1.0;
                for n in 0..ed.list.len() {
                    let b = ed.list[n].clone();
                    if self.strip_button(ui, de, &b, n, ed.pick == n) {
                        ed.pick = n;
                    }
                }
            });
        });
    }

    /// One button of the strip, or a gap; true when it was clicked.
    fn strip_button(&mut self, ui: &mut egui::Ui, de: bool, b: &Btn, n: usize, picked: bool) -> bool {
        let (rect, _) = ui.allocate_exact_size(vec2(if b.gap() { 12.0 } else { 26.0 }, 26.0), Sense::hover());
        let resp = ctl(ui, rect, ("pick", n), Sense::click(), egui::Role::Button, &b.tip(de));
        if picked {
            ui.painter().rect(rect, 2.0, more::pal().hot, Stroke::new(1.0, more::pal().hot_edge), StrokeKind::Inside);
        }
        if b.gap() {
            ui.painter().vline(rect.center().x, rect.y_range().shrink(4.0), Stroke::new(1.0, more::pal().edge));
        } else {
            self.bar_paint(ui, rect, b, 16.0);
        }
        resp.clicked()
    }
}

/// A label in front of a text field.
fn bar_field(ui: &mut egui::Ui, label: &str, text: &mut String, w: f32) {
    let l = ui.label(label);
    ui.add(egui::TextEdit::singleline(text).desired_width(w)).labelled_by(l.id);
}

/// The label in a column of its own width, the field beside it.
fn bar_wide(ui: &mut egui::Ui, label: &str, text: &mut String) {
    let l = ui.scope(|ui| {
        ui.set_min_width(90.0);
        ui.label(label)
    });
    ui.add(egui::TextEdit::singleline(text).desired_width(380.0)).labelled_by(l.inner.id);
}

/// The file the bar is read from; `load` is set by the button that reads it.
fn bar_file_row(ui: &mut egui::Ui, de: bool, file: &mut String, load: &mut bool) {
    ui.horizontal(|ui| {
        bar_field(ui, "Symbolleiste:", file, 330.0);
        *load = ui
            .button(">>")
            .on_hover_text(tr(
                de,
                "Diese Datei laden (leer: die Bar steht in den Einstellungen)",
                "Load this file (empty: the bar is kept in the settings)",
            ))
            .clicked();
    });
}

/// The size of the buttons and of the small pictures, and the three look switches.
fn bar_look_row(ui: &mut egui::Ui, de: bool, ed: &mut Edit) {
    ui.horizontal(|ui| {
        ui.label(tr(de, "Aussehen:", "Appearance:"));
        bar_field(ui, tr(de, "Größe:", "Size:"), &mut ed.nums[0], 30.0);
        ui.checkbox(&mut ed.on[0], tr(de, "XP-Stil", "XP style"));
        ui.checkbox(&mut ed.on[1], tr(de, "Flache Icons", "Flat icons"));
        ui.checkbox(&mut ed.on[2], tr(de, "Kleine Icons", "Small icons"));
        ui.add_enabled_ui(ed.on[2], |ui| ui.add(egui::TextEdit::singleline(&mut ed.nums[1]).desired_width(30.0)));
    });
}

/// Append, delete, move and reset for the buttons of the bar.
fn bar_list_buttons(ui: &mut egui::Ui, de: bool, ed: &mut Edit) {
    ui.horizontal(|ui| {
        let (n, len) = (ed.pick, ed.list.len());
        if ui.add_enabled(len < MAX, egui::Button::new(tr(de, "Anfügen", "Append"))).clicked() {
            ed.pick = (n + 1).min(len);
            ed.list.insert(ed.pick, Btn::default());
        }
        if more::push_if(ui, n < len, tr(de, "Löschen", "Delete")) {
            ed.list.remove(n);
            ed.pick = n.min(ed.list.len().saturating_sub(1));
        }
        if ui.add_enabled(n > 0 && n < len, egui::Button::new(tr(de, "Nach vorn", "Forward"))).clicked() {
            ed.list.swap(n, n - 1);
            ed.pick -= 1;
        }
        if ui.add_enabled(n + 1 < len, egui::Button::new(tr(de, "Nach hinten", "Backward"))).clicked() {
            ed.list.swap(n, n + 1);
            ed.pick += 1;
        }
        if ed.k < 2 && ui.button(tr(de, "Standard", "Default")).clicked() {
            ed.list = standard(ed.k);
            ed.pick = 0;
        }
    });
}

/// What the menu of a toolbar button offers.
#[derive(Clone, Copy, PartialEq)]
enum Act {
    Edit,
    Cut,
    Copy,
    Paste,
    Delete,
    Gap,
    List,
    Admin,
    Back,
}

/// The menu of button `b` at place `n` of a bar, or of the bar's free room. `state`: German, a button waits to be
/// pasted, the bar replaced another one.
fn button_menu(
    ui: &mut egui::Ui,
    b: Option<&Btn>,
    (de, clip, back): (bool, bool, bool),
    n: usize,
    act: &mut Option<(usize, Act)>,
) {
    let cmd = b.map(|b| b.cmd.trim().to_lowercase()).unwrap_or_default();
    let bar = cmd.ends_with(".bar");
    let program = !bar && b.is_some_and(|b| !b.gap() && !b.internal() && b.folder().is_none());
    let rows = [
        (true, "Ändern...", "Change...", Act::Edit),
        (bar, "Als Liste öffnen", "Open as a list", Act::List),
        (program, "Als Administrator starten", "Run as administrator", Act::Admin),
        (b.is_some(), "Ausschneiden", "Cut", Act::Cut),
        (b.is_some(), "Kopieren", "Copy", Act::Copy),
        (clip, "Einfügen", "Paste", Act::Paste),
        (b.is_some(), "Löschen", "Delete", Act::Delete),
        (true, "Abstand einfügen", "Insert gap", Act::Gap),
        (back, "Vorige Symbolleiste", "Previous toolbar", Act::Back),
    ];
    for (_, d, e, a) in rows.into_iter().filter(|r| r.0) {
        if ui.button(tr(de, d, e)).clicked() {
            *act = Some((n, a));
            ui.close();
        }
    }
}

/// The commands of the user's own by their names; a click picks one.
fn own_rows(ui: &mut egui::Ui, ed: &mut Edit) {
    egui::ScrollArea::vertical().id_salt("own").max_height(180.0).show(ui, |ui| {
        ui.set_width(ui.available_width());
        for (n, b) in ed.list.iter().enumerate() {
            let name = if b.name.trim().is_empty() { "em_..." } else { b.name.trim() };
            let text = format!("{name}   ({})", format!("{} {}", b.cmd.trim(), b.par.trim()).trim());
            if ui.selectable_label(ed.pick == n, text).clicked() {
                ed.pick = n;
            }
        }
    });
}

/// The fields of the picked button: command, parameters, start path, icon, tip and the way it shows.
fn bar_fields(ui: &mut egui::Ui, de: bool, b: &mut Btn, pics: &mut bool, pick_cmd: &mut bool) {
    // the label in a column of its own width, the field beside it
    ui.horizontal(|ui| {
        bar_wide(ui, tr(de, "Kommando:", "Command:"), &mut b.cmd);
        if ui.button(tr(de, "Befehle...", "Commands...")).clicked() {
            *pick_cmd = true;
        }
    });
    ui.horizontal(|ui| bar_wide(ui, tr(de, "Parameter:", "Parameters:"), &mut b.par));
    ui.horizontal(|ui| bar_wide(ui, tr(de, "Startpfad:", "Start path:"), &mut b.dir));
    ui.horizontal(|ui| {
        bar_wide(ui, tr(de, "Icondatei:", "Icon file:"), &mut b.icon);
        if ui.button(tr(de, "Bilder...", "Pictures...")).clicked() {
            *pics = !*pics;
        }
    });
    ui.horizontal(|ui| bar_wide(ui, "Tooltip:", &mut b.tip));
    ui.horizontal(|ui| {
        let (mut small, mut big) = (b.show == 1, b.show == 2);
        if ui
            .checkbox(&mut small, tr(de, "Als Symbol (Leiste: als Liste)", "As a symbol (toolbar: as a list)"))
            .changed()
        {
            b.show = u8::from(small);
        }
        if ui.checkbox(&mut big, tr(de, "maximiert", "maximised")).changed() {
            b.show = if big { 2 } else { 0 };
        }
    });
    if *pics {
        bar_picture_grid(ui, de, b, pics);
    }
}

/// The built-in pictures to pick the icon of the button from.
fn bar_picture_grid(ui: &mut egui::Ui, de: bool, b: &mut Btn, pics: &mut bool) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(1.0, 1.0);
        for i in 0..icons::PICS {
            let (rect, _) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::hover());
            let name = format!("{} {i}", tr(de, "Bild", "Picture"));
            let resp = ctl(ui, rect, ("pic", i), Sense::click(), egui::Role::Button, &name);
            if b.icon.trim() == i.to_string() || resp.hovered() {
                ui.painter().rect(
                    rect,
                    2.0,
                    more::pal().hot,
                    Stroke::new(1.0, more::pal().hot_edge),
                    StrokeKind::Inside,
                );
            }
            icons::icon_at(ui.painter(), rect, i, 1.0);
            if resp.clicked() {
                b.icon = i.to_string();
                *pics = false;
            }
        }
    });
}

/// OK, Cancel and Help under the bar window.
fn bar_buttons(ui: &mut egui::Ui, de: bool, ok: &mut bool, keep: &mut bool, note: &mut String) {
    ui.horizontal(|ui| {
        *ok = more::push(ui, "OK");
        *keep &= !more::push(ui, tr(de, "Abbrechen", "Cancel"));
        if more::push(ui, tr(de, "Hilfe", "Help")) {
            *note = tr(de, HELP.0, HELP.1).into();
        }
    });
}

/// Where a shortcut of the panel bar sits: its place, its text and whether it has room for a bar.
struct Shortcut<'a> {
    r: Rect,
    name: &'a str,
    wide: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bar_lines_and_files() {
        // every built-in button has a command name, and that name leads back to it
        for k in 0..2 {
            let tools = if k == 0 { TOOLS } else { SIDE };
            for (b, t) in standard(k).iter().zip(tools) {
                assert_eq!(b.gap(), t.1.is_none());
                assert!(b.hit == t.1 && b.tool().map(|x| x.0) == t.1.map(|_| t.0), "{}", b.cmd);
            }
        }
        let b = Btn {
            cmd: "notepad.exe".into(),
            par: "%N".into(),
            dir: "c:\\".into(),
            icon: "7".into(),
            tip: "Notes".into(),
            show: 2,
            ..Default::default()
        };
        assert!(Btn::parse(&b.line(1)) == Some((1, b.clone())));
        assert!(Btn::parse("2\ta\t\t\t\t\t0").is_none() && Btn::parse("0\ta").is_none());
        let list = vec![b.clone(), Btn::default(), Btn { cmd: "cm_Exit".into(), ..Default::default() }.fix()];
        let text = file_text(&list);
        assert!(text.starts_with("[Buttonbar]\r\nButtoncount=3\r\nbutton1=7\r\ncmd1=notepad.exe\r\nparam1=%N\r\n"));
        assert!(text.contains("iconic1=-1") && file_read(&text) == list);
        assert!(
            list[2].hit.is_some()
                && list[2].tip(true) == "cm_Exit"
                && list[1].tip(false) == "(gap)"
                && b.tip(true) == "Notes"
        );
        // a file of another program: its keys in any case, its pictures by a name this program cannot read
        let other = "[Buttonbar]\nButtoncount=2\nbutton1=symbole.dll,29\nCMD1=cm_MkDir\nMenu1=Neu\nbutton2=\ncmd2=\n";
        let got = file_read(other);
        assert!(got.len() == 2 && got[0].hit == Some(Cmd::MkDir) && got[0].tip == "Neu" && got[1].gap());
        assert_eq!(file_read("Buttoncount=100000\n").len(), MAX);
    }
}
