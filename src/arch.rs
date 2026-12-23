//! Archives in the window: the pack dialog, passwords, entering, testing and changing archives,
//! and what the three packer pages of the settings mean for `pack`.
use super::{
    cmds, conf, conf_data, egui, extra, fsops, mech, pack, preselect, tr, wire, App, Dlg, Job, Out, Path, PathBuf,
    Tree, RED,
};
use pack::Kind;
use std::io;

type Then = Box<dyn FnOnce(&mut App) + Send>;

/// The packers of the pack window, row by row: label, the target's prefix, the ending, the format.
pub const KINDS: [(&str, &str, &str, Kind); 15] = [
    ("ZIP", "zip", "zip", Kind::Zip),
    ("RAR*", "rar", "rar", Kind::Rar),
    ("TAR", "tar", "tar", Kind::Tar),
    ("ARJ*", "arj", "arj", Kind::Arj),
    ("7-ZIP", "7z", "7z", Kind::Seven),
    ("GZ", "gz", "gz", Kind::Gz),
    ("LHA*", "lha", "lzh", Kind::Lha),
    ("ACE*", "ace", "ace", Kind::Ace),
    ("TGZ", "tgz", "tgz", Kind::Tgz),
    ("TAR.XZ", "txz", "tar.xz", Kind::TarXz),
    ("TAR.BZ2", "tbz2", "tar.bz2", Kind::TarBz2),
    ("TAR.ZST", "tzst", "tar.zst", Kind::TarZst),
    ("XZ", "xz", "xz", Kind::Xz),
    ("BZ2", "bz2", "bz2", Kind::Bz2),
    ("ZST", "zst", "zst", Kind::Zst),
];

/// The endings a target's name can lose when another packer is picked.
const ENDS: [&str; 17] = [
    "tar.gz", "tar.xz", "tar.bz2", "tar.zst", "zip", "rar", "tar", "arj", "7z", "gz", "lzh", "lha", "ace", "tgz", "xz",
    "bz2", "zst",
];

/// What the pack window holds.
pub struct Draft {
    pub srcs: Vec<PathBuf>,
    /// the packer's prefix, a colon, the archive
    pub target: String,
    /// place in `KINDS`
    pub kind: usize,
    /// the ZIP file the other panel shows, and the folder in it: packing into that file lands there
    pub inside: Option<(PathBuf, String)>,
    pub paths: bool,
    pub recurse: bool,
    pub multi: bool,
    pub mv: bool,
    pub sfx: bool,
    pub separate: bool,
    pub nobase: bool,
    pub lock: bool,
    pub level: u8,
    /// megabytes per part
    pub size: String,
    pub pass: [String; 2],
    pub fresh: bool,
    /// the folder tree, while it is open in front
    pub tree: Option<Tree>,
    pub note: String,
}

/// The picked entry of a drop-down list of the settings, without the mark of the standard value.
fn item(s: &conf::Settings, key: &str) -> &'static str {
    let c = conf_data::PAGES.iter().flat_map(|p| p.ctls).find(|c| c.key == key);
    c.and_then(|c| c.items_de.split('|').nth(s.num(key, 0, 99))).map_or("", |i| i.trim_end_matches(" *"))
}

/// "64 k" or "16 M" in megabytes.
fn megs(item: &str) -> Option<f64> {
    let (n, unit) = item.split_once(' ')?;
    let n: f64 = n.parse().ok()?;
    match unit {
        "k" => Some(n / 1024.0),
        "M" => Some(n),
        _ => None,
    }
}

/// The same the way the 7-Zip program takes sizes: "64k", "16m".
fn size_sw(item: &str) -> Option<String> {
    megs(item).map(|_| item.replace(' ', "").to_lowercase())
}

/// The level the 7-Zip page asks for.
pub fn seven_level(s: &conf::Settings) -> u8 {
    match s.num("7zip.7_zip_kompression", 0, 3) {
        0 => 6,
        1 => 9,
        2 => 1,
        _ => s.num("7zip.rate_wert", 0, 9) as u8,
    }
}

/// The 7-Zip page as switches of the 7-Zip program.
// estimated: the page's fields are matched to the program's documented switches (-m0, -ms, -mmt)
fn seven_switches(s: &conf::Settings) -> Vec<String> {
    let dict = size_sw(item(s, "7zip.woerterbuch"));
    let word = item(s, "7zip.wort").parse::<u32>().ok();
    let part = |name: &str, v: Option<String>| v.map_or(String::new(), |v| format!(":{name}={v}"));
    let method = match s.num("7zip.methode", 0, 3) {
        // PPMd calls them memory and order; its order ends at 32
        2 => format!("PPMd{}{}", part("mem", dict), part("o", word.map(|w| w.min(32).to_string()))),
        3 => "BZip2".to_string(),
        m => format!("{}{}{}", ["LZMA2", "LZMA"][m], part("d", dict), part("fb", word.map(|w| w.to_string()))),
    };
    let solid = match (s.on("7zip.solides_archiv_erstellen"), megs(item(s, "7zip.solid"))) {
        (false, _) => "off".to_string(),
        (true, Some(m)) => format!("{m}m"),
        (true, None) => "on".to_string(),
    };
    let mut sw =
        vec![format!("-m0={method}"), format!("-ms={solid}"), format!("-mmt={}", s.num("7zip.threads", 0, 31) + 1)];
    sw.extend(cmds::split_args(s.get("7zip.parameter")));
    sw
}

