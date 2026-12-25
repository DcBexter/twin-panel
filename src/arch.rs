//! Archives in the window: the pack dialog, passwords, entering, testing and changing archives,
//! and what the three packer pages of the settings mean for `pack`.
use super::{
    arcwin, cmds, conf, conf_data, egui, extra, fsops, mech, more, pack, preselect, tr, wire, App, Dlg, Job, Out, Path,
    PathBuf, Tree,
};
use crate::arcedit::Clash;
use crate::raw::{self, At, Raw};
use pack::Kind;
use rust_bausteine::look::step;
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
    /// 7z: the password locks the names too; ZIP: the old, weak way to lock
    pub hide: bool,
    pub old_crypt: bool,
    /// a move out of another archive: what leaves that one afterwards
    pub gone: Gone,
    pub level: u8,
    /// from a command: what becomes of files the archive already has, and switches for 7-Zip itself
    pub clash: Clash,
    pub more: Vec<String>,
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
pub fn stem_of(name: &str) -> &str {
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

/// The settings with the programs, in the order of `pack::Conf::progs`.
const PROGS: [&str; 8] = [
    "packer.arj",
    "packer.lha",
    "packer.rar",
    "packer.uc2",
    "packer.ace",
    "zip.packer",
    "zip.entpacker",
    "7zip.packer",
];

/// What the settings say about archives. `rig`: see `pack::Conf::rig`.
pub fn conf_of(s: &conf::Settings, rig: bool) -> pack::Conf {
    let prog = |k: &str| wire::expand(s.get(k).trim());
    let other_temp = s.get("zip.verzeichnis_fuer_temporaere") == "1";
    pack::Conf {
        progs: PROGS.map(prog),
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
        rig,
    }
}

/// The program that makes archives of a format nothing else can make.
fn maker(i: usize) -> Option<&'static str> {
    let win = cfg!(windows);
    Some(match i {
        pack::ARJ => "ARJ",
        pack::LHA => "LHA",
        pack::RAR if win => "WinRAR",
        pack::RAR => "RAR",
        pack::UC2 => "UltraCompressor II",
        pack::ACE if win => "WinAce",
        pack::ACE => "unace",
        _ => return None,
    })
}

/// What the text below hangs on, for the field of a program; None for all other fields.
pub fn prog_asked(set: &conf::Settings, key: &str) -> Option<String> {
    PROGS.contains(&key).then(|| {
        let c = conf_of(set, false);
        format!("{:?}{:?}{}", c.own, c.own_pack, set.get(key))
    })
}

/// What stands below the field of a program that is not installed: what does not work now, and what helps.
pub fn prog_hint(set: &conf::Settings, key: &str, de: bool) -> Option<String> {
    let i = PROGS.iter().position(|k| *k == key)?;
    let c = conf_of(set, false);
    let own = [pack::ZIP, pack::UNZIP, pack::SEVEN].iter().position(|k| *k == i);
    if own.is_some_and(|n| [c.own_pack[0], c.own[3], c.own_pack[1]][n]) || !c.lacks(i) {
        return None;
    }
    let lack = match c.progs[i].as_str() {
        "" => tr(de, "Kein Programm eingetragen.", "No program is set.").to_string(),
        p => format!("{p} {}", tr(de, "wurde nicht gefunden.", "was not found.")),
    };
    let Some(maker) = maker(i) else {
        let (german, english) = match i {
            pack::UNZIP => ("Twin Panel entpackt selbst", "Twin Panel unpacks by itself"),
            _ => ("Twin Panel packt selbst", "Twin Panel packs by itself"),
        };
        let text = tr(de, "Ein anderes Programm wählen oder ankreuzen:", "Choose another program, or tick:");
        return Some(format!("{lack} {text} {}", tr(de, german, english)));
    };
    let name = ["ARJ", "LHA", "RAR", "UC2", "ACE"][i];
    let opens = c.own.get(i).is_some_and(|on| *on) && i <= pack::RAR;
    let rest = match (opens, de) {
        (true, true) => format!("{name}-Archive lassen sich öffnen, aber nur mit {maker} erstellen"),
        (true, false) => format!("{name} archives can be opened, but only {maker} makes them"),
        (false, true) => format!("{name}-Archive brauchen {maker}"),
        (false, false) => format!("{name} archives need {maker}"),
    };
    let not = match i {
        pack::RAR => tr(de, ", nicht 7-Zip oder NanaZip", ", not 7-Zip or NanaZip"),
        _ => "",
    };
    Some(format!("{lack} {rest}{not}."))
}