/// "tgz:c:\x\y.tgz": the packer its prefix names, and the rest. A drive letter is no prefix.
fn split_target(t: &str) -> (Option<usize>, &str) {
    match t.split_once(':') {
        Some((p, rest)) if p.len() > 1 => match KINDS.iter().position(|k| k.1.eq_ignore_ascii_case(p)) {
            Some(n) => (Some(n), rest),
            None => (None, t),
        },
        _ => (None, t),
    }
}

/// A file name without its archive ending.
fn stem_of(name: &str) -> &str {
    for e in ENDS {
        let at = name.len().saturating_sub(e.len() + 1);
        if at > 0 && name.is_char_boundary(at) && name[at..].starts_with('.') && name[at + 1..].eq_ignore_ascii_case(e)
        {
            return &name[..at];
        }
    }
    name
}

/// The target for another packer: its prefix and its ending.
fn retarget(target: &str, to: usize) -> String {
    let rest = split_target(target).1;
    let cut = rest.rfind(['/', '\\']).map_or(0, |i| i + 1);
    match &rest[cut..] {
        "" => format!("{}:{rest}", KINDS[to].1),
        name => format!("{}:{}{}.{}", KINDS[to].1, &rest[..cut], stem_of(name), KINDS[to].2),
    }
}

/// What the settings say about archives. `rig`: see `pack::Conf::rig`.
pub fn conf_of(s: &conf::Settings, rig: bool) -> pack::Conf {
    let prog = |k: &str| wire::expand(s.get(k).trim());
    let other_temp = s.get("zip.verzeichnis_fuer_temporaere") == "1";
    pack::Conf {
        progs: [
            "packer.arj",
            "packer.lha",
            "packer.rar",
            "packer.uc2",
            "packer.ace",
            "zip.packer",
            "zip.entpacker",
            "7zip.packer",
        ]
        .map(prog),
        own: [
            "packer.benutze_wenn_moeglich_4",
            "packer.benutze_wenn_moeglich_3",
            "packer.benutze_wenn_moeglich_2",
            "zip.benutze_wenn_moeglich",
        ]
        .map(|k| s.on(k)),
        own_pack: [s.on("zip.benutze_internen_zip"), s.on("7zip.benutze_internen_7")],
        zip_7z: s.on("zip.7z"),
        zip_nt: s.on("zip.benutze_zip_nt"),
        long_arj: s.on("packer.uebergebe_lange_dateinamen"),
        short_zip: s.on("zip.benutze_8_3"),
        gnu_tar: s.on("packer.erzeuge_tar_archive"),
        partial: s.on("zip.oeffne_partielle_zip"),
        keep_broken: s.on("zip.behalte_defekte_dateien"),
        temp: Some(PathBuf::from(prog("zip.temp"))).filter(|t| other_temp && !t.as_os_str().is_empty()),
        rows: s
            .recs("packers")
            .into_iter()
            .filter_map(|mut r| {
                r.resize(4, String::new());
                r.try_into().ok()
            })
            .collect(),
        row_7z: s.on("7zip.7_zip_plugin"),
        seven_how: s.num("7zip.methode", 0, 3) as u8,
        seven_sw: seven_switches(s),
        seven_names: s.on("7zip.auch_namen_verschluesseln"),
        date_newest: s.on("packer.archiv_datum_das"),
        rig,
    }
}

/// True when files can be added to this archive and deleted in it: a ZIP file that is read as it is.
fn adds(zip: &Path, conf: &pack::Conf) -> bool {
    conf.kind(&zip.file_name().unwrap_or_default().to_string_lossy()) == Some(Kind::Zip) && pack::cached(zip).is_none()
}

fn no_prog(de: bool, e: &io::Error) -> String {
    let text = tr(
        de,
        "Das Packprogramm für dieses Format wurde nicht gefunden. Es wird unter Einstellungen, Seite \"Archive\", eingetragen.",
        "The packer program for this format was not found. It is named in the settings, page \"Archives\".",
    );
    format!("{text}\n{e}")
}

fn pack_err(de: bool, arc: &Path, e: &io::Error) -> String {
    let text = match e.kind() {
        io::ErrorKind::NotFound => return no_prog(de, e),
        io::ErrorKind::AlreadyExists => tr(
            de,
            "Das Archiv gibt es schon. Hinzufügen geht hier nur bei ZIP-Dateien.",
            "The archive exists already. Adding works for ZIP files only.",
        ),
        io::ErrorKind::Unsupported => tr(
            de,
            "Dieses Format kann hier nur gelesen werden, oder dem Packer fehlen die Angaben zum Packen.",
            "This format can only be read here, or the packer lacks its arguments for packing.",
        ),
        _ => "",
    };
    format!("{}\n{text}\n{e}", arc.display()).replace("\n\n", "\n")
}

/// The window asks for the archive's password and tries again with it.
fn ask_pass(arc: PathBuf, bad: String, f: Then) -> Out {
    Out::Then(Box::new(move |app: &mut App| app.dlg = Dlg::Pass { arc, text: String::new(), bad, then: Some(f) }))
}

/// The button of the two pages that opens the table of further packers.
pub fn conf_push(win: &mut conf::Win, key: &str, de: bool) -> bool {
    if !matches!(key, "packer.erweiterungen" | "plugins.wcx") {
        return false;
    }
    let heads = [
        (tr(de, "Endung", "Ending"), 0),
        (tr(de, "Programm", "Program"), 0),
        (tr(de, "Entpacken (%A %D)", "Unpack (%A %D)"), 0),
        (tr(de, "Packen (%A %F)", "Pack (%A %F)"), 0),
    ];
    win.table("packers", tr(de, "Weitere Packer", "Further packers"), &heads);
    win.note =
        tr(de, "%A = Archiv, %D = Zielordner, %F = Dateien", "%A = archive, %D = target folder, %F = files").into();
    true
}

/// The memory figures of the 7-Zip page, and its line about the own packer, by the key of the text.
// estimated: the figures follow 7-Zip's rule of thumb (LZMA: dictionary x 10.5 + 10 M to pack,
// dictionary + 2 M to unpack)
pub fn mem_label(s: &conf::Settings, key: &str) -> Option<String> {
    let pack = match key {
        "7zip.mem_pack" => true,
        "7zip.mem_unpack" => false,
        "7zip.hinweis" => return (!s.on("7zip.benutze_internen_7")).then(String::new),
        _ => return None,
    };
    let dict = megs(item(s, "7zip.woerterbuch"));
    let threads = (s.num("7zip.threads", 0, 31) + 1) as f64;
    let m = match (s.num("7zip.methode", 0, 3), pack) {
        (2, _) => dict.unwrap_or(16.0) + 2.0,
        (3, true) => 10.0 * threads,
        (3, false) => 7.0,
        (_, true) => dict.unwrap_or(64.0) * 10.5 + 10.0,
        (_, false) => dict.unwrap_or(64.0) + 2.0,
    };
    Some(format!("{} MB", m.round() as u64))
}

/// An error text for the pack window, in the language of the settings.
fn fail<T>(de: bool, a: &str, b: &str) -> Result<T, String> {
    Err(tr(de, a, b).to_string())
}

/// True for a folder; a link is not followed.
fn is_folder(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_ok_and(|m| m.is_dir())
}

/// The password the packing takes: none unless the archive is encrypted.
fn pack_pass(de: bool, d: &Draft, plain: bool) -> Result<String, String> {
    match d.lock {
        false => Ok(String::new()),
        true if plain => fail(de, "Dieses Format kennt keine Passwörter.", "This format has no passwords."),
        true if d.pass[0].is_empty() => fail(de, "Bitte ein Passwort eingeben.", "Please type a password."),
        true if d.pass[0] != d.pass[1] => {
            fail(de, "Die beiden Passwörter sind verschieden.", "The two passwords differ.")
        }
        true => Ok(d.pass[0].clone()),
    }
}

/// The size of each part in MB; 0 for one archive.
fn pack_volume(de: bool, d: &Draft, plain: bool) -> Result<u64, String> {
    match (d.multi, d.size.trim().parse::<u64>().ok().filter(|v| *v > 0)) {
        (false, _) => Ok(0),
        (true, _) if plain => {
            fail(de, "Dieses Format kennt keine Archive in Teilen.", "This format has no archives in parts.")
        }
        (true, Some(v)) => Ok(v),
        (true, None) => fail(de, "Bitte die Größe je Teil in MB angeben.", "Please give the size per part in MB."),
    }
}

/// The format must suit the options: self-extracting archives and single-file GZ.
fn pack_kind_ok(de: bool, d: &Draft, kind: Kind, srcs: &[PathBuf]) -> Result<(), String> {
    if d.sfx && !matches!(kind, Kind::Seven | Kind::Rar | Kind::Arj | Kind::Ace) {
        return fail(
            de,
            "Selbstentpackende Archive gibt es hier nur mit 7-ZIP, RAR, ARJ oder ACE (externer Packer).",
            "Self-extracting archives are made with 7-ZIP, RAR, ARJ or ACE only (external packer).",
        );
    }
    if kind == Kind::Gz && !d.separate && (srcs.len() != 1 || is_folder(&srcs[0])) {
        return fail(
            de,
            "GZ packt genau eine Datei. Für mehrere: TGZ, oder separate Archive.",
            "GZ packs exactly one file. For several: TGZ, or separate archives.",
        );
    }
    Ok(())
}

/// Separate archives: one per chosen file or folder, named after it, with the ending typed.
fn separate_reqs(
    req: &dyn Fn(PathBuf, Vec<PathBuf>) -> pack::Req,
    arc: &Path,
    name: &str,
    slot: usize,
    srcs: Vec<PathBuf>,
) -> Vec<(pack::Req, String)> {
    let end = match &name[stem_of(name).len()..] {
        "" => format!(".{}", KINDS[slot].2),
        e => e.to_string(),
    };
    srcs.into_iter()
        .map(|s| {
            let n = s.file_name().unwrap_or_default().to_string_lossy().into_owned();
            let stem = if is_folder(&s) { n.as_str() } else { mech::split_name(&n).0 };
            let target = arc.with_file_name(format!("{stem}{end}"));
            (req(target, vec![s]), String::new())
        })
        .collect()
}