/// What to install for a format whose program is missing.
fn package(kind: Option<Kind>) -> &'static str {
    match kind {
        _ if cfg!(windows) => "7-Zip, WinRAR",
        Some(Kind::Rar) => "unrar, rar, 7zip-rar",
        Some(Kind::Arj) => "arj, 7zip",
        Some(Kind::Lha) => "lhasa, 7zip",
        Some(Kind::Ace) => "unace",
        _ => "7zip, libarchive-tools",
    }
}

fn no_prog(de: bool, packages: &str, e: &io::Error) -> String {
    let text = tr(
        de,
        "Für dieses Format fehlt ein Packprogramm. Eines davon installieren, oder ein anderes unter Einstellungen, Seite \"Archive\", eintragen:",
        "A packer program is missing for this format. Install one of these, or name another one in the settings, page \"Archives\":",
    );
    format!("{text}\n{packages}\n({e})")
}

fn pack_err(de: bool, req: &pack::Req, e: &io::Error) -> String {
    let text = match e.kind() {
        io::ErrorKind::ResourceBusy => return arcwin::change_err(de, &req.arc, e),
        io::ErrorKind::NotFound if !req.kind.is_own() || req.volume > 0 || req.sfx => {
            let i = match req.kind {
                Kind::Arj => pack::ARJ,
                Kind::Lha => pack::LHA,
                Kind::Rar => pack::RAR,
                Kind::Uc2 => pack::UC2,
                Kind::Ace => pack::ACE,
                _ => pack::SEVEN,
            };
            return no_prog(de, maker(i).unwrap_or(package(Some(req.kind))), e);
        }
        io::ErrorKind::Unsupported => tr(
            de,
            "Dieses Format oder dieses Archiv kann hier nur gelesen werden, oder dem Packer fehlen die Angaben zum Packen.",
            "This format or this archive can only be read here, or the packer lacks its arguments for packing.",
        ),
        _ => "",
    };
    format!("{}\n{text}\n{e}", req.arc.display()).replace("\n\n", "\n")
}