/// The settings page of a packer's own configuration.
fn conf_page_of(kind: usize) -> &'static str {
    match KINDS[kind].3 {
        Kind::Zip => "zip",
        Kind::Seven => "7zip",
        _ => "packer",
    }
}

/// The left column of the pack window: the target, the options and the encryption.
fn pack_left(ui: &mut egui::Ui, d: &mut Draft, de: bool) {
    ui.set_width(400.0);
    ui.label(format!(
        "{} {} {}",
        tr(de, "Packen von", "Pack"),
        d.srcs.len(),
        tr(de, "Datei(en)/Verzeichnis(sen) nach", "file(s)/folder(s) to")
    ));
    let te = ui.add(egui::TextEdit::singleline(&mut d.target).desired_width(390.0));
    if std::mem::take(&mut d.fresh) {
        te.request_focus();
        preselect(ui.ctx(), te.id, d.target.chars().count());
    }
    ui.checkbox(
        &mut d.paths,
        tr(de, "Ordner der Dateien im Archiv festhalten", "Keep the folders of the files in the archive"),
    );
    ui.checkbox(&mut d.recurse, tr(de, "Unterordner mit einpacken", "Pack subfolders as well"));
    ui.checkbox(
        &mut d.multi,
        tr(de, "In Teile zerlegen (ZIP, 7z, ARJ, RAR, ACE)", "Split into parts (ZIP, 7z, ARJ, RAR, ACE)"),
    );
    if d.multi {
        ui.horizontal(|ui| {
            ui.add_space(18.0);
            ui.label(tr(de, "Größe je Teil (MB):", "Size per part (MB):"));
            ui.add(egui::TextEdit::singleline(&mut d.size).char_limit(9).desired_width(70.0));
        });
    }
    ui.checkbox(&mut d.mv, tr(de, "Dateien danach löschen", "Delete the files afterwards"));
    ui.checkbox(&mut d.sfx, tr(de, "Als Programm, das sich selbst entpackt", "As a program that unpacks itself"));
    ui.checkbox(
        &mut d.separate,
        tr(de, "Für jede markierte Datei ein eigenes Archiv", "One archive for each marked file"),
    );
    ui.horizontal(|ui| {
        ui.add_space(18.0);
        let label = tr(de, "Vom markierten Ordner nur den Inhalt packen", "Of a marked folder pack only what is in it");
        ui.add_enabled(d.separate, egui::Checkbox::new(&mut d.nobase, label));
    });
    ui.checkbox(&mut d.lock, tr(de, "Verschlüsseln", "Encrypt"));
    if d.lock {
        egui::Grid::new("pack_pass").num_columns(2).show(ui, |ui| {
            for (n, l) in [tr(de, "Passwort:", "Password:"), tr(de, "Wiederholen:", "Repeat:")].into_iter().enumerate()
            {
                ui.label(l);
                ui.add(egui::TextEdit::singleline(&mut d.pass[n]).password(true).desired_width(240.0));
                ui.end_row();
            }
        });
    }
}

/// The right column of the pack window: the compression level and the packer choice.
fn pack_right(ui: &mut egui::Ui, d: &mut Draft, de: bool, picked: &mut Option<usize>, conf: &mut bool) {
    ui.horizontal(|ui| {
        ui.label(tr(de, "Kompressionsrate:", "Compression level:"));
        egui::ComboBox::from_id_salt("pack_level").width(44.0).selected_text(d.level.to_string()).show_ui(ui, |ui| {
            for l in 0..=9u8 {
                ui.selectable_value(&mut d.level, l, l.to_string());
            }
        });
    });
    ui.group(|ui| {
        ui.label("Packer");
        egui::Grid::new("pack_kinds").num_columns(3).show(ui, |ui| {
            for (n, k) in KINDS.iter().enumerate() {
                if ui.radio(d.kind == n, k.0).clicked() {
                    *picked = Some(n);
                }
                if n % 3 == 2 {
                    ui.end_row();
                }
            }
        });
        ui.label(tr(de, "* braucht externen Packer", "* needs external packer"));
        *conf = ui.button(tr(de, "konfigurieren", "configure")).clicked();
    });
}

/// The button row of the pack window: OK, the tree, cancel and help.
fn pack_buttons(ui: &mut egui::Ui, d: &mut Draft, de: bool, go: &mut bool, tree: &mut bool, keep: &mut bool) {
    *go |= ui.button("   OK   ").clicked();
    *tree = ui.button(tr(de, "Verzeichnisbaum", "Tree")).clicked();
    *keep &= !ui.button(tr(de, "Abbrechen", "Cancel")).clicked();
    if ui.button(tr(de, "Hilfe", "Help")).clicked() {
        d.note = tr(
            de,
            "Das Ziel nennt vorn den Packer (zip:, tgz:, 7z: ...) und dann das Archiv. ZIP, TAR, GZ, TGZ und 7-ZIP packt Twin Panel selbst; die Formate mit * brauchen ihr Programm aus den Einstellungen. Ein ZIP-Archiv, das es schon gibt, nimmt die Dateien dazu.",
            "The target names the packer first (zip:, tgz:, 7z: ...), then the archive. Twin Panel packs ZIP, TAR, GZ, TGZ and 7-ZIP itself; the formats with * need their program from the settings. A ZIP archive that exists already takes the files in.",
        )
        .into();
    }
}

impl App {
    pub fn pack_conf(&self) -> pack::Conf {
        conf_of(&self.set, self.shot.is_some())
    }

    /// Runs `f` once `arc` can be listed: an archive of another format is converted first, a
    /// locked one asks for its password.
    pub fn arc_then(&mut self, arc: PathBuf, f: impl FnOnce(&mut App) + Send + 'static) {
        self.arc_try(arc, None, Box::new(f))
    }

    fn arc_try(&mut self, arc: PathBuf, pw: Option<String>, f: Then) {
        let de = self.de;
        let conf = self.pack_conf();
        if pw.is_none() && pack::ready(&arc, &conf) {
            return match fsops::zip_locked(&arc) {
                true => self.dlg = Dlg::Pass { arc, text: String::new(), bad: String::new(), then: Some(f) },
                false => f(self),
            };
        }
        self.spawn(tr(de, "Archiv lesen", "Reading archive"), move |stop, note| {
            let wrong = tr(de, "Das Passwort stimmt nicht.", "The password is wrong.");
            if let Some(pw) = &pw {
                if pack::ready(&arc, &conf) {
                    // a ZIP file: the password is tried on its first locked file
                    return match fsops::zip_pass_ok(&arc, pw) {
                        true => {
                            pack::pass_set(&arc, pw);
                            Out::Then(f)
                        }
                        false => ask_pass(arc, wrong.into(), f),
                    };
                }
                pack::pass_set(&arc, pw);
            }
            match pack::prepare(&arc, &conf, stop, note) {
                Ok(_) => Out::Then(f),
                Err(e) if pack::wants_pass(&e) => ask_pass(arc, String::new(), f),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => extra::fail(e),
                Err(e) if e.kind() == io::ErrorKind::NotFound => Out::Err(no_prog(de, &e)),
                // a packer program does not say why it failed: with a password typed, that is the first guess
                Err(e) if pw.is_some() => ask_pass(arc, format!("{wrong}\n{e}"), f),
                Err(e) => Out::Err(format!("{}\n{e}", arc.display())),
            }
        });
    }

    /// Alt+F5, Alt+Shift+F5, and F5/F6 towards an archive: the pack window.
    pub fn pack_open(&mut self, mv: bool) {
        let (a, o) = (self.active, 1 - self.active);
        let de = self.de;
        let names = self.panels[a].targets();
        if names.is_empty() || self.in_zip() {
            return;
        }
        if self.panels[o].remote.is_some() {
            return self.info(
                "FTP",
                tr(
                    de,
                    "Das andere Fenster zeigt einen FTP-Server. Dorthin geht nur Kopieren (F5).",
                    "The other panel shows an FTP server. Only copying (F5) goes there.",
                ),
            );
        }
        let dir = self.panels[a].dir.clone();
        let (path, inside) = match self.panels[o].zip.clone() {
            Some((zip, pre)) => {
                if !adds(&zip, &self.pack_conf()) {
                    let text = tr(
                        de,
                        "In dieses Archiv kann nichts hinzugefügt werden: Hinzufügen geht nur bei ZIP-Dateien.",
                        "Nothing can be added to this archive: adding works for ZIP files only.",
                    );
                    return self.info("ZIP", text);
                }
                (zip.clone(), Some((zip, pre)))
            }
            None => {
                let stem = match names.as_slice() {
                    [one] => mech::split_name(extra::leaf(one)).0.to_string(),
                    _ => dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or("archive".into()),
                };
                (self.panels[o].dir.join(stem + ".zip"), None)
            }
        };
        self.dlg = Dlg::Pack(Box::new(Draft {
            srcs: names.iter().map(|n| dir.join(n)).collect(),
            target: format!("zip:{}", path.display()),
            kind: 0,
            inside,
            paths: true,
            recurse: true,
            multi: false,
            mv,
            sfx: false,
            separate: false,
            nobase: true,
            lock: false,
            level: self.opts.zip_level.clamp(0, 9) as u8,
            size: "100".into(),
            pass: Default::default(),
            fresh: true,
            tree: None,
            note: String::new(),
        }));
    }