/// The window asks for the archive's password and tries again with it.
pub fn ask_pass(arc: PathBuf, bad: &str, f: Then) -> Out {
    let bad = bad.to_string();
    Out::Then(Box::new(move |app: &mut App| app.pass_window(arc, bad, f)))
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

/// The format must suit the options: self-extracting archives, and formats that hold one file.
fn pack_kind_ok(de: bool, d: &Draft, kind: Kind, srcs: &[PathBuf]) -> Result<(), String> {
    if d.sfx && !matches!(kind, Kind::Seven | Kind::Rar | Kind::Arj | Kind::Ace) {
        return fail(
            de,
            "Selbstentpackende Archive gibt es hier nur mit 7-ZIP, RAR, ARJ oder ACE (externer Packer).",
            "Self-extracting archives are made with 7-ZIP, RAR, ARJ or ACE only (external packer).",
        );
    }
    if kind.is_single() && !d.separate && (srcs.len() != 1 || is_folder(&srcs[0])) {
        return fail(
            de,
            "Dieses Format hält genau eine Datei. Für mehrere: eines mit TAR, oder separate Archive.",
            "This format holds exactly one file. For several: one with TAR, or separate archives.",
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
) -> Vec<pack::Req> {
    let end = match &name[stem_of(name).len()..] {
        "" => format!(".{}", KINDS[slot].2),
        e => e.to_string(),
    };
    srcs.into_iter()
        .map(|s| {
            let n = s.file_name().unwrap_or_default().text();
            let stem = if is_folder(&s) { n.as_str() } else { mech::split_name(&n).0 };
            let target = arc.with_file_name(raw::path(&format!("{stem}{end}")));
            req(target, vec![s])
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
fn pack_left(ui: &mut egui::Ui, d: &mut Draft, de: bool, packer: &pack::Conf) {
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
            ui.add_space(step::XL);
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
        ui.add_space(step::XL);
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
        match KINDS[d.kind].3 {
            Kind::Zip => ui.checkbox(
                &mut d.old_crypt,
                tr(de, "Alte Verschlüsselung (schwach, für alte Programme)", "Old encryption (weak, for old programs)"),
            ),
            Kind::Seven => ui.checkbox(&mut d.hide, tr(de, "Auch die Namen verschlüsseln", "Encrypt the names too")),
            _ => ui.label(""),
        };
        let kind = pack_target(de, Path::new(""), d, packer).map_or(KINDS[d.kind].3, |t| t.kind);
        let program = d.sfx || kind == Kind::Seven && !d.more.is_empty();
        if pack::pack_shows(kind, pack_volume(de, d, false).unwrap_or(1), program, packer) {
            pass_warning(ui, de);
        }
    }
}

/// The top of the window that asks for the password of an archive; `bad` says why the last one did not do.
fn pass_field(ui: &mut egui::Ui, de: bool, (arc, bad): (&Path, &str), text: &mut String) {
    ui.set_width(420.0);
    more::title(ui, tr(de, "Passwort", "Password"));
    ui.add(egui::Label::new(arc.display().to_string()).truncate());
    if !bad.is_empty() {
        ui.colored_label(ui.visuals().error_fg_color, bad);
    }
    ui.label(tr(de, "Passwort für dieses Archiv:", "Password for this archive:"));
    let te = ui.add(egui::TextEdit::singleline(text).password(true).desired_width(f32::INFINITY));
    if ui.memory(|m| m.focused().is_none()) {
        te.request_focus();
    }
}

/// Said before a password goes to a program that takes it in its command line only.
fn pass_warning(ui: &mut egui::Ui, de: bool) {
    let text = tr(
        de,
        "Der Packer nimmt das Passwort nur in seiner Befehlszeile an. Solange er läuft, können andere Programme auf \
         diesem Computer es lesen.",
        "The packer takes the password in its command line only. While it runs, other programs on this computer can \
         read it.",
    );
    ui.colored_label(ui.visuals().error_fg_color, text);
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
fn pack_buttons(
    ui: &mut egui::Ui,
    d: &mut Draft,
    de: bool,
    (go, queue): (&mut bool, &mut bool),
    tree: &mut bool,
    keep: &mut bool,
) {
    *go |= more::push(ui, "OK");
    *queue |= more::push(ui, tr(de, "F2 Einreihen", "F2 Queue"));
    *tree = more::push(ui, tr(de, "Verzeichnisbaum", "Folder tree"));
    *keep &= !more::push(ui, tr(de, "Abbrechen", "Cancel"));
    if more::push(ui, tr(de, "Hilfe", "Help")) {
        d.note = tr(
            de,
            "Das Ziel nennt vorn den Packer (zip:, tgz:, 7z: ...) und dann das Archiv. Die Formate ohne * packt Twin Panel selbst; die mit * brauchen ihr Programm. GZ, XZ, BZ2 und ZST halten genau eine Datei, die Formate mit TAR beliebig viele. Ein Archiv, das es schon gibt, nimmt die Dateien dazu.",
            "The target names the packer first (zip:, tgz:, 7z: ...), then the archive. Twin Panel packs the formats without * itself; those with * need their program. GZ, XZ, BZ2 and ZST hold exactly one file, the TAR formats any number. An archive that exists already takes the files in.",
        )
        .into();
    }
}

/// A ZIP file: the password is tried on its first locked file.
fn try_zip_pass(arc: PathBuf, pw: &str, wrong: &str, f: Then) -> Out {
    match fsops::zip_pass_ok(&arc, pw) {
        true => {
            pack::pass_set(&arc, pw);
            Out::Then(f)
        }
        false => ask_pass(arc, wrong, f),
    }
}

/// What comes of an archive that could not be read; `typed`: a password was given.
fn unlisted(de: bool, conf: &pack::Conf, arc: PathBuf, typed: bool, e: io::Error, f: Then) -> Out {
    let wrong = tr(de, "Das Passwort stimmt nicht.", "The password is wrong.");
    match e {
        e if pack::wants_pass(&e) => ask_pass(arc, if typed { wrong } else { "" }, f),
        e if e.kind() == io::ErrorKind::Interrupted => extra::fail(e),
        e if e.kind() == io::ErrorKind::NotFound => Out::Err(no_prog(de, package(conf.kind_at(&arc)), &e)),
        // a packer program does not say why it failed: with a password typed, that is the first guess
        e if typed => ask_pass(arc, &format!("{wrong}\n{e}"), f),
        e => Out::Err(format!("{}\n{e}", arc.display())),
    }
}

/// The archive the pack window names: its path, its file name, the row of `KINDS` and the format.
struct Target {
    arc: PathBuf,
    name: String,
    slot: usize,
    kind: Kind,
}

/// Reads the target field; a relative name lies in `dir`, one without an extension gets that of its packer.
fn pack_target(de: bool, dir: &Path, d: &Draft, conf: &pack::Conf) -> Result<Target, String> {
    let (pre, rest) = split_target(d.target.trim());
    let rest = rest.trim();
    if rest.is_empty() || rest.ends_with(['/', '\\']) {
        fail(de, "Bitte einen Namen für das Archiv angeben.", "Please name the archive.")?;
    }
    let slot = pre.unwrap_or(d.kind);
    let mut arc = dir.at(rest);
    let mut name = arc.file_name().unwrap_or_default().text();
    if !name.contains('.') {
        name = format!("{name}.{}", KINDS[slot].2);
        arc.set_file_name(raw::path(&name));
    }
    let kind = match pre {
        Some(n) => KINDS[n].3,
        None => conf.kind(&name).unwrap_or(KINDS[slot].3),
    };
    Ok(Target { arc, name, slot, kind })
}

/// The archives of the runs `q` (the last one first), for the list of the background work.
fn arc_text(q: &[pack::Req]) -> String {
    let first = q.last().map(|r| r.arc.display().to_string()).unwrap_or_default();
    if q.len() > 1 {
        format!("{first}  (+{})", q.len() - 1)
    } else {
        first
    }
}

/// What leaves the archive the files came from once the runs `q` are done.
fn leaving(de: bool, mut gone: Gone, q: &[pack::Req]) -> Result<Gone, String> {
    let same =
        |p: &Path, z: &Path| std::fs::canonicalize(p).is_ok_and(|p| std::fs::canonicalize(z).is_ok_and(|z| p == z));
    if let Some((from, _, names, _)) = &mut gone {
        if q.iter().any(|r| same(&r.arc, from)) {
            fail(de, "Quelle und Ziel sind dasselbe Archiv.", "Source and target are the same archive.")?;
        }
        // only what is packed leaves the other archive
        names.retain(|n| q.iter().any(|r| r.srcs.iter().any(|s| s.ends_with(n))));
    }
    Ok(gone)
}

/// Entries that leave an archive: the archive, the folder in it, their names; and its state when they were read.
pub type Gone = Option<(PathBuf, String, Vec<String>, extra::Stamp)>;

impl App {
    pub fn pack_conf(&self) -> pack::Conf {
        conf_of(&self.set, self.shot.is_some())
    }

    /// Asks for the password of `arc`; `bad` is what was wrong with the last one.
    fn pass_window(&mut self, arc: PathBuf, bad: String, f: Then) {
        let shows_pass = pack::unpack_shows(&arc, &self.pack_conf());
        self.dlg = Dlg::Pass { arc, text: String::new(), bad, shows_pass, then: Some(f) };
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
            return self.arc_listed(arc, f);
        }
        self.spawn(tr(de, "Archiv lesen", "Reading archive"), move |stop, note| {
            let wrong = tr(de, "Das Passwort stimmt nicht.", "The password is wrong.");
            if let Some(pw) = &pw {
                if pack::ready(&arc, &conf) {
                    return try_zip_pass(arc, pw, wrong, f);
                }
                pack::pass_set(&arc, pw);
            }
            match pack::prepare(&arc, &conf, stop, note) {
                Ok(_) => Out::Then(f),
                Err(e) => unlisted(de, &conf, arc, pw.is_some(), e, f),
            }
        });
    }

    /// Runs `f` for an archive that can be listed as it is; a locked one asks for its password first.
    fn arc_listed(&mut self, arc: PathBuf, f: Then) {
        match fsops::zip_locked(&arc) {
            true => self.pass_window(arc, String::new(), f),
            false => f(self),
        }
    }

    /// Alt+F5, Alt+Shift+F5, and F5/F6 towards an archive: the pack window.
    pub fn pack_open(&mut self, mv: bool) {
        let (a, o) = (self.active, 1 - self.active);
        let de = self.de;
        let names = self.panels[a].targets();
        if names.is_empty() || (self.panels[a].zip.is_none() && self.in_zip()) {
            return;
        }
        if self.panels[o].remote.is_some() {
            return self.info(
                "FTP",
                tr(
                    de,
                    "Das andere Fenster zeigt einen FTP-Server. Dorthin geht nur Kopieren und Verschieben (F5, F6).",
                    "The other panel shows an FTP server. Only copying and moving (F5, F6) go there.",
                ),
            );
        }
        let there = self.panels[o].zip.clone();
        if there.as_ref().is_some_and(|(z, _)| self.arc_closed(z)) {
            return;
        }
        let Some((arc, pre)) = self.panels[a].zip.clone() else {
            return self.pack_from(self.panels[a].dir.clone(), names, mv, None);
        };
        if mv && (self.arc_closed(&arc) || self.arc_shift(&names)) {
            return;
        }
        // out of an archive: by way of the temp folder
        let gone = (arc.clone(), pre, names.clone(), extra::stamp(&arc));
        let list = names.clone();
        self.arc_carry(&names, move |app, tmp| app.pack_from(tmp, list, false, mv.then_some(gone)));
    }

    /// The pack window for the names in the folder `dir`. `gone`: what leaves the archive they came from afterwards.
    fn pack_from(&mut self, dir: PathBuf, names: Vec<String>, mv: bool, gone: Gone) {
        let o = 1 - self.active;
        let (path, inside) = match self.panels[o].zip.clone() {
            Some((zip, pre)) => (zip.clone(), Some((zip, pre))),
            None => {
                let here = &self.panels[self.active];
                let from = here.zip.as_ref().map_or(&here.dir, |z| &z.0);
                let stem = match names.as_slice() {
                    [one] => mech::split_name(extra::leaf(one)).0.to_string(),
                    _ => from.file_name().map(|n| n.text()).unwrap_or("archive".into()),
                };
                (self.panels[o].dir.at(stem_of(&stem).to_string() + ".zip"), None)
            }
        };
        let conf = self.pack_conf();
        let there = inside.as_ref().and_then(|i| conf.kind_at(&i.0));
        let kind = KINDS.iter().position(|k| Some(k.3) == there).unwrap_or(0);
        self.dlg = Dlg::Pack(Box::new(Draft {
            srcs: names.iter().map(|n| dir.at(n)).collect(),
            target: format!("{}:{}", KINDS[kind].1, path.display()),
            kind,
            inside,
            paths: true,
            recurse: true,
            multi: false,
            mv,
            sfx: false,
            separate: false,
            nobase: true,
            lock: false,
            hide: conf.seven_names,
            old_crypt: self.set.on("zip.altverschl"),
            gone,
            level: self.opts.zip_level.clamp(0, 9) as u8,
            clash: Clash::Ask,
            more: vec![],
            size: "100".into(),
            pass: Default::default(),
            fresh: true,
            tree: None,
            note: String::new(),
        }));
    }

    /// OK in the pack window: the packing runs it asks for. An error text keeps the window open.
    /// `queue`: they wait for their turn in the background.
    pub fn pack_go(&mut self, d: &Draft, queue: bool) -> Result<(), String> {
        let de = self.de;
        let conf = self.pack_conf();
        let Target { arc, name, slot, kind } = pack_target(de, &self.panels[self.active].dir, d, &conf)?;
        // a folder that is not packed must not be moved either
        let srcs: Vec<PathBuf> = d.srcs.iter().filter(|s| d.recurse || !is_folder(s)).cloned().collect();
        if srcs.is_empty() {
            return fail(
                de,
                "Nichts zu packen: Ordner werden nur mit \"Unterverzeichnisse rekursiv speichern\" gepackt.",
                "Nothing to pack: folders are only packed with \"Recursively pack subdirectories\".",
            );
        }
        if d.mv && srcs.iter().any(|s| arc.starts_with(s)) {
            return fail(
                de,
                "Das Archiv liegt in dem, was danach gelöscht werden soll.",
                "The archive lies in what is to be deleted afterwards.",
            );
        }
        // the table of further packers has no place for one either
        let plain = kind.is_tar() || kind.is_single() || matches!(kind, Kind::Lha | Kind::Uc2 | Kind::Row(_));
        let pass = pack_pass(de, d, plain)?;
        let volume = pack_volume(de, d, plain)?;
        pack_kind_ok(de, d, kind, &srcs)?;
        let prefix = match &d.inside {
            Some((z, pre)) if *z == arc => pre.clone(),
            _ => String::new(),
        };
        let how = fsops::ZipOpt {
            prefix,
            pass,
            level: Some(d.level.min(9) as i64),
            hide: d.hide,
            old_crypt: d.old_crypt,
            ..self.arc_how()
        };
        let req = |arc: PathBuf, srcs: Vec<PathBuf>| pack::Req {
            kind,
            arc,
            srcs,
            paths: d.paths,
            recurse: d.recurse,
            nobase: d.separate && d.nobase,
            how: how.clone(),
            clash: d.clash,
            volume,
            sfx: d.sfx,
            mv: d.mv,
            more: d.more.clone(),
        };
        let mut q = if d.separate { separate_reqs(&req, &arc, &name, slot, srcs) } else { vec![req(arc, srcs)] };
        q.reverse();
        let gone = leaving(de, d.gone.clone(), &q)?;
        let what = arc_text(&q);
        let go = move |app: &mut App| {
            (app.x.packq, app.x.arc_gone, app.x.pack_names) = (q, gone, None);
            app.pack_next()
        };
        match queue {
            true => self.line_up(tr(de, "Packen", "Pack"), what, go),
            false => go(self),
        }
        Ok(())
    }

    /// Starts the next packing run that waits; each run comes back here when it is done.
    pub fn pack_next(&mut self) {
        self.x.free |= !self.x.packq.is_empty();
        let Some(mut req) = self.x.packq.pop() else {
            // the last one is done: a move out of another archive ends there
            if let Some(gone) = self.x.arc_gone.take() {
                self.arc_leave(gone);
            }
            return;
        };
        let conf = self.pack_conf();
        let own = pack::own_way(&req, &conf);
        if own && req.kind == Kind::Zip && self.set.num("zip.unicode", 0, 6) == 0 {
            // a folder that cannot be listed: the packing says so
            let names = pack::items(&req.srcs, req.paths, req.recurse, req.nobase, conf.short_zip).unwrap_or_default();
            req.how.names = match self.x.pack_names {
                Some(n) => n,
                None if names.iter().all(|i| fsops::dos_name(&i.1)) => 0,
                None => return self.ask_pack_names(req),
            };
        }
        if !own && req.arc.exists() && req.clash == Clash::Ask {
            return self.ask_clash(req, String::new());
        }
        self.pack_run(req, conf, own);
    }

    /// The archive, or files in it, are there already: replace, leave out, or nothing at all.
    fn ask_clash(&mut self, req: pack::Req, names: String) {
        let de = self.de;
        let mut rest = std::mem::take(&mut self.x.packq);
        let gone = self.x.arc_gone.take();
        let mut options = vec![tr(de, "Ersetzen", "Replace")];
        // what was left out must not be deleted as if it were packed
        if !req.mv && gone.is_none() && !names.is_empty() {
            options.push(tr(
                de,
                "Die vorhandenen behalten, den Rest packen",
                "Keep those that are there, pack the rest",
            ));
        }
        let mut title = if names.is_empty() {
            tr(
                de,
                "Das Archiv gibt es schon. Der Packer ersetzt darin gleiche Namen:",
                "The archive exists. The packer replaces equal names in it:",
            )
        } else {
            tr(de, "Das gibt es im Archiv schon:", "The archive has these already:")
        }
        .to_string();
        let lines: Vec<&str> = if names.is_empty() { vec![] } else { names.lines().collect() };
        title += &lines.iter().take(12).map(|l| format!("\n{l}")).collect::<String>();
        match lines.len() {
            0 => title += &format!("\n{}", req.arc.display()),
            n if n > 12 => title += &format!("\n... (+{})", n - 12),
            _ => {}
        }
        self.choose(&title, options.into_iter().map(String::from).collect(), move |app, n| {
            rest.push(pack::Req { clash: [Clash::Replace, Clash::Skip][n.min(1)], ..req });
            app.x.packq = rest;
            app.x.arc_gone = gone;
            app.pack_next();
        });
    }

    /// One packing run beside the window; a move deletes the files after it.
    fn pack_run(&mut self, req: pack::Req, conf: pack::Conf, own: bool) {
        let title = tr(self.de, "Packen", "Pack");
        let (trash, seen) = (self.opts.trash, self.arc_seen(&req.arc));
        let t0 = std::time::Instant::now();
        self.spawn(title, move |stop, note| {
            let before = if req.mv { pack::seen(&req.srcs) } else { Ok(vec![]) };
            let (res, before) = match before {
                Ok(b) => (pack::pack(&req, &conf, stop, note), b),
                Err(e) => (Err(e), vec![]),
            };
            let res = res.and_then(|()| {
                if own {
                    arcwin::write_up((&req.arc, seen), &conf, &req.how, stop, note)
                } else {
                    Ok(())
                }
            });
            Out::Then(Box::new(move |app: &mut App| app.pack_done((req, conf, own), (res, before), trash, t0)))
        });
    }

    /// After a packing run: the move deletes, the next run starts, or a question or a message comes up.
    fn pack_done(
        &mut self,
        (req, conf, own): (pack::Req, pack::Conf, bool),
        (res, before): (io::Result<()>, Vec<pack::Seen>),
        trash: bool,
        t0: std::time::Instant,
    ) {
        // a packer of the table leaves the files where they are, as the own way does
        let stay = own || matches!(req.kind, Kind::Row(_));
        match res {
            // what was changed or added since is not in the archive, or not as it is now
            Ok(()) if req.mv && stay && pack::seen(&req.srcs).ok().as_ref() != Some(&before) => {
                self.x.packq.clear();
                self.reload();
                let text = tr(
                    self.de,
                    "Gepackt, aber nicht gelöscht: Die Dateien haben sich während des Packens geändert.",
                    "Packed, but not deleted: the files changed while they were packed.",
                );
                self.error(format!("{text}\n{}", req.arc.display()))
            }
            Ok(()) if req.mv && stay => self.job = Some(Job::delete(tr(self.de, "Löschen", "Delete"), req.srcs, trash)),
            Ok(()) => {
                self.reload();
                if self.x.packq.is_empty() {
                    self.end_sound(3, false, t0.elapsed().as_secs_f32());
                }
                self.pack_next();
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists && req.clash == Clash::Ask => {
                self.ask_clash(req, e.to_string())
            }
            Err(e) if pack::wants_pass(&e) => {
                let arc = req.arc.clone();
                let again = move |app: &mut App| app.pack_run(req, conf, own);
                self.pass_window(arc, String::new(), Box::new(again));
            }
            Err(e) => {
                self.x.packq.clear();
                self.x.arc_gone = None;
                self.reload();
                if e.kind() != io::ErrorKind::Interrupted {
                    self.end_sound(3, true, t0.elapsed().as_secs_f32());
                    self.error(pack_err(self.de, &req, &e));
                }
            }
        }
    }

    /// Asks for the file name encoding of a ZIP run; the question owns the runs that wait.
    fn ask_pack_names(&mut self, req: pack::Req) {
        let de = self.de;
        // closing the question drops all the runs that wait
        let mut rest = std::mem::take(&mut self.x.packq);
        rest.push(req);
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
        if self.arc_closed(&zip) {
            return;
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
        let yes = move |app: &mut App| app.arc_remove(zip, &pre, &names);
        self.dlg = Dlg::Confirm { title: title.into(), text, yes: Some(Box::new(yes)) };
    }

    /// Tests the archives one after the other (the last of `left` first) and shows what `text` gathered.
    pub fn test_arcs(&mut self, mut left: Vec<PathBuf>, text: String) {
        let de = self.de;
        let title = tr(de, "Archiv testen", "Test archive");
        let Some(z) = left.pop() else {
            return self.info(title, text.trim_end());
        };
        let conf = self.pack_conf();
        self.x.free = true;
        self.spawn(title, move |stop, note| {
            extra::say(note, z.display());
            let name = arcwin::shown(&z);
            let line = match pack::prepare(&z, &conf, stop, note).and_then(|_| fsops::test_zip(&z, stop)) {
                Ok((n, bad)) if bad.is_empty() => {
                    format!("{name}: {n} {}\n", tr(de, "Dateien in Ordnung", "files OK"))
                }
                Ok((_, bad)) => {
                    format!("{name}: {} {}\n  {}\n", bad.len(), tr(de, "fehlerhaft:", "damaged:"), bad.join("\n  "))
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => return extra::fail(e),
                Err(e) if pack::wants_pass(&e) => {
                    let again = z.clone();
                    let go = move |app: &mut App| {
                        left.push(z);
                        app.test_arcs(left, text)
                    };
                    return ask_pass(again, "", Box::new(go));
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    format!("{name}: {}\n", no_prog(de, package(conf.kind_at(&z)), &e))
                }
                Err(e) => format!("{name}: {e}\n"),
            };
            Out::Then(Box::new(move |app: &mut App| app.test_arcs(left, text + &line)))
        });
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
        let mut queue = ctx.input(|i| i.key_pressed(egui::Key::F2));
        let packer = self.pack_conf();
        let r = more::modal(ctx, "pack").show(ctx, |ui| {
            ui.set_width(575.0);
            more::title(ui, tr(de, "Dateien packen", "Pack files"));
            ui.horizontal_top(|ui| {
                ui.vertical(|ui| pack_left(ui, d, de, &packer));
                ui.vertical(|ui| pack_right(ui, d, de, &mut picked, &mut conf));
            });
            if !d.note.is_empty() {
                ui.label(d.note.as_str());
            }
            more::buttons(ui, |ui| pack_buttons(ui, d, de, (&mut go, &mut queue), &mut tree, keep));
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
        if (go || queue) && *keep {
            match self.pack_go(d, queue) {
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
                let to = dir.at(extra::leaf(rest));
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
        let at = self.panels[self.active].dir.at(rest);
        d.tree = Some(Tree::new(at.parent().unwrap_or(&at), self.hidden));
    }

    /// The password window and the pack window.
    pub fn dialogs_arch(&mut self, ctx: &egui::Context, dlg: &mut Dlg, keep: &mut bool, enter: bool) {
        let de = self.de;
        let cancel_text = tr(de, "Abbrechen", "Cancel");
        let mut conf_page = None;
        match dlg {
            Dlg::Pass { arc, text, bad, shows_pass, then } => {
                let mut go = enter;
                let r = more::modal(ctx, "arcpass").show(ctx, |ui| {
                    pass_field(ui, de, (arc, bad), text);
                    if *shows_pass {
                        pass_warning(ui, de);
                    }
                    more::buttons(ui, |ui| {
                        go |= more::push(ui, "OK");
                        *keep &= !more::push(ui, cancel_text);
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

    #[test]
    fn a_missing_program_says_what_does_not_work() {
        let mut s = conf::Settings::default();
        let dir = tempfile::tempdir().unwrap();
        let prog = dir.path().join("rar.exe");
        s.set("packer.rar", prog.display().to_string());
        let asked = prog_asked(&s, "packer.rar");
        let t = prog_hint(&s, "packer.rar", true).unwrap();
        assert!(t.starts_with(&prog.display().to_string()) && t.contains("öffnen, aber nur mit"), "{t}");
        // without the own way to read them they cannot be opened either
        s.set("packer.benutze_wenn_moeglich_2", "0");
        assert!(
            prog_hint(&s, "packer.rar", false).unwrap().contains("RAR archives need")
                && asked != prog_asked(&s, "packer.rar")
        );
        std::fs::write(&prog, "").unwrap();
        assert_eq!(prog_hint(&s, "packer.rar", true), None);
        // ZIP needs none while the program packs by itself
        s.set("zip.packer", "");
        assert!(prog_hint(&s, "zip.packer", true).is_none() && prog_hint(&s, "zip.temp", true).is_none());
        s.set("zip.benutze_internen_zip", "0");
        assert!(prog_asked(&s, "zip.temp").is_none());
    }
}