    /// OK in the pack window: the packing runs it asks for. An error text keeps the window open.
    fn pack_go(&mut self, d: &Draft) -> Result<(), String> {
        let de = self.de;
        let conf = self.pack_conf();
        let (pre, rest) = split_target(d.target.trim());
        let rest = rest.trim();
        if rest.is_empty() || rest.ends_with(['/', '\\']) {
            return fail(de, "Bitte einen Namen für das Archiv angeben.", "Please name the archive.");
        }
        let slot = pre.unwrap_or(d.kind);
        let mut arc = self.panels[self.active].dir.join(rest);
        let mut name = arc.file_name().unwrap_or_default().to_string_lossy().into_owned();
        if !name.contains('.') {
            name = format!("{name}.{}", KINDS[slot].2);
            arc.set_file_name(&name);
        }
        let kind = match pre {
            Some(n) => KINDS[n].3,
            None => conf.kind(&name).unwrap_or(KINDS[slot].3),
        };
        // a folder that is not packed must not be moved either
        let srcs: Vec<PathBuf> = d.srcs.iter().filter(|s| d.recurse || !is_folder(s)).cloned().collect();
        if srcs.is_empty() {
            return fail(
                de,
                "Nichts zu packen: Ordner werden nur mit \"Unterverzeichnisse rekursiv speichern\" gepackt.",
                "Nothing to pack: folders are only packed with \"Recursively pack subdirectories\".",
            );
        }
        let plain = matches!(kind, Kind::Tar | Kind::Gz | Kind::Tgz | Kind::Lha | Kind::Uc2);
        let pass = pack_pass(de, d, plain)?;
        let volume = pack_volume(de, d, plain)?;
        pack_kind_ok(de, d, kind, &srcs)?;
        let prefix = match &d.inside {
            Some((z, pre)) if *z == arc => pre.clone(),
            _ => String::new(),
        };
        let req = |arc: PathBuf, srcs: Vec<PathBuf>| pack::Req {
            kind,
            arc,
            srcs,
            paths: d.paths,
            recurse: d.recurse,
            nobase: d.separate && d.nobase,
            level: d.level.min(9),
            pass: pass.clone(),
            volume,
            sfx: d.sfx,
            mv: d.mv,
        };
        let mut q =
            if d.separate { separate_reqs(&req, &arc, &name, slot, srcs) } else { vec![(req(arc, srcs), prefix)] };
        q.reverse();
        self.x.packq = q;
        self.x.pack_names = None;
        self.pack_next();
        Ok(())
    }

    /// Starts the next packing run that waits; each run comes back here when it is done.
    pub fn pack_next(&mut self) {
        let Some((req, prefix)) = self.x.packq.pop() else {
            return;
        };
        let conf = self.pack_conf();
        let route = pack::route(&req, &conf);
        if route != pack::Route::Zip {
            // an own writer leaves the files where they are, and so does a packer of the table
            let own = route == pack::Route::Own || matches!(req.kind, Kind::Row(_));
            return self.pack_external(req, conf, own);
        }
        let items = pack::items(&req.srcs, req.paths, req.recurse, req.nobase, conf.short_zip);
        let names = match (self.set.num("zip.unicode", 0, 6), self.x.pack_names) {
            (0, Some(n)) => n,
            (0, None) if items.iter().all(|i| fsops::dos_name(&i.1)) => 0,
            (0, None) => return self.ask_pack_names(req, prefix),
            (4, _) => 1,
            (5, _) => 2,
            (6, _) => 3,
            _ => 0,
        };
        let opt = fsops::ZipOpt {
            prefix,
            pass: req.pass.clone(),
            names,
            level: Some(req.level as i64),
            temp: conf.temp.clone(),
            newest: conf.date_newest,
            old_crypt: self.set.on("zip.altverschl"),
        };
        let title = tr(self.de, "Packen", "Pack");
        let moved = req.srcs.clone();
        match Job::pack_with(title, items, &req.arc, opt) {
            Ok(j) => {
                self.job = Some(j);
                if req.mv {
                    self.x.after = Some((req.arc, moved));
                }
            }
            Err(e) => {
                self.x.packq.clear();
                self.error(format!("{}\n{e}", req.arc.display()));
            }
        }
    }

    /// Packing with an own writer or an external packer: one run, and a move deletes the files after it.
    fn pack_external(&mut self, req: pack::Req, conf: pack::Conf, own: bool) {
        let title = tr(self.de, "Packen", "Pack");
        let moved = req.srcs.clone();
        let trash = self.opts.trash;
        self.spawn(title, move |stop, note| match pack::pack(&req, &conf, stop, note) {
            Ok(()) => Out::Then(Box::new(move |app: &mut App| {
                if req.mv && own {
                    app.job = Some(Job::delete(tr(app.de, "Löschen", "Delete"), moved, trash));
                } else {
                    app.reload();
                    app.pack_next();
                }
            })),
            Err(e) => Out::Then(Box::new(move |app: &mut App| {
                app.x.packq.clear();
                app.reload();
                if e.kind() != io::ErrorKind::Interrupted {
                    app.error(pack_err(app.de, &req.arc, &e));
                }
            })),
        });
    }

    /// Asks for the file name encoding of a ZIP run; the question owns the runs that wait.
    fn ask_pack_names(&mut self, req: pack::Req, prefix: String) {
        let de = self.de;
        // closing the question drops all the runs that wait
        let mut rest = std::mem::take(&mut self.x.packq);
        rest.push((req, prefix));
        let options = [
            tr(de, "Als UTF-8 speichern", "Save as UTF-8"),
            tr(de, "Im Extra-Feld speichern", "Save in the extra field"),
            tr(de, "Fremde Zeichen durch ? ersetzen", "Replace foreign characters by ?"),
        ];
        self.dlg = Dlg::Choice {
            title: tr(de, "Unicode-Namen packen", "Pack Unicode names").into(),
            options: options.map(String::from).to_vec(),
            then: Some(Box::new(move |app: &mut App, n: usize| {
                app.x.packq = rest;
                app.x.pack_names = Some([0, 1, 3][n.min(2)]);
                app.pack_next();
            })),
        };
    }

    /// F8 inside an archive.
    pub fn arc_delete(&mut self, zip: PathBuf, pre: String, names: Vec<String>) {
        let de = self.de;
        let conf = self.pack_conf();
        if !adds(&zip, &conf) {
            let text = tr(
                de,
                "Löschen geht nur in ZIP-Dateien; dieses Archiv kann nur gelesen und entpackt werden.",
                "Deleting works in ZIP files only; this archive can only be read and unpacked.",
            );
            return self.info("ZIP", text);
        }
        let text = match names.as_slice() {
            [one] => format!("\"{one}\" {}", tr(de, "aus dem Archiv löschen?", "delete from the archive?")),
            many => format!(
                "{} {}",
                many.len(),
                tr(de, "Dateien/Verzeichnisse aus dem Archiv löschen?", "files/folders: delete from the archive?")
            ),
        };
        let title = tr(de, "Löschen", "Delete");
        let full: Vec<String> = names.iter().map(|n| format!("{pre}{}", n.replace('\\', "/"))).collect();
        let yes = move |app: &mut App| match Job::zip_delete(title, &zip, &full, conf.temp.clone()) {
            Ok(j) => app.job = Some(j),
            Err(e) => app.error(e),
        };
        self.dlg = Dlg::Confirm { title: title.into(), text, yes: Some(Box::new(yes)) };
    }

    /// Tests the archives one after the other (the last of `left` first) and shows what `text` gathered.
    // ponytail: an archive of another format that cannot be read at all ends the row with its
    // error; the rest stays untested
    pub fn test_arcs(&mut self, mut left: Vec<PathBuf>, text: String) {
        let de = self.de;
        let title = tr(de, "Archiv testen", "Test archive");
        let Some(z) = left.pop() else {
            return self.info(title, text.trim_end());
        };
        let conf = self.pack_conf();
        let first = z.clone();
        let run = move |app: &mut App| {
            app.spawn(title, move |stop, note| {
                if let Ok(mut n) = note.lock() {
                    *n = z.display().to_string();
                }
                let name = z.file_name().unwrap_or_default().to_string_lossy().into_owned();
                let line = match fsops::test_zip(&z, stop) {
                    Ok((n, bad)) if bad.is_empty() => {
                        format!("{name}: {n} {}\n", tr(de, "Dateien in Ordnung", "files OK"))
                    }
                    Ok((_, bad)) => {
                        format!("{name}: {} {}\n  {}\n", bad.len(), tr(de, "fehlerhaft:", "damaged:"), bad.join("\n  "))
                    }
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => return extra::fail(e),
                    Err(e) => format!("{name}: {e}\n"),
                };
                Out::Then(Box::new(move |app: &mut App| app.test_arcs(left, text + &line)))
            });
        };
        // a ZIP file that is broken is a result of the test, not a reason to stop
        match adds(&first, &conf) && !pack::ready(&first, &conf) {
            true => run(self),
            false => self.arc_then(first, run),
        }
    }

    /// The pack window; returns the settings page to open when its "configure" button was pressed.
    fn pack_window(
        &mut self,
        ctx: &egui::Context,
        d: &mut Draft,
        enter: bool,
        keep: &mut bool,
    ) -> Option<&'static str> {
        let de = self.de;
        if d.tree.is_some() {
            self.tree_step(ctx, d, enter);
            return None;
        }
        if let (Some(k), _) = split_target(&d.target) {
            d.kind = k; // a prefix typed by hand picks the packer too
        }
        let (mut go, mut picked, mut tree, mut conf) = (enter, None, false, false);
        let r = egui::Modal::new(egui::Id::unique("pack")).show(ctx, |ui| {
            ui.set_width(575.0);
            ui.strong(tr(de, "Dateien packen", "Pack files"));
            ui.horizontal_top(|ui| {
                ui.vertical(|ui| pack_left(ui, d, de));
                ui.vertical(|ui| pack_right(ui, d, de, &mut picked, &mut conf));
            });
            if !d.note.is_empty() {
                ui.label(d.note.as_str());
            }
            ui.horizontal(|ui| pack_buttons(ui, d, de, &mut go, &mut tree, keep));
        });
        *keep &= !r.should_close();
        if let Some(n) = picked {
            self.pick_kind(d, n);
        }
        if tree {
            self.open_tree(d);
            return None;
        }
        if conf {
            return Some(conf_page_of(d.kind));
        }
        if go && *keep {
            match self.pack_go(d) {
                Ok(()) => *keep = false,
                Err(e) => d.note = e,
            }
        }
        None
    }

    /// The folder tree of the pack window: its pick names the folder, the prefix and the name stay.
    fn tree_step(&mut self, ctx: &egui::Context, d: &mut Draft, enter: bool) {
        let Some(tree) = &mut d.tree else {
            return;
        };
        if let Some(pick) = self.tree_pick(ctx, tree, enter) {
            d.tree = None;
            if let Some(dir) = pick {
                let (k, rest) = split_target(&d.target);
                let to = dir.join(extra::leaf(rest));
                d.target = format!("{}:{}", KINDS[k.unwrap_or(d.kind)].1, to.display());
            }
        }
    }

    /// A packer picked in the pack window: the target takes its ending, the level its default.
    fn pick_kind(&self, d: &mut Draft, n: usize) {
        d.kind = n;
        d.target = retarget(&d.target, n);
        d.level =
            if KINDS[n].3 == Kind::Seven { seven_level(&self.set) } else { self.opts.zip_level.clamp(0, 9) as u8 };
    }

    /// The folder tree of the pack window, opened at the folder the target names.
    fn open_tree(&self, d: &mut Draft) {
        let rest = split_target(&d.target).1;
        let at = self.panels[self.active].dir.join(rest);
        d.tree = Some(Tree::new(at.parent().unwrap_or(&at), self.hidden));
    }

    /// The password window and the pack window.
    pub fn dialogs_arch(&mut self, ctx: &egui::Context, dlg: &mut Dlg, keep: &mut bool, enter: bool) {
        let de = self.de;
        let cancel_text = tr(de, "Abbrechen", "Cancel");
        let mut conf_page = None;
        match dlg {
            Dlg::Pass { arc, text, bad, then } => {
                let mut go = enter;
                let r = egui::Modal::new(egui::Id::unique("arcpass")).show(ctx, |ui| {
                    ui.set_width(420.0);
                    ui.strong(tr(de, "Passwort", "Password"));
                    ui.add(egui::Label::new(arc.display().to_string()).truncate());
                    if !bad.is_empty() {
                        ui.colored_label(RED, bad.as_str());
                    }
                    ui.label(tr(de, "Passwort für dieses Archiv:", "Password for this archive:"));
                    let te = ui.add(egui::TextEdit::singleline(text).password(true).desired_width(f32::INFINITY));
                    if ui.memory(|m| m.focused().is_none()) {
                        te.request_focus();
                    }
                    ui.horizontal(|ui| {
                        go |= ui.button("   OK   ").clicked();
                        *keep &= !ui.button(cancel_text).clicked();
                    });
                });
                *keep &= !r.should_close();
                if go && *keep {
                    *keep = false;
                    if let Some(f) = then.take() {
                        self.arc_try(arc.clone(), Some(std::mem::take(text)), f);
                    }
                }
            }
            Dlg::Pack(d) => conf_page = self.pack_window(ctx, d, enter, keep),
            _ => {}
        }
        // "configure": the settings come to the front, and the pack window is back once they close
        if let Some(page) = conf_page {
            self.x.back.push(std::mem::replace(dlg, Dlg::None));
            *keep = false;
            self.conf_open(page);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targets_follow_the_packer() {
        assert_eq!(split_target(r"zip:c:\x\a.zip"), (Some(0), r"c:\x\a.zip"));
        assert_eq!(split_target(r"TGZ:a"), (Some(8), "a"));
        assert_eq!(split_target(r"c:\x\a.zip"), (None, r"c:\x\a.zip")); // a drive, not a packer
        assert_eq!(split_target("abc:x"), (None, "abc:x"));
        assert_eq!(
            (stem_of("a.tar.gz"), stem_of("ä.ZIP"), stem_of("plain.txt"), stem_of(".zip")),
            ("a", "ä", "plain.txt", ".zip")
        );
        assert_eq!(retarget(r"zip:c:\x\a.zip", 8), r"tgz:c:\x\a.tgz");
        assert_eq!(retarget(r"tgz:c:\x\a.tgz", 4), r"7z:c:\x\a.7z");
        assert_eq!(retarget("a.b.zip", 6), "lha:a.b.lzh");
        assert_eq!(retarget("zip:dir/", 2), "tar:dir/");
    }

    #[test]
    fn the_7zip_page_becomes_switches_and_figures() {
        let mut s = conf::Settings::default();
        assert_eq!(seven_switches(&s), ["-m0=LZMA2", "-ms=16384m", "-mmt=2"]);
        assert_eq!(seven_level(&s), 6);
        let shown = mem_label;
        assert_eq!(
            (shown(&s, "7zip.mem_pack"), shown(&s, "7zip.mem_unpack"), shown(&s, "7zip.wort")),
            (Some("682 MB".into()), Some("66 MB".into()), None)
        );
        assert_eq!(shown(&s, "7zip.hinweis"), None); // the own packer is on: the line shows as it is
        for (k, v) in [
            ("7zip.methode", "2"),
            ("7zip.woerterbuch", "1"),
            ("7zip.wort", "8"),
            ("7zip.solides_archiv_erstellen", "0"),
            ("7zip.threads", "0"),
            ("7zip.parameter", "-bd \"-x!a b\""),
            ("7zip.7_zip_kompression", "3"),
            ("7zip.rate_wert", "4"),
            ("7zip.benutze_internen_7", "0"),
        ] {
            s.set(k, v);
        }
        assert_eq!(seven_switches(&s), ["-m0=PPMd:mem=64k:o=32", "-ms=off", "-mmt=1", "-bd", "-x!a b"]);
        assert_eq!(
            (seven_level(&s), shown(&s, "7zip.mem_pack"), shown(&s, "7zip.hinweis")),
            (4, Some("2 MB".into()), Some(String::new()))
        );
        s.set_free("packers.0", "xyz\tc:\\p.exe\tx %A %D");
        let c = conf_of(&s, true);
        assert_eq!(
            (c.rows.clone(), c.kind("a.XYZ")),
            (vec![["xyz", "c:\\p.exe", "x %A %D", ""].map(String::from)], Some(Kind::Row(0)))
        );
        assert!(c.rig && c.temp.is_none() && !c.own_pack[1] && c.own == [true; 4] && c.seven_how == 2);
    }
}
