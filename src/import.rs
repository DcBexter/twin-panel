//! Takes over the settings of Total Commander: finds its files, reads them (they are never written) and turns
//! them into settings, lists and connections of this program.
//!
//! `plan` only reads and sorts by area; `App::import_apply` saves a copy of the own settings first and then takes
//! the areas ticked. What has no counterpart here is named in the report at the end.
use super::{
    address, bars, cmds, conf_path, drive_name, drivelist, egui, favs, find, form, ftp, ftpdlg, keys, more, props,
    renamer, saved, startargs, tools, tr, App, Dlg, HashMap, Out, Path, PathBuf,
};
use crate::raw::At;
use rust_bausteine::look::step;
use std::fs;

/// "1": the question at the start was answered.
const ASKED: &str = "import.gefragt";

const SET: usize = 0;
const LOOK: usize = 1;
const BARS: usize = 2;
const MENUS: usize = 3;
const KEYS: usize = 4;
const VIEWS: usize = 5;
const DIRS: usize = 6;
const FTP: usize = 7;

const AREAS: [(&str, &str); 8] = [
    ("Einstellungen", "Options"),
    ("Farben und Schriften", "Colours and fonts"),
    ("Symbolleisten und eigene Befehle", "Toolbars and your own commands"),
    ("Favoriten und Starter-Menü", "Favourites and start menu"),
    ("Tasten, Kürzel und Dateiverknüpfungen", "Keys, aliases and file associations"),
    ("Spalten, Ansichten und gespeicherte Suchen", "Columns, views and saved searches"),
    ("Ordner, Tabs und Verlauf", "Folders, tabs and history"),
    ("FTP-Verbindungen (ohne Passwörter)", "FTP connections (without passwords)"),
];

// ----- the files -----

/// A settings file: per section (in small letters) its lines in order.
#[derive(Default, Clone)]
struct Ini(HashMap<String, Vec<(String, String)>>);

/// Text of a settings file. A single line can be UTF-8 while the rest is in the system's own code page.
fn text_of(b: &[u8]) -> String {
    if let Some(w) = b.strip_prefix(&[0xFF, 0xFE]) {
        let units: Vec<u16> = w.as_chunks().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
        return String::from_utf16_lossy(&units);
    }
    let old = |l: &[u8]| super::sys::decode(0, l).unwrap_or_else(|| tools::plain_dec(l, false));
    let line = |l: &[u8]| std::str::from_utf8(l).map_or_else(|_| old(l), str::to_string);
    b.split(|c| *c == b'\n').map(line).collect::<Vec<_>>().join("\n").replace('\u{feff}', "")
}

impl Ini {
    fn parse(text: &str) -> Ini {
        let (mut all, mut sec) = (Ini::default(), String::new());
        for l in text.lines().map(str::trim).filter(|l| !l.starts_with(';')) {
            if let Some(s) = l.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
                sec = s.to_lowercase();
            } else if let Some((k, v)) = l.split_once('=') {
                all.0.entry(sec.clone()).or_default().push((k.trim().into(), v.trim().into()));
            }
        }
        all
    }

    fn read(file: &Path) -> std::io::Result<Ini> {
        // a settings file is some kilobytes; the limit keeps a wrong pick from filling the memory
        if fs::metadata(file)?.len() > 16 << 20 {
            return Err(std::io::ErrorKind::InvalidData.into());
        }
        Ok(Ini::parse(&text_of(&fs::read(file)?)))
    }

    fn sec(&self, sec: &str) -> &[(String, String)] {
        self.0.get(&sec.to_lowercase()).map_or(&[], Vec::as_slice)
    }

    fn get(&self, sec: &str, key: &str) -> Option<&str> {
        self.sec(sec).iter().find(|l| l.0.eq_ignore_ascii_case(key)).map(|l| l.1.as_str())
    }

    fn num(&self, sec: &str, key: &str) -> Option<i64> {
        self.get(sec, key)?.parse().ok()
    }

    /// The values `0=`, `1=`, … by number.
    fn list(&self, sec: &str) -> Vec<&str> {
        let mut v: Vec<_> =
            self.sec(sec).iter().filter_map(|(k, v)| Some((k.parse::<u32>().ok()?, v.as_str()))).collect();
        v.sort_by_key(|l| l.0);
        v.into_iter().map(|l| l.1).filter(|v| !v.is_empty()).collect()
    }

    /// Puts sections kept in other files in their place. Only the main file can say so.
    fn follow(&mut self, file: impl Fn(&str) -> Option<Ini>) {
        const OWN: [&str; 12] = [
            "configuration",
            "layout",
            "packer",
            "confirmation",
            "extensions",
            "associations",
            "shortcuts",
            "shortcutswin",
            "packerplugins",
            "filesystemplugins",
            "listerplugins",
            "contentplugins",
        ];
        let other = self.get("configuration", "AlternateUserIni").and_then(&file);
        let to = |i: &Ini, s: &str| i.get(s, "RedirectSection").map(str::to_string);
        for (sec, lines) in other.iter().flat_map(|o| &o.0) {
            if !OWN.contains(&sec.as_str()) && to(self, sec).is_none() {
                self.0.insert(sec.clone(), lines.clone());
            }
        }
        for sec in self.0.keys().cloned().collect::<Vec<_>>() {
            let lines = match to(self, &sec).as_deref() {
                None | Some("" | "0") => None,
                Some("1") => other.as_ref().map(|o| o.sec(&sec).to_vec()),
                Some(f) => file(f).map(|o| o.sec(&sec).to_vec()),
            };
            if let Some(lines) = lines {
                self.0.insert(sec, lines);
            }
        }
    }
}

/// Where the paths of the file lead on this computer.
struct Places {
    /// the folder of the settings file
    dir: PathBuf,
    ini: PathBuf,
    install: String,
    /// the folder with `drive_c` when the file belongs to a Windows program under Wine
    wine: Option<PathBuf>,
}

impl Places {
    fn new(ini: &Path) -> Places {
        let wine = ini.ancestors().find(|a| a.file_name().is_some_and(|n| n == "drive_c")).and_then(Path::parent);
        Places {
            dir: ini.parent().unwrap_or(Path::new(".")).to_path_buf(),
            ini: ini.to_path_buf(),
            install: String::new(),
            wine: wine.filter(|_| !cfg!(windows)).map(Path::to_path_buf),
        }
    }

    /// The program's own variables filled in; a folder of a Windows program under Wine at its place in this system.
    fn put(&self, s: &str) -> String {
        let mut s = s.to_string();
        let ini = self.ini.to_string_lossy();
        for (name, v) in [("%commander_path%", self.install.as_str()), ("%commander_ini%", &ini)] {
            while let Some(at) = Some(s.to_ascii_lowercase()).and_then(|l| l.find(name)).filter(|_| !v.is_empty()) {
                s.replace_range(at..at + name.len(), v);
            }
        }
        match &self.wine {
            Some(w) => wine_path(w, &s),
            None => s,
        }
    }

    fn file(&self, name: &str) -> PathBuf {
        let p = PathBuf::from(address::expand(&self.put(name.trim().trim_matches('"'))));
        if p.is_absolute() {
            p
        } else {
            self.dir.join(p)
        }
    }
}

/// `C:\a\b` inside a text as the path the Wine folder `root` keeps it under.
fn wine_path(root: &Path, s: &str) -> String {
    let is = |b: &[u8], i: usize| {
        b[i].is_ascii_alphabetic()
            && b.get(i + 1) == Some(&b':')
            && matches!(b.get(i + 2), Some(b'\\' | b'/'))
            && (i == 0 || !b[i - 1].is_ascii_alphanumeric())
    };
    let Some(at) = (0..s.len()).find(|i| is(s.as_bytes(), *i)) else { return s.to_string() };
    let (head, tail) = (&s[..at], &s[at + 2..]);
    let end = tail.find(['"', '|', '\t']).unwrap_or(tail.len());
    let base = match s.as_bytes()[at].to_ascii_lowercase() {
        b'z' => String::new(),
        b'c' => root.join("drive_c").to_string_lossy().into_owned(),
        d => root.join("dosdevices").join(format!("{}:", d as char)).to_string_lossy().into_owned(),
    };
    format!("{head}{base}{}{}", tail[..end].replace('\\', "/"), wine_path(root, &tail[end..]))
}

#[cfg(windows)]
fn registry(name: &str) -> Option<String> {
    #[link(name = "advapi32")]
    extern "system" {
        fn RegGetValueW(
            key: isize,
            sub: *const u16,
            name: *const u16,
            flags: u32,
            kind: *mut u32,
            data: *mut u16,
            len: *mut u32,
        ) -> i32;
    }
    use crate::sys::wide;
    let (sub, name) = (wide("Software\\Ghisler\\Total Commander"), wide(name));
    // the user's own key, then the computer's
    [0x8000_0001u32, 0x8000_0002].into_iter().find_map(|root| {
        let mut buf = [0u16; 1024];
        let mut len = std::mem::size_of_val(&buf) as u32;
        // SAFETY: both names end with 0 and live through the call; the buffer is `len` bytes long. 2 = text only
        let r = unsafe {
            let (sub, name, buf) = (sub.as_ptr(), name.as_ptr(), buf.as_mut_ptr());
            RegGetValueW(root as i32 as isize, sub, name, 2, std::ptr::null_mut(), buf, &mut len)
        };
        let s = String::from_utf16_lossy(&buf[..buf.iter().position(|c| *c == 0)?]);
        (r == 0 && !s.is_empty()).then_some(s)
    })
}

#[cfg(not(windows))]
fn registry(_: &str) -> Option<String> {
    None
}

#[cfg(windows)]
fn places() -> Vec<PathBuf> {
    let env = |k: &str| std::env::var_os(k).map(PathBuf::from);
    let windir = env("WINDIR").unwrap_or_default();
    // a name without a folder lies in the folder of Windows
    let named = registry("IniFileName").map(|f| windir.join(address::expand(&f)));
    let roaming = env("APPDATA").map(|d| d.join("GHISLER").join("wincmd.ini"));
    let beside = registry("InstallDir").map(|d| PathBuf::from(address::expand(&d)).join("wincmd.ini"));
    [env("COMMANDER_INI"), named, roaming, beside, Some(windir.join("wincmd.ini"))].into_iter().flatten().collect()
}

/// The program can run under Wine: then its file lies in one of the folders that stand for a Windows drive.
#[cfg(not(windows))]
fn places() -> Vec<PathBuf> {
    let sub = |d: PathBuf| fs::read_dir(d).into_iter().flatten().flatten().map(|e| e.path()).take(200);
    let home = super::fsops::home().unwrap_or_default();
    let mut roots = vec![home.join(".wine")];
    roots.extend(std::env::var_os("WINEPREFIX").map(PathBuf::from));
    for d in [".local/share/wineprefixes", ".local/share/bottles/bottles", ".PlayOnLinux/wineprefix", "Games"] {
        roots.extend(sub(home.join(d)));
    }
    let mut out = vec![];
    for c in roots.into_iter().map(|r| r.join("drive_c")).filter(|c| c.is_dir()) {
        for user in sub(c.join("users")) {
            out.extend(["AppData/Roaming", "Application Data"].map(|d| user.join(d).join("GHISLER/wincmd.ini")));
        }
        out.extend(["windows", "totalcmd", "Program Files/totalcmd"].map(|d| c.join(d).join("wincmd.ini")));
    }
    out
}

/// The settings file of a Total Commander on this computer.
pub fn find() -> Option<PathBuf> {
    places().into_iter().find(|p| p.is_file())
}

// ----- what is taken over -----

enum Put {
    /// a switch or field of the settings window
    Set(String, String),
    Free(String, String),
    /// one of the colours of "farben.andere_farbe"
    Colour(u8, String),
    /// a record of a list; one with the same first field is replaced
    Rec(&'static str, Vec<String>),
    /// a view mode that shows the set of columns with this title
    ModeColumns(String, Vec<String>),
    /// an entry of the list a text field remembers
    Remember(&'static str, String),
    /// place and size of the window in pixels, and whether it fills the screen
    Window([f32; 4], bool),
    /// folders and the title of the view mode they are shown in
    Auto(Vec<String>, String),
    /// a line of the settings file
    Line(String, String),
    Button(usize, bars::Btn),
    /// an entry of the favourites (true) or the start menu
    Menu(bool, favs::Fav),
    Site(Box<ftpdlg::Entry>),
    Dir(usize, PathBuf),
    /// the list style of a side, or a set of columns by its title
    View(usize, u8),
    Tree(usize),
    Columns(usize, String),
}

struct Plan {
    de: bool,
    at: Places,
    parts: [Vec<Put>; AREAS.len()],
    /// what stays behind, by area
    lost: Vec<(usize, String)>,
}

impl Plan {
    /// Whether area `a` is ticked and holds a value `f` picks.
    fn brings(&self, on: [bool; AREAS.len()], a: usize, f: impl Fn(&Put) -> bool) -> bool {
        on[a] && self.parts[a].iter().any(f)
    }

    fn put(&mut self, area: usize, p: Put) {
        self.parts[area].push(p);
    }

    fn set(&mut self, area: usize, k: &str, v: impl ToString) {
        self.put(area, Put::Set(k.into(), v.to_string()));
    }

    fn free(&mut self, area: usize, k: &str, v: impl ToString) {
        self.put(area, Put::Free(k.into(), v.to_string()));
    }

    fn lose(&mut self, area: usize, text: String) {
        if !self.lost.iter().any(|l| l.1 == text) {
            self.lost.push((area, text));
        }
    }

    /// Names a command this program does not have.
    fn command(&mut self, area: usize, cmd: &str) -> bool {
        let word = cmd.split_whitespace().next().unwrap_or_default();
        let ok = !word.to_ascii_lowercase().starts_with("cm_") || cmds::known(word);
        if !ok {
            self.lose(area, format!("{} {word}", tr(self.de, "Befehl", "Command")));
        }
        ok
    }
}

/// Settings with the same meaning and values: `section|page|their name=our name …`.
const SAME: &str = "\
Configuration|operation|1hourdif=ignoriere_1_stunde AlwaysToRoot=beim_laufwerkswechsel_immer \
CountMarked=vor_dem_kopieren CountSpace=beim_markieren_mit Everythingforsize=everything GetDirSize=platz_auto \
MarkDirectories=auswaehlen_mit_num RenameSelOnlyName=beim_umbenennen_nur SaveCommands=alte_kommandozeilen \
Savepath=verzeichnisse Savepanels=dateianzeige_kurz_lang TrayIcon=bewege_symbol_in \
UseRubberBandSelection=gummiband_markierung
Configuration|schnellsuche|AltSearch=schnelle_suche_im QuickSearchMatchBeginning=am_anfang_name \
QuickSearchExactMatch=am_ende_letztes
Configuration|schrift|AutoSizeDialogs=dialogboxen_automatisch_an
Configuration|viewer|Editor=editor Viewer=extern
Configuration|format|CustomTimeFormat=zeitformat DirsInFooter=zeige_anzahl_verzeichnisse \
ShowAMPM=benutze_12_stunden ShowCentury=zeige_jahrhundert_an SizeStyle=groesse_liste SizeFooter=groesse_fuss
Configuration|ansicht|FileTipWindows=zeige_vollen_dateinamen Win32TipWindows=win32_artige_tipps \
OldStyleTree=immer_vollstaendigen_verzeic ShowParentDirInRoot=zeige_vaterverzeichnis_auch Small83names=alte_8_3 \
UseLongNames=lange_dateinamen_verwenden SortUpper=sortiermethode
Configuration|kopieren|UseTrash=f8_entf_loescht VerifyCopy=verifizieren_nach_dem CopyDirTimeStamp=kopiere_datum_zeit \
SamePartitions=selbe_platte CopyCompatUsbSticks=usb_speichersticks CopyDefaultMethod=standard_kopiermethode_benut \
CopyBlockSize=klein_selbes CopyBlockSizeOther=klein_anderes CopyHugeBlockSize=gross_selbes \
CopyHugeBlockSizeOther=gross_anderes CopyCompatDrives=kompat_laufwerke
Configuration|tabs|DirTabFilters=angezeigte_dateitypen_separa DirTabGotoLastVisited=strg_tab_zum \
DirTabLimit=titel_max DirTabOpenList=strg_tab_oeffnet DirTabRevert=zurueck_zum_gesperrten
Configuration|verlauf|HistoryLen=verlauf_zeigen HistoryLenStored=verlauf_max FrequentlyUsedLen=oft_zeigen \
FrequentlyUsedLenStored=oft_max HistoryMaxWidth=breite HistoryScrollTo=scrollen HistoryIcons=symbole \
HistoryThinning=verzeichnisverlauf_ausduenne SaveHistory=verlauf_beim_beenden \
ShowFrequentlyUsed=haeufig_verwendete_ordner ShowFrequentlyUsedMaxInMiddle=das_meistbenutzte_verzeichni \
ShowLastVisitedInMiddle=das_zuletzt_benutzte
Configuration|log|LogFile=datei LogKeepCount=kopien
Configuration|refresh|NoReread=nicht_lesen NoReread2=nicht_speichern WatchDirsExclude=nicht_auto
Configuration|ignorier|IgnoreListFile=datei IgnoreListFileEnabled=folgende_dateien_und
Configuration|symbole|IconOverlays=zeige_overlay_symbole ShowHiddenDimmed=gedimmte_versteckte_dateien \
ShowHiddenSystemOverlay=zeige_auf_versteckt
Configuration|miniatur|ThumbExplTypes=explorer_fuer ThumbPlgTypes=plugins_fuer ThumbIrfXnTypes=irfan_fuer \
ThumbTxtTypes=text_fuer ThumbsCopyDel=kopieren_loeschen_von ThumbsCustomFieldsEnabled=zeige_benutzerdefinierte_fel \
ThumbWidthNoCache=breite ThumbHeightNoCache=hoehe
Configuration|layout|ExecCmdLineFocused=starte_kommandozeile_nur
Layout|layout|BreadCrumbBar=anklickbare_pfadteile_brotkr ButtonBar=buttonbar ButtonBarVertical=buttonbar_2_vertikal \
CmdLine=kommandozeile CurDir=aktuellen_pfad DirectoryTabs=ordner_tabs DriveBar1=laufwerksbuttons \
DriveBar2=zwei_laufwerksbuttonbars_fes DriveBarFlat=flache_icons DriveCombo=laufwerksliste_herunterklapp \
HistoryHotlistButtons=buttons_fuer_verzeichnislist InterfaceFlat=flache_benutzeroberflaeche_b \
KeyButtons=funktionstastenknoepfe StatusBar=statusinformationen TabHeader=tabulatorenzeile XPthemeBg=windows_xp_themen
Confirmation|diverses|deleteDirs=loeschen_von_nicht MouseActions=drag_drop_kopieren MouseDelete=drag_drop_auf \
OverwriteFiles=ueberschreiben_von_dateien OverwriteReadonly=ueberschreiben_loeschen_von_2 \
OverwriteHidSys=ueberschreiben_loeschen_von
Packer|zip|ZIP=packer UnZIP=entpacker InternalZip=benutze_internen_zip InternalUnzip=benutze_wenn_moeglich \
NoDelete=behalte_defekte_dateien OpenPartial=oeffne_partielle_zip zip7z=7z zipnt=benutze_zip_nt \
Zip83Name=benutze_8_3 ZipUnicode=unicode InternalzipTemp=temp
Packer|packer|ARJ=arj LHA=lha RAR=rar UC2=uc2 ACE=ace ARJlongnames=uebergebe_lange_dateinamen \
InternalUnarj=benutze_wenn_moeglich_4 InternalUnlzh=benutze_wenn_moeglich_3 InternalUnrar=benutze_wenn_moeglich_2 \
LinuxCompatible=erzeuge_tar_archive ZIPlikeDirectory=gepackte_dateien_wie \
ZipSetDateToNewest=archiv_datum_das
Packer|7zip|7zip=packer 7zInternal=benutze_internen_7 7zPreferPlugin=7_zip_plugin 7zSolid=solides_archiv_erstellen \
7ZencryptNames=auch_namen_verschluesseln
Tabstops|format|AdjustWidth=tabs_an_fensterbreite
ViewModeSwitch|automodus|Enabled=bei_verzeichniswechsel_autom";

/// Sums of single switches: `section|page|their name|value=our name …`; `!` turns the switch round.
const BITS: &str = "\
Configuration|operation|AutoComplete|1=pfade_auto_vervollstaendigen 2=namen_automatisch_anhaengen
Configuration|operation|CopyComments|4=lese_aus_beiden 8=kopiere_kommentare_mit 16=dos_zeichensatz
Configuration|ansicht|DirBrackets|1=zeige_eckige_klammern 2=backslash
Configuration|ansicht|Tips|1=hilfstexte_zu_knoepfen 2=datentraegernamen_zu_laufwer
Configuration|tabs|DirTabOptions|1=tab_zeile_auch 2=tabs_auf_mehreren 4=alle_tabs_haben 8=tab_titellaenge_begrenzen \
16=bestaetigen_von_alle 32=tab_mit_doppelklick 64=strg_auf_oeffnet 128=neue_tabs_neben 256=gesperrte_tabs_mit \
512=aktiviere_zielfenster_beim 1024=immer_laufwerksbuchstaben_im
Configuration|tabs|DirTabIcons|1=symbole_auf_tabs
Configuration|log|LogOptions|1=erzeuge_eine_logdatei 2=kopieren_verschieben_verknue 4=loeschen \
8=verzeichnisse_anlegen_loesch 16=packen_entpacken_archive 64=dateisystem_plugins 1024=log_fuer_erfolgreiche \
2048=log_fuer_fehler 4096=log_fuer_uebersprungene
Configuration|refresh|WatchDirs|1=refresh_beim_erzeugen 2=auch_bei_aenderungen 4=neue_dateien_am \
8=im_hintergrund_nicht 16=fusszeile_anpassen_totale 32=kopfzeile_anpassen_freier
Configuration|symbole|IconsSpecialFolders|1=zeige_symbole_fuer_3 2=zeige_symbole_fuer_2
Configuration|symbole|IconsOnNet|1!=exe_lnk_nicht
Configuration|symbole|OldDriveIcons|1!=zeige_laufwerkssymbole_des
Configuration|symbole|OldListIcons|1!=zeige_standard_ordner
Configuration|symbole|IconsInMenus|1=zeige_symbole_fuer 2=zeige_3d_rahmen 16=zeige_markierte_menuepunkte
Configuration|miniatur|ThumbOptions|1=benutze_explorer_methode 2=laden_via_lister 4=laden_via_irfan \
8=textvorschau_fuer 16!=interne_vorschaubilder_aus
Configuration|ansicht|SortDirsByName|1!=sortieren_von_verzeichnissen";

/// Settings of the viewer: their name, ours.
const LISTER: &str = "TextWidth=w_text binwidth=w_bin SearchGoBack=top Wrap=wrap Caret=caret CenterBitmap=center \
BmpStartup=pics Multimedia=media RTF=rtf HTMLAsText=html LinkBraces=braces IView=ext_on IViewPath=ext";

/// Their colours and the numbers of ours in "farben.andere_farbe": section, name, number.
const COLOURS: &[(&str, &str, u8)] = &[
    ("Lister", "FgColor", 1),
    ("Lister", "BgColor", 2),
    ("Lister", "FgSelColor", 3),
    ("Lister", "BgSelColor", 4),
    ("Lister", "LinkColor", 5),
    ("Lister", "MediaFgColor", 6),
    ("Lister", "MediaBgColor", 7),
    ("Colors", "CompareText", 9),
    ("Colors", "CompareTextSel", 10),
    ("Colors", "CompareBinary", 11),
    ("Colors", "CompareBinarySel", 12),
    ("Colors", "CompareNormalText", 13),
    ("Colors", "CompareNormalBack", 14),
    ("Colors", "CompareDifferenceBack", 15),
    ("Colors", "CompareSelText", 16),
    ("Colors", "CompareSelBack", 17),
    ("Colors", "CompareSearchLine", 18),
];

fn pairs(s: &str) -> impl Iterator<Item = (&str, &str)> {
    s.split_whitespace().filter_map(|p| p.split_once('='))
}

/// The lines of a table: the fields before the pairs, and the pairs.
fn rows<const N: usize>(table: &str) -> impl Iterator<Item = ([&str; N], &str)> {
    table.lines().filter_map(|l| {
        let mut f = l.splitn(N + 1, '|');
        let head: Vec<&str> = f.by_ref().take(N).collect();
        Some((head.try_into().ok()?, f.next()?))
    })
}

/// Settings that go over as they are.
fn switches(ini: &Ini, plan: &mut Plan) {
    for ([sec, page], list) in rows(SAME) {
        for (theirs, ours) in pairs(list) {
            if let Some(v) = ini.get(sec, theirs) {
                let path = ["Editor", "Viewer", "LogFile", "IgnoreListFile", "InternalzipTemp"].contains(&theirs);
                let v = if path || sec == "Packer" { plan.at.put(v) } else { v.to_string() };
                plan.set(SET, &format!("{page}.{ours}"), v);
            }
        }
    }
}

/// Settings of which many stand in one number.
fn bits(ini: &Ini, plan: &mut Plan) {
    for ([sec, page, theirs], list) in rows(BITS) {
        let Some(v) = ini.num(sec, theirs) else { continue };
        for (bit, ours) in pairs(list) {
            let (n, back) = (bit.trim_end_matches('!').parse::<i64>().unwrap_or(0), bit.ends_with('!'));
            plan.set(SET, &format!("{page}.{ours}"), u8::from((v & n != 0) != back));
        }
    }
}

/// Settings whose values are counted differently.
fn converted(ini: &Ini, plan: &mut Plan) {
    const C: &str = "Configuration";
    let n = |k: &str| ini.num(C, k);
    for (k, v) in recounted(ini) {
        plan.set(SET, k, v);
    }
    if ini.get(C, "CopyCompatDrives").is_some_and(|v| !v.is_empty()) {
        plan.set(SET, "kopieren.kompatibilitaetsmodus_fuer_f", 1);
    }
    panel_lines(ini, plan);
    for (k, ours) in
        [("SeparateTree", "septree"), ("SpeedLimit", "transfer.kbs"), ("SpeedLimitEnabled", "transfer.limit")]
    {
        if let Some(v) = n(k) {
            plan.free(SET, ours, v);
        }
    }
    separators(ini, plan);
    packing(ini, plan);
}

/// The settings that are one number there and one or two other numbers here.
fn recounted(ini: &Ini) -> Vec<(&'static str, i64)> {
    let n = |k: &str| ini.num("Configuration", k);
    let mut out: Vec<(&'static str, i64)> = vec![];
    let mut one = |key: &str, f: &dyn Fn(i64) -> Vec<(&'static str, i64)>| {
        if let Some(v) = n(key) {
            out.extend(f(v));
        }
    };
    let b = i64::from;
    one("OnlyOnce", &|v| vec![("operation.nur_1_kopie", b(v != 0))]);
    one("UseRightButton", &|v| vec![("operation.markieren_mit_der", b(v == 0))]);
    one("SingleClickStart", &|v| vec![("operation.dateien_und_verzeichnisse", b(v == 1))]);
    one("IconClickSelection", &|v| {
        vec![("operation.durch_klick_auf", b(v >= 1)), ("operation.nur_auf_einem", b(v == 2))]
    });
    one("ScrollingBottomMargin", &|v| {
        vec![("operation.extra_zeilen_unterhalb", b(v > 0)), ("operation.extra_zeilen", v)]
    });
    one("CommentPreferredFormat", &|v| vec![("operation.kommentar_typ", v + 1)]);
    one("OverrideDPI", &|v| vec![("schrift.punkte_pro_zoll", b(v > 0)), ("schrift.dpi", v)]);
    one("AutoReUpload", &|v| vec![("viewer.plugins_ftp_geaenderte", b(v == 2))]);
    one("CustomDateFormat", &|v| vec![("format.datumsformat", v + 1)]);
    one("BriefViewWidthLimit", &|v| vec![("ansicht.begrenze_spaltenbreite_der", b(v > 0)), ("ansicht.kurz_breite", v)]);
    one("OleComments", &|v| {
        vec![("ansicht.kommentare_aus_descript", b(v < 2)), ("ansicht.kommentare_vom_explorer", b(v == 1 || v == 2))]
    });
    one("ShowHiddenSystem", &|v| vec![("ansicht.systemdateien_anzeigen", b(v == 1 || v == 3))]);
    one("ExplorerForCopy", &|v| if v == 1 { vec![("kopieren.kopiermethode_nur_fuer", 2)] } else { vec![] });
    one("Win95Delete", &|v| vec![("kopieren.benutze_explorer_loeschmetho", b(v == 1))]);
    one("LogKeepCount", &|v| vec![("log.ein_maximum_von", b(v > 0))]);
    one("LogRotateLimit", &|v| match v {
        1.. => vec![("log.logdateirotation", 2), ("log.max_kb", v)],
        _ => vec![("log.logdateirotation", b(v < 0))],
    });
    one("IconsInMenus", &|v| vec![("symbole.menue_groesse", (v / 4) & 3)]);
    one("MinIconWidth", &|v| vec![("symbole.abstand_h", -v)]);
    one("MinLineHeight", &|v| vec![("symbole.abstand_v", -v)]);
    one("SoundDelay", &|v| vec![("diverses.klang_sek", v.abs()), ("diverses.nur_bei_langen", b(v >= 0))]);
    one("BreadcrumbDelayButton", &|v| vec![("layout.automatisch_oeffnen_wenn", b(v < 0))]);
    out
}

/// Hidden files, the panels one above the other and the language, which are lines of their own here.
fn panel_lines(ini: &Ini, plan: &mut Plan) {
    const C: &str = "Configuration";
    let n = |k: &str| ini.num(C, k);
    let b = i64::from;
    if let Some(v) = n("ShowHiddenSystem") {
        plan.put(SET, Put::Line("hidden".into(), b(v == 1 || v == 2).to_string()));
    }
    if let Some(v) = n("PanelsVertical") {
        plan.put(SET, Put::Line("vertical".into(), v.to_string()));
    }
    if let Some(v) = ini.get(C, "LanguageINI") {
        let de = v.is_empty() || v.to_lowercase().contains("_deu");
        plan.put(SET, Put::Line("lang".into(), if de { "de" } else { "en" }.into()));
    }
}

fn separators(ini: &Ini, plan: &mut Plan) {
    let Some(v) = ini.get("Configuration", "CustomSeparators") else { return };
    for (k, c) in ["trenn_datum", "trenn_zeit", "trenn_tausender", "trenn_dezimal"].iter().zip(v.chars()) {
        plan.set(SET, &format!("format.{k}"), if c == '0' { "<Standard>".to_string() } else { c.to_string() });
    }
}

/// The compression settings: a radio group for the usual rates and a field for any other.
fn packing(ini: &Ini, plan: &mut Plan) {
    for (theirs, group, value) in [
        ("InternalZipRate", "zip.kompressionsrate_0_9", "zip.rate_wert"),
        ("7zRate", "7zip.7_zip_kompression", "7zip.rate_wert"),
    ] {
        if let Some(v) = ini.num("Packer", theirs) {
            let which = match v {
                1 => 2,
                6 => 0,
                9 => 1,
                _ => 3,
            };
            plan.set(SET, group, which);
            plan.set(SET, value, v);
        }
    }
    if ini.get("Packer", "InternalzipTemp").is_some_and(|v| !v.is_empty()) {
        plan.set(SET, "zip.verzeichnis_fuer_temporaere", 1);
    }
    if let Some(v) = ini.num("Packer", "7zThreads").filter(|v| *v > 0) {
        plan.set(SET, "7zip.threads", v - 1);
    }
    let methods = ["LZMA2", "LZMA", "PPMD", "BZIP2"];
    let method = ini.get("Packer", "7zMethod").and_then(|v| methods.iter().position(|m| m.eq_ignore_ascii_case(v)));
    if let Some(m) = method {
        plan.set(SET, "7zip.methode", m);
    }
}

/// `#rrggbb` for a colour written blue-green-red; "0" for "as the system has it".
fn colour(v: &str) -> Option<String> {
    let n = match v.strip_prefix('$') {
        Some(h) => i64::from_str_radix(h, 16).ok()?,
        None => v.parse::<i64>().ok()?,
    };
    // beyond the colours stand the numbers of the system's own
    Some(match u32::try_from(n).ok().filter(|n| *n <= 0xFF_FFFF) {
        Some(n) => format!("#{:02x}{:02x}{:02x}", n & 255, n >> 8 & 255, n >> 16),
        None => "0".into(),
    })
}

fn colours(ini: &Ini, plan: &mut Plan) {
    let dark = ini.num("Configuration", "DarkMode").unwrap_or(0);
    if ini.get("Configuration", "DarkMode").is_some() {
        plan.set(LOOK, "farben.dunkel", [0, 2, 1][dark.clamp(0, 2) as usize]);
    }
    // there is one set of colours here: the dark one counts only when the window is always dark
    let sec = if dark == 2 { "ColorsDark" } else { "Colors" };
    let list = "ForeColor=text BackColor=hinter BackColor2=hinter2 MarkColor=markierung CursorColor=cursor \
                CursorText=cursortext";
    for (theirs, ours) in pairs(list) {
        if let Some(c) = ini.get(sec, theirs).and_then(colour) {
            plan.set(LOOK, &format!("farben.{ours}"), c);
        }
    }
    let list = "InverseCursor=benutze_invertierten_cursor InverseSelection=benutze_invertierte_markieru \
                ThemedCursor=benutze_windows_thema";
    for (theirs, ours) in pairs(list) {
        if let Some(v) = ini.get(sec, theirs).or(ini.get("Colors", theirs)) {
            plan.set(LOOK, &format!("farben.{ours}"), v);
        }
    }
    if let Some(v) = ini.get("Configuration", "ColorFilters") {
        plan.set(LOOK, "farben.nach_typ", v);
    }
    table_colours(ini, plan, sec);
    colour_filters(ini, plan, dark);
}

/// The single colours of the table; `sec` stands for the plain or the dark set.
fn table_colours(ini: &Ini, plan: &mut Plan, sec: &str) {
    for (s, theirs, n) in COLOURS {
        let s = if *s == "Colors" { sec } else { s };
        if let Some(c) = ini.get(s, theirs).and_then(colour).filter(|c| c != "0") {
            plan.put(LOOK, Put::Colour(*n, c));
        }
    }
}

/// The numbered colours by file type, in the dark variant when the window is always `dark` (2).
fn colour_filters(ini: &Ini, plan: &mut Plan, dark: i64) {
    for n in 1.. {
        let Some(pat) = ini.get("Colors", &format!("ColorFilter{n}")) else { break };
        let own = (dark == 2).then(|| ini.get("Colors", &format!("ColorFilter{n}ColorDark"))).flatten();
        let c = own.or(ini.get("Colors", &format!("ColorFilter{n}Color"))).and_then(colour);
        if let Some(c) = c.filter(|c| c != "0" && !pat.is_empty()) {
            plan.put(LOOK, Put::Rec("types", vec![pat.into(), c]));
        }
    }
}

/// Fonts, symbol size and the split are kept per screen size: the section with most lines is the one in use.
fn screen(ini: &Ini, plan: &mut Plan, fonts: &[(String, String)]) {
    let sized = |s: &str| {
        let (w, h) = s.split_once('x')?;
        w.parse::<u32>().ok()?;
        h.split(' ').next()?.parse::<u32>().ok()
    };
    let best = ini.0.iter().filter(|(s, _)| sized(s).is_some()).max_by_key(|(s, l)| (l.len(), s.to_string()));
    let sec = best.map_or("allresolutions", |b| b.0.as_str());
    let get = |k: &str| [sec, "allresolutions", "configuration"].into_iter().find_map(|s| ini.get(s, k));
    if let Some(n) = get("Iconsize32").and_then(|v| v.parse::<u32>().ok()) {
        plan.set(LOOK, "symbole.groesse", format!("{n}x{n}"));
    }
    if let Some(n) = get("Divider").and_then(|v| v.parse::<f32>().ok()).filter(|n| (10.0..=990.0).contains(n)) {
        plan.free(LOOK, "split", n / 10.0);
    }
    let place = ["x", "y", "dx", "dy"].map(|k| get(k).and_then(|v| v.trim().parse::<f32>().ok()));
    if let [Some(x), Some(y), Some(w), Some(h)] = place {
        plan.put(LOOK, Put::Window([x, y, w, h], get("maximized") == Some("1")));
    }
    for (tail, ours) in [("", "font.list"), ("Window", "font.main"), ("Dialog", "font.dialog")] {
        let (Some(name), Some(pt)) = (get(&format!("FontName{tail}")), get(&format!("FontSize{tail}"))) else {
            continue;
        };
        let bold = get(&format!("FontWeight{tail}")).and_then(|w| w.parse::<u32>().ok()).is_some_and(|w| w >= 700);
        let named = |n: &str| fonts.iter().find(|f| f.0.eq_ignore_ascii_case(n));
        let font = bold.then(|| named(&format!("{name} Bold"))).flatten().or_else(|| named(name));
        match font {
            Some((name, file)) => plan.free(LOOK, ours, format!("{file}\t{name}\t{pt}")),
            None => plan.lose(LOOK, format!("{} {name}", tr(plan.de, "Schrift", "Font"))),
        }
    }
}

fn viewer(ini: &Ini, plan: &mut Plan) {
    for (theirs, ours) in pairs(LISTER) {
        if let Some(v) = ini.get("Lister", theirs) {
            let v = plan.at.put(v);
            plan.free(SET, &format!("view.{ours}"), v);
        }
    }
    if let Some(v) = ini.num("Lister", "ShrinkBitmap") {
        plan.free(SET, "view.fit", u8::from(v > 0));
        plan.free(SET, "view.fit_big", u8::from(v == 2));
    }
}

/// A picture out of the program's own library stands for a command: ours has one of its own for it.
fn picture(plan: &Plan, icon: &str) -> String {
    let file = icon.rsplit_once(',').map_or(icon, |f| f.0).to_lowercase();
    let theirs = ["wcmicon", "totalcmd", "wcuicons", "tcmdx"].iter().any(|n| file.contains(n));
    if theirs {
        String::new()
    } else {
        plan.at.put(icon)
    }
}

fn button(plan: &mut Plan, mut b: bars::Btn) -> bars::Btn {
    b.icon = picture(plan, &b.icon);
    [b.cmd, b.par, b.dir] = [&b.cmd, &b.par, &b.dir].map(|s| plan.at.put(s));
    plan.command(BARS, &b.cmd);
    b.fix()
}

fn toolbars(ini: &Ini, plan: &mut Plan, read: &dyn Fn(&Path) -> Option<String>) {
    for (k, sec, usual) in [(0, "Buttonbar", "default.bar"), (1, "ButtonbarVertical", "vertical.bar")] {
        let named = ini.get(sec, "Buttonbar").filter(|f| !f.is_empty());
        let file = plan.at.file(named.unwrap_or(usual));
        let Some(text) = read(&file) else {
            if named.is_some() {
                plan.lose(BARS, format!("{} {}", tr(plan.de, "Datei fehlt:", "Missing file:"), file.display()));
            }
            continue;
        };
        for b in bars::file_read(&text) {
            let b = button(plan, b);
            plan.put(BARS, Put::Button(k, b));
        }
        for (theirs, ours) in
            [("SmallIcons", "small"), ("SmallIconSize", "smallpx"), ("FlatIcons", "flat"), ("XPstyle", "xp")]
        {
            if let Some(v) = ini.get(sec, theirs) {
                plan.free(BARS, &format!("bar.{ours}{k}"), v);
            }
        }
        // their height counts the frame around the button too
        if let Some(v) = ini.num(sec, "Buttonheight") {
            plan.free(BARS, &format!("bar.size{k}"), (v - 5).clamp(16, 64));
        }
    }
    user_commands(plan, read);
}

/// Commands of the user's own ("em_..."): the third list of buttons.
fn user_commands(plan: &mut Plan, read: &dyn Fn(&Path) -> Option<String>) {
    let own = read(&plan.at.file("usercmd.ini")).map(|t| Ini::parse(&t)).unwrap_or_default();
    let mut names: Vec<&String> = own.0.keys().filter(|n| n.starts_with("em_")).collect();
    names.sort();
    for name in names {
        let g = |k: &str| own.get(name, k).unwrap_or_default().to_string();
        let b = bars::Btn {
            cmd: g("cmd"),
            par: g("param"),
            dir: g("path"),
            icon: g("button"),
            tip: g("menu"),
            show: match g("iconic").as_str() {
                "1" => 1,
                "-1" => 2,
                _ => 0,
            },
            name: name.clone(),
            ..Default::default()
        };
        let b = button(plan, b);
        plan.put(BARS, Put::Button(2, b));
    }
}

fn menus(ini: &Ini, plan: &mut Plan) {
    for (sec, hot) in [("DirMenu", true), ("user", false)] {
        for n in 1..=favs::MAX {
            let g = |k: &str| ini.get(sec, &format!("{k}{n}")).unwrap_or_default();
            let Some(title) = ini.get(sec, &format!("menu{n}")) else { break };
            let cmd = plan.at.put(format!("{} {}", g("cmd"), g("param")).trim());
            plan.command(MENUS, &cmd);
            let dir = plan.at.put(g("path"));
            plan.put(MENUS, Put::Menu(hot, favs::fav(title, &cmd, &dir)));
        }
    }
}

/// `CAS+F2` as the key settings write it.
fn key(name: &str, win: bool) -> Option<String> {
    // "C++" is Ctrl with the plus key
    let (marks, key) = match name.split_once('+') {
        Some((m, k)) if !k.is_empty() && m.chars().all(|c| "CASW".contains(c)) => (m, k),
        _ => ("", name),
    };
    let key = key.to_uppercase();
    let key = match key.as_str() {
        "NUM+" => "+",
        "NUM-" => "-",
        "NUM*" => "*",
        k => match k.strip_prefix("OEM_") {
            // alone these keys type their sign
            Some(_) if !marks.contains(['C', 'A']) => return None,
            Some(oem) => keys::sign_of(oem_number(oem)?)?,
            None => k,
        },
    };
    let on = |c: char| marks.contains(c);
    keys::key_names().contains(&key).then(|| keys::combo(on('C'), on('A'), on('S'), win || on('W'), key))
}

/// The system's number of the key `OEM_name`: by its sign on a US keyboard (`US[{`) or by the name Windows has for it.
// ponytail: only US[{ is described; the other names are assumed to be built the same way
fn oem_number(name: &str) -> Option<u32> {
    const NAMES: &str = "PLUS=187 COMMA=188 MINUS=189 PERIOD=190 1=186 2=191 3=192 4=219 5=220 6=221 7=222 102=226";
    let sign = |c: char| {
        Some(match c {
            ';' | ':' => 0xBA,
            '=' | '+' => 0xBB,
            ',' | '<' => 0xBC,
            '-' | '_' => 0xBD,
            '.' | '>' => 0xBE,
            '/' | '?' => 0xBF,
            '`' | '~' => 0xC0,
            '[' | '{' => 0xDB,
            '\\' | '|' => 0xDC,
            ']' | '}' => 0xDD,
            '\'' | '"' => 0xDE,
            _ => return None,
        })
    };
    let named = pairs(NAMES).find(|p| p.0 == name).and_then(|p| p.1.parse().ok());
    named.or_else(|| sign(name.strip_prefix("US").unwrap_or(name).chars().next()?))
}

fn keys(ini: &Ini, plan: &mut Plan) {
    for (sec, win) in [("Shortcuts", false), ("ShortcutsWin", true)] {
        for (k, cmd) in ini.sec(sec) {
            if k.ends_with("_params") || k.eq_ignore_ascii_case("RedirectSection") || cmd.is_empty() {
                continue;
            }
            let Some(name) = key(k, win) else {
                plan.lose(KEYS, format!("{} {k}", tr(plan.de, "Taste", "Key")));
                continue;
            };
            if plan.command(KEYS, cmd) {
                let par = plan.at.put(ini.get(sec, &format!("{k}_params")).unwrap_or_default());
                plan.put(KEYS, Put::Rec("keys", vec![name, cmd.clone(), par]));
            }
        }
    }
    for (name, line) in ini.sec("Alias").iter().filter(|l| !l.0.eq_ignore_ascii_case("RedirectSection")) {
        let line = plan.at.put(line);
        let (cmd, par) = first_word(&line);
        if plan.command(KEYS, cmd) {
            plan.put(KEYS, Put::Rec("alias", vec![name.clone(), cmd.into(), par.into()]));
        }
    }
    associations(ini, plan);
}

/// The first word of a line, or what stands in its first quotes, and the rest.
fn first_word(s: &str) -> (&str, &str) {
    let end = match s.strip_prefix('"').and_then(|r| r.find('"')) {
        Some(n) => n + 2,
        None => s.find(' ').unwrap_or(s.len()),
    };
    (&s[..end], s[end..].trim_start())
}

fn associations(ini: &Ini, plan: &mut Plan) {
    for n in 1.. {
        let id = format!("filter{n}");
        let Some(pat) = ini.get("Associations", &id) else { break };
        let mut rec = vec![pat.to_string(), String::new()];
        for (k, line) in ini.sec("Associations") {
            let low = k.to_lowercase();
            let Some(verb) = low.strip_prefix(&format!("{id}_")).map(|v| &k[k.len() - v.len()..]) else { continue };
            // the whole line stands in quotes of its own
            let bare = line.strip_prefix('"').and_then(|l| l.strip_suffix('"')).filter(|l| l.starts_with('"'));
            rec.extend([verb.to_string(), plan.at.put(bare.unwrap_or(line))]);
        }
        rec[1] = if rec.len() > 2 { "open".into() } else { String::new() };
        if rec.len() > 2 && !pat.is_empty() {
            plan.put(KEYS, Put::Rec("assoc", rec));
        }
    }
}

/// The field of our columns that shows the same as the content `s` of theirs.
fn field(s: &str) -> Option<usize> {
    let s = s.to_lowercase();
    let name = s.strip_prefix("[=tc.")?.split(']').next()?.to_string();
    let (name, form) = name.split_once('.').map_or((name.as_str(), ""), |(n, f)| (n, f));
    let (day, time) = (form.contains(['d', 'y']), form.contains('h'));
    Some(match name {
        "size" if form.starts_with("byte") => 4,
        "size" if form.starts_with("kbyte") => 5,
        "size" if form.starts_with("mbyte") => 6,
        "size" => 0,
        "writedate" if day && !time => 7,
        "writedate" if time && !day => 8,
        "writedate" => 1,
        "writetime" => 8,
        "creationdate" => 9,
        "accessdate" | "lastaccess" => 10,
        "attributestr" | "attributes" => 2,
        "comment" | "comments" => 3,
        "ext" => 11,
        "name" => 12,
        "fullname" | "path" => 13,
        "namelen" | "filenamelength" => 14,
        "pathlen" | "pathlength" => 15,
        _ => return None,
    })
}

fn columns(ini: &Ini, plan: &mut Plan) -> Vec<String> {
    let titles: Vec<String> =
        ini.get("CustomFields", "Titles").unwrap_or_default().split('|').map(String::from).collect();
    let titles: Vec<String> = titles.into_iter().filter(|t| !t.is_empty()).collect();
    for (n, title) in titles.iter().enumerate() {
        let get = |k: &str| ini.get("CustomFields", &format!("{k}{}", n + 1)).unwrap_or_default();
        let (heads, texts): (Vec<&str>, Vec<&str>) =
            (get("Headers").split("\\n").collect(), get("Contents").split("\\n").collect());
        let widths: Vec<i64> = get("Widths").split(',').map(|w| w.trim().parse().unwrap_or(0)).collect();
        // the widths begin with those of name and extension
        let first = widths.len().saturating_sub(texts.len());
        let mut rec = vec![title.clone()];
        for (k, text) in texts.iter().enumerate().filter(|t| !t.1.is_empty()) {
            let Some(f) = field(text) else {
                plan.lose(VIEWS, format!("{} „{text}“", tr(plan.de, "Spalte", "Column")));
                continue;
            };
            let w = widths.get(first + k).copied().unwrap_or(80);
            let wide = (w.abs() as f32 * COLUMN_SCALE).clamp(30.0, 600.0).round();
            let head = heads.get(k).copied().unwrap_or_default();
            rec.extend([head.to_string(), wide.to_string(), u8::from(w < 0).to_string(), f.to_string()]);
        }
        if rec.len() > 1 {
            plan.put(VIEWS, Put::Rec("cols", rec));
        }
    }
    titles
}

/// View modes: `list style|order|descending|further orders|tab colour|background|background 2|…`.
/// The list style is 0 brief, 1 full, 2 tree. The higher ones are assumed to go on as the list styles of a panel do:
/// comments, thumbnails, then the sets of columns; the report says so.
fn view_modes(ini: &Ini, plan: &mut Plan, titles: &[String]) {
    for n in 0..200 {
        let g = |k: &str| ini.get("ViewModes", &format!("{n}_{k}")).unwrap_or_default();
        let title = g("name").to_string();
        if title.is_empty() {
            break;
        }
        let o: Vec<&str> = g("options").split('|').collect();
        let at = |k: usize| o.get(k).copied().unwrap_or_default();
        let view = at(0).parse::<i64>().unwrap_or(-1);
        let columns = usize::try_from(view - 5).ok().map(|n| titles.get(n).cloned().unwrap_or_default());
        if view > 2 {
            let text = "Darstellung nur angenommen, bitte prüfen: Ansichtsmodus";
            plan.lose(
                VIEWS,
                format!("{} „{title}“", tr(plan.de, text, "Display only assumed, please check: view mode")),
            );
        }
        let paint = |v: &str| colour(v).filter(|c| c != "0").unwrap_or_default();
        let rec = vec![
            if standard(&title) { "-".into() } else { title },
            match view {
                0..=1 => view + 1,
                2 => 5,
                3 | 4 => view,
                _ => 0,
            }
            .to_string(),
            at(1).parse::<i64>().map_or(0, |s| (s + 1).clamp(0, 5)).to_string(),
            u8::from(at(2) == "1").to_string(),
            further(at(3)),
            paint(at(4)),
            paint(at(5)),
            paint(at(6)),
            plan.at.put(g("commands")),
            "0".into(),
            "0".into(),
        ];
        plan.put(
            VIEWS,
            match columns {
                Some(t) => Put::ModeColumns(t, rec),
                None => Put::Rec("modes", rec),
            },
        );
    }
    auto_rules(ini, plan);
}

/// The view that is on where no rule fits; it has no name of its own.
fn standard(title: &str) -> bool {
    title.starts_with('<')
}

/// `+folder||+folder`: one of the folders is enough. Of the other kinds of conditions only the number is told.
fn auto_rules(ini: &Ini, plan: &mut Plan) {
    let mut left = 0;
    for (k, text) in ini.sec("ViewModeSwitch") {
        let k = k.to_lowercase();
        let Some(n) = k.strip_suffix("_rules") else { continue };
        let dirs: Option<Vec<String>> = text.split("||").map(|r| own_path(plan, r.trim().strip_prefix('+')?)).collect();
        let mode = ini.get("ViewModeSwitch", &format!("{n}_mode")).unwrap_or_default();
        match (dirs, ini.get("ViewModes", &format!("{mode}_name"))) {
            (Some(dirs), Some(title)) => plan.put(VIEWS, Put::Auto(dirs, title.into())),
            _ => left += 1,
        }
    }
    if left > 0 {
        let text = "Regeln für den automatischen Ansichtsmodus";
        plan.lose(VIEWS, format!("{} ({left})", tr(plan.de, text, "Rules for the automatic view mode")));
    }
}

/// A folder pattern of a rule; one that holds more than a folder is none.
fn own_path(plan: &Plan, dir: &str) -> Option<String> {
    let dir = plan.at.put(dir);
    let dir = if cfg!(windows) { dir } else { dir.replace('\\', "/") };
    (!dir.is_empty() && !dir.contains('|')).then_some(dir)
}

/// The names under which `sec` keeps something: `name_suffix=…`.
fn saved_names<'a>(ini: &'a Ini, sec: &str, suffix: &str) -> Vec<&'a str> {
    let cut = |k: &'a str| k.get(k.len().checked_sub(suffix.len())?..)?.eq_ignore_ascii_case(suffix).then_some(k);
    ini.sec(sec)
        .iter()
        .filter_map(|l| cut(&l.0))
        .map(|k| &k[..k.len() - suffix.len()])
        .filter(|n| !n.is_empty())
        .collect()
}

fn searches(ini: &Ini, plan: &mut Plan) {
    for name in saved_names(ini, "Searches", "_SearchFor") {
        let g = |k: &str| ini.get("Searches", &format!("{name}_{k}")).unwrap_or_default();
        let (mut q, all) = search(g("SearchFor"), g("SearchText"), g("SearchFlags"));
        q.dirs = g("SearchIn").split(';').map(|d| plan.at.put(d.trim())).collect::<Vec<_>>().join(";");
        if !all || !g("plugin").is_empty() {
            let text = "Einzelne Bedingungen der Suche";
            plan.lose(VIEWS, format!("{} „{name}“", tr(plan.de, text, "Some conditions of the search")));
        }
        plan.put(VIEWS, Put::Rec("searches", q.rec(name)));
    }
}

/// A saved search, and whether everything in it was understood. The flags:
/// `archives|words case text-codes not - packed hex utf16 regex text-regex ? utf8|from|to|age|unit|size is|size|unit|
/// attributes|duplicates content name size|levels|?`, where 1 is on and 2 means that it does not matter.
fn search(names: &str, text: &str, flags: &str) -> (find::Query, bool) {
    let parts: Vec<&str> = flags.split('|').map(str::trim).collect();
    let part = |n: usize| parts.get(n).copied().unwrap_or_default();
    let digit = |n: usize, k: usize| part(n).as_bytes().get(k).map_or(b'2', |c| *c);
    let on = |k: usize| digit(1, k) == b'1';
    let codes = digit(1, 2).saturating_sub(b'0');
    let mut q =
        find::Query { archives: part(0) == "1", text_on: !text.is_empty(), text: text.into(), ..Default::default() };
    q.pat = names.strip_prefix("ev:").unwrap_or(names).into();
    q.everything = q.pat != names;
    (q.words, q.case, q.not, q.hex) = (on(0), on(1), on(3), on(6));
    (q.regex, q.text_regex) = (on(8), on(9));
    q.enc = [codes & 2 != 0, codes & 1 != 0, on(7), on(11), codes & 4 != 0, false];
    if q.enc == [false; 6] {
        q.enc[0] = true;
    }
    let mut good = (!q.everything || !q.pat.contains(':')) && !on(10);
    // the time behind the day is left out
    let day = |n: usize| part(n).split_whitespace().next().unwrap_or_default();
    let (from, to) = (day(2), day(3));
    if !from.is_empty() || !to.is_empty() {
        let known = |d: &str| d.is_empty() || props::parse_date(d).is_some();
        q.date_on = known(from) && known(to);
        good &= q.date_on;
        (q.from, q.to) = (from.into(), to.into());
    }
    if let Ok(n) = part(4).parse() {
        // their units begin with the minute at -1
        let unit = part(5).parse::<i32>().map_or(2, |u| (u + 1).clamp(0, 5) as usize);
        (q.newer_on, q.newer, q.newer_unit) = (true, n, unit);
    }
    if let Ok(n) = part(7).parse() {
        let unit = part(8).parse().unwrap_or(0).min(3);
        (q.size_on, q.size, q.size_unit) = (true, n, unit);
        q.size_op = part(6).parse().ok().filter(|o| *o < 3).unwrap_or(0);
    }
    let sign = |c: u8| [Some(false), Some(true)].get(c.wrapping_sub(b'0') as usize).copied().flatten();
    for (k, a) in q.attrs.iter_mut().take(5).enumerate() {
        *a = sign(digit(9, k));
    }
    q.attrs[5] = sign(digit(1, 5));
    q.attr_on = q.attrs.iter().any(Option::is_some);
    let same = |k: usize| digit(10, k) == b'1';
    q.dup = same(0);
    if q.dup {
        (q.dup_content, q.dup_name, q.dup_size) = (same(1), same(2), same(3));
    }
    q.depth = part(11).parse().unwrap_or(-1).max(-1);
    (q, good)
}

/// Saved settings of the multi-rename tool. `params` holds the letters' case, then start, step and digits of the
/// counter; what follows behind them is not written down anywhere.
fn renames(ini: &Ini, plan: &mut Plan) {
    for name in saved_names(ini, "rename", "_name") {
        let g = |k: &str| ini.get("rename", &format!("{name}_{k}"));
        let p: Vec<u32> = g("params").unwrap_or_default().split('|').map_while(|n| n.trim().parse().ok()).collect();
        let at = |n: usize, d: u32| p.get(n).copied().unwrap_or(d);
        let rule = renamer::Rule {
            name: g("name").unwrap_or_default().into(),
            ext: g("ext").unwrap_or("[E]").into(),
            find: g("search").unwrap_or_default().into(),
            replace: g("replace").unwrap_or_default().into(),
            case: at(0, 0).min(5) as usize,
            start: at(1, 1),
            step: at(2, 1),
            digits: at(3, 1).min(10) as u8,
            ..Default::default()
        };
        if p.iter().skip(4).any(|n| *n != 0) {
            let text = "Einzelne Schalter der Umbenennen-Vorlage";
            plan.lose(VIEWS, format!("{} „{name}“", tr(plan.de, text, "Some switches of the rename settings")));
        }
        plan.put(VIEWS, Put::Rec("renames", renamer::to_rec(name, &rule)));
    }
}

/// `1,-3` (columns counted from 1, a minus turns round) as the names of our orders.
fn further(s: &str) -> String {
    let one = |p: &str| {
        let n = p.trim().parse::<i64>().ok()?;
        let name = super::modes::ORDERS.get(usize::try_from(n.abs() - 1).ok()?)?;
        Some(format!("{}{name}", if n < 0 { "-" } else { "" }))
    };
    s.split(',').filter_map(one).collect::<Vec<_>>().join(",")
}

/// Points of a column per unit of their widths.
const COLUMN_SCALE: f32 = 1.5;

/// A folder as the history keeps it: without the place of the cursor behind it.
fn bare_dir(s: &str) -> &str {
    let at =
        s.char_indices().filter(|(_, c)| *c == '#').map(|(i, _)| i).find(|i| {
            s[i + 1..].starts_with(|c: char| c.is_ascii_digit()) && s[..*i].ends_with(['\\', '/', ' ', '\t'])
        });
    s[..at.unwrap_or(s.len())].trim_end()
}

fn folders(ini: &Ini, plan: &mut Plan, titles: &[String]) {
    let dir = |plan: &Plan, s: &str| PathBuf::from(address::expand(&plan.at.put(bare_dir(s))));
    for (i, side) in ["left", "right"].into_iter().enumerate() {
        let open = ini.get(side, "path").map(|p| dir(plan, p));
        if let Some(d) = &open {
            plan.put(DIRS, Put::Dir(i, d.clone()));
        }
        list_style(ini, plan, titles, i, side);
        if let Some(n) = ini.num(side, "sortorder").filter(|n| (0..=4).contains(n)) {
            let turn = if ini.num(side, "Negative Sortorder") == Some(1) { '-' } else { '+' };
            plan.put(DIRS, Put::Line(format!("sort{i}"), format!("{n}{turn}")));
        }
        tabs(ini, plan, i, side, open);
        for h in ini.list(&format!("{side}History")).into_iter().rev() {
            let d = dir(plan, h);
            plan.put(DIRS, Put::Line(format!("hist{i}"), d.display().to_string()));
        }
    }
    for c in ini.list("Command line history").into_iter().rev() {
        let c = plan.at.put(c);
        plan.put(DIRS, Put::Line("cmd".into(), c));
    }
    for (theirs, ours) in pairs(REMEMBERED) {
        for v in ini.list(theirs).into_iter().rev() {
            let v = plan.at.put(v);
            plan.put(DIRS, Put::Remember(ours, v));
        }
    }
    drive_texts(ini, plan);
}

/// The lists text fields remember. CopyFilter is not described anywhere: it is taken for the file types of the copy window.
const REMEMBERED: &str = "MkDirHistory=mkdir NewFileHistory=neudatei SearchName=find.pat SearchIn=find.dirs \
SearchText=find.text Selection=sel RenameTemplates=renames.name RenameSearchFind=renames.find \
RenameSearchReplace=renames.replace TargetList=copy.to CopyFilter=copy.type";

/// Own texts for the drive list, `E=text`.
fn drive_texts(ini: &Ini, plan: &mut Plan) {
    let hints = ini.sec("DriveHints").iter().filter(|h| h.0.len() == 1 && !h.1.is_empty());
    let hints: Vec<_> = hints.map(|h| vec![drive_name(Path::new(&format!("{}:\\", h.0))), h.1.clone()]).collect();
    // elsewhere the drives have no letters
    if cfg!(windows) {
        hints.into_iter().for_each(|h| plan.put(DIRS, Put::Rec(drivelist::TEXTS, h)));
    } else if !hints.is_empty() {
        let text = "Texte zu Laufwerken";
        plan.lose(DIRS, format!("{} ({})", tr(plan.de, text, "Texts for drives"), hints.len()));
    }
}

fn list_style(ini: &Ini, plan: &mut Plan, titles: &[String], i: usize, side: &str) {
    let Some(all) = ini.num(side, "ShowAllDetails") else { return };
    let special = ini.num(side, "SpecialView").unwrap_or(0);
    match (all, special) {
        (0, _) => plan.put(DIRS, Put::View(i, 1)),
        (1, 0..=2) => plan.put(DIRS, Put::View(i, [0, 2, 3][special as usize])),
        (1, n) => {
            if let Some(t) = titles.get(n as usize - 3) {
                plan.put(DIRS, Put::Columns(i, t.clone()));
            }
        }
        (2, _) => plan.put(DIRS, Put::Tree(i)),
        _ => {}
    }
}

/// The open tab stands in the section of the side, the others in a list of their own.
fn tabs(ini: &Ini, plan: &mut Plan, i: usize, side: &str, open: Option<PathBuf>) {
    let sec = format!("{side}tabs");
    let extra = |lock: &str, title: &str| format!("{}\t{title}", lock.parse::<u8>().unwrap_or(0).min(2));
    let mut nums: Vec<u32> =
        ini.sec(&sec).iter().filter_map(|(k, _)| k.to_lowercase().strip_suffix("_path")?.parse().ok()).collect();
    nums.sort_unstable();
    let mut list: Vec<(PathBuf, String)> = vec![];
    for n in nums {
        let g = |k: &str| ini.get(&sec, &format!("{n}_{k}")).unwrap_or_default();
        let lock = g("options").split('|').nth(5).unwrap_or_default();
        list.push((PathBuf::from(address::expand(&plan.at.put(g("path")))), extra(lock, g("caption"))));
    }
    let g = |k: &str| ini.get(&sec, k).unwrap_or_default();
    let Some(open) = open.filter(|_| !list.is_empty()) else { return };
    let at = g("activetab").parse::<usize>().unwrap_or(0).min(list.len());
    list.insert(at, (open, extra(g("activelocked"), g("activecaption"))));
    // a folder that is gone leaves its tab behind
    let gone = |d: &Path| !d.is_dir();
    let before = list[..at].iter().filter(|t| !gone(&t.0)).count();
    for (d, x) in list {
        if gone(&d) {
            plan.lose(DIRS, format!("Tab: {}", d.display()));
            continue;
        }
        plan.put(DIRS, Put::Line(format!("tab{i}"), d.display().to_string()));
        plan.put(DIRS, Put::Line(format!("tabx{i}"), x));
    }
    plan.put(DIRS, Put::Line(format!("tabpos{i}"), before.to_string()));
}

fn servers(ftp: &Ini, plan: &mut Plan) {
    let g = |k: &str| ftp.get("General", k);
    let same = "ConnectRetries=versuche WaitDelay=verzoegerung FtpInBackground=alle_transfers_im FtpOpenIn=neu_in \
                PortFrom=port_von PortTo=port_bis PortIP=extern_adresse PortIPEnabled=port_modus_externe";
    for (theirs, ours) in pairs(same) {
        if let Some(v) = g(theirs).filter(|v| !v.is_empty()) {
            plan.set(FTP, &format!("ftp.{ours}"), v);
        }
    }
    if let Some(v) = g("FtpShowHidden") {
        plan.free(FTP, "ftp_hidden", v);
    }
    if let Some(n) = ftp.num("General", "AutoResume") {
        plan.set(FTP, "ftp.autom_wiederaufnahme_des", u8::from(n >= 0));
        plan.set(FTP, "ftp.wieder_sek", n);
    }
    if let Some(f) = g("LogFile").filter(|f| !f.is_empty()) {
        let f = plan.at.put(f);
        plan.set(FTP, "ftp.logdatei", f);
        plan.set(FTP, "ftp.erzeuge_eine_logdatei", 1);
    }
    if let Some(n) = ftp.num("General", "ModeZ") {
        plan.set(FTP, "ftp.komprimieren_waehrend_des", u8::from(n > 0));
        plan.set(FTP, "ftp.nicht_im_lan", u8::from(n == 1));
    }
    if g("PortFrom").is_some_and(|v| !v.is_empty()) {
        plan.set(FTP, "ftp.port_modus_nur", 1);
    }
    let mode = g("TransferMode").and_then(|m| ["X", "I", "A"].iter().position(|x| x.eq_ignore_ascii_case(m)));
    if let Some(m) = mode {
        plan.set(FTP, "ftp.modus", m);
    }
    if let Some(v) = ftp.get("default", "pasvmode") {
        plan.set(FTP, "ftp.standardmaessig_den_passivmo", v);
    }
    let mut had_password = firewall(ftp, plan);
    for name in ftp.list("connections") {
        had_password |= ftp.get(name, "password").is_some_and(|p| !p.is_empty());
        if let Some(e) = site(ftp, plan, name) {
            plan.put(FTP, Put::Site(Box::new(e)));
        }
    }
    if had_password {
        let text = "Passwörter der Server: bitte beim ersten Verbinden eingeben";
        plan.lose(FTP, tr(plan.de, text, "The servers' passwords: please enter them at the first connect").into());
    }
}

/// The name the one firewall server gets here.
const FIREWALL: &str = "Total Commander";

/// The kind of the firewall server, by its place in their list of ways.
/// Whether they count from 0 or 1 is not described: 0 is assumed, and the report asks to check it.
fn firewall_kind(ftp: &Ini) -> Option<ftp::ProxyKind> {
    use ftp::ProxyKind::*;
    // the ways without a counterpart: user@fwuser@host, transparent, FTP over HTTP, USER/PASS/ACCT
    let ways = [Some(User), Some(Site), Some(Open), None, None, None, Some(Socks4), Some(Socks5), None, Some(Http)];
    ftp.get("firewall", "host").filter(|h| !h.is_empty())?;
    ways.get(usize::try_from(ftp.num("firewall", "Method").unwrap_or(0)).ok()?).copied().flatten()
}

/// Takes over the firewall server; true = it has a password.
fn firewall(ftp: &Ini, plan: &mut Plan) -> bool {
    let g = |k: &str| ftp.get("firewall", k).unwrap_or_default();
    let Some(kind) = firewall_kind(ftp) else { return false };
    let (host, port) = g("host").rsplit_once(':').unwrap_or((g("host"), ""));
    let port = port.parse::<u16>().ok().filter(|p| *p > 0).unwrap_or(kind.usual_port());
    let rec = [FIREWALL, kind.record(), host, &port.to_string(), g("username"), ""];
    plan.put(FTP, Put::Rec(ftpdlg::PROXY, rec.map(String::from).to_vec()));
    let text = "Art des Firewall-Servers nur angenommen, bitte prüfen (und ein Passwort dafür neu eingeben)";
    let en = "Kind of the firewall server only assumed, please check (and enter a password for it anew)";
    plan.lose(FTP, tr(plan.de, text, en).into());
    !g("password").is_empty()
}

fn site(ftp: &Ini, plan: &mut Plan, name: &str) -> Option<ftpdlg::Entry> {
    let g = |k: &str| ftp.get(name, k).unwrap_or_default();
    let num = |k: &str| ftp.num(name, k).unwrap_or(-1);
    let host = g("host");
    let ssl = host.to_ascii_lowercase().starts_with("ftps://") || num("SpecialFlags").max(0) & 7 != 0;
    let bare = host.split_once("://").map_or(host, |h| h.1).trim_end_matches('/');
    // the last colon parts the port; an address of the new kind has its own in brackets
    let (host, port) = match bare.rsplit_once(':') {
        Some((h, p)) if !h.contains(':') || h.ends_with(']') => (h, p.parse().unwrap_or(21)),
        _ => (bare, 21),
    };
    if host.is_empty() {
        return None;
    }
    let walled = num("firewall") == 1;
    let proxy = if walled && firewall_kind(ftp).is_some() { FIREWALL } else { "" };
    if walled && proxy.is_empty() {
        let text = "Proxy-Server der Verbindung";
        plan.lose(FTP, format!("{} „{name}“", tr(plan.de, text, "The proxy of the connection")));
    }
    let (secs, cmd) = g("keepalive").split_once(',').unwrap_or((g("keepalive"), "NOOP"));
    let secs = secs.trim().parse::<u64>().ok().filter(|s| (1..=3600).contains(s));
    let (folder, title) = name.rsplit_once(['\\', '/']).unwrap_or(("", name));
    Some(ftpdlg::Entry {
        name: title.into(),
        host: host.into(),
        port,
        user: if num("anonymous") == 1 { "anonymous".into() } else { g("username").into() },
        passive: num("pasvmode") != 0,
        ssl,
        protect: false,
        pass: String::new(),
        remote: g("directory").into(),
        local: plan.at.put(g("localdir")),
        cmds: g("InitCommands").into(),
        keep: secs.is_some(),
        keep_cmd: ftpdlg::KEEP_CMDS.iter().position(|c| c.eq_ignore_ascii_case(cmd.trim())).unwrap_or(0),
        keep_secs: secs.unwrap_or(90),
        codepage: if num("Encoding") >= 0 { num("Encoding").to_string() } else { String::new() },
        mlsd: match num("MLSD") {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        },
        cache: num("CacheDirs") != 0,
        proxy: proxy.into(),
        folder: folder.replace('/', "\\"),
        ..Default::default()
    })
}

/// What has no place here at all.
fn rest(ini: &Ini, plan: &mut Plan) {
    let plugins = ["PackerPlugins", "FileSystemPlugins", "ListerPlugins", "ContentPlugins"];
    let own = |l: &&(String, String)| !l.0.starts_with('$') && !l.0.ends_with("_detect") && !l.0.ends_with("_date");
    let n: usize = plugins.iter().map(|s| ini.sec(s).iter().filter(own).count()).sum();
    if n > 0 {
        plan.lose(SET, format!("Plugins ({n})"));
    }
}

/// Everything the file `ini` and those beside it hold for us.
fn plan(ini_file: &Path, de: bool, fonts: &[(String, String)]) -> std::io::Result<Plan> {
    let mut ini = Ini::read(ini_file)?;
    if ini.sec("Configuration").is_empty() {
        let text = "Das ist keine Einstellungsdatei von Total Commander.";
        return Err(std::io::Error::other(tr(de, text, "This is not a settings file of Total Commander.")));
    }
    let mut plan = Plan { de, at: Places::new(ini_file), parts: Default::default(), lost: vec![] };
    let install = ini.get("Configuration", "InstallDir").unwrap_or_default().trim_end_matches(['\\', '/']).to_string();
    plan.at.install = install;
    ini.follow(|name| Ini::read(&plan.at.file(name)).ok());
    switches(&ini, &mut plan);
    bits(&ini, &mut plan);
    converted(&ini, &mut plan);
    viewer(&ini, &mut plan);
    colours(&ini, &mut plan);
    screen(&ini, &mut plan, fonts);
    toolbars(&ini, &mut plan, &|f| fs::read(f).ok().filter(|b| b.len() < 4 << 20).map(|b| text_of(&b)));
    menus(&ini, &mut plan);
    keys(&ini, &mut plan);
    let titles = columns(&ini, &mut plan);
    view_modes(&ini, &mut plan, &titles);
    searches(&ini, &mut plan);
    renames(&ini, &mut plan);
    folders(&ini, &mut plan, &titles);
    let named = registry("FtpIniName").map(|f| plan.at.file(&f)).filter(|f| f.is_file());
    if let Ok(ftp) = Ini::read(&named.unwrap_or_else(|| plan.at.file("wcx_ftp.ini"))) {
        servers(&ftp, &mut plan);
    }
    rest(&ini, &mut plan);
    Ok(plan)
}

// ----- putting it in -----

/// Their list, and behind it the own entries that are not in it.
fn joined(theirs: Vec<favs::Fav>, own: Vec<favs::Fav>) -> Vec<favs::Fav> {
    let mark = |f: &favs::Fav| f[0].starts_with('-') && (f[0] == "-" || favs::opens(f) || favs::closes(f));
    let mut rest: Vec<favs::Fav> = own.into_iter().filter(|f| mark(f) || !theirs.contains(f)).collect();
    // submenus that lost all their entries go too
    while let Some(n) = rest.windows(2).position(|w| favs::opens(&w[0]) && favs::closes(&w[1])) {
        rest.drain(n..n + 2);
    }
    if rest.iter().all(mark) {
        rest.clear();
    }
    let mut all = theirs;
    all.extend(rest);
    all.truncate(favs::MAX);
    all
}

impl App {
    fn import_rec(&mut self, list: &str, mut rec: Vec<String>) -> bool {
        let mut all = self.set.recs(list);
        // the password entered here stays with its firewall server
        let same = |r: &&Vec<String>| list == ftpdlg::PROXY && r.len() > 5 && r[..5] == rec[..5];
        if let Some(pass) = all.iter().find(same).map(|r| r[5].clone()) {
            rec[5] = pass;
        }
        // the first view mode is the one without a name
        if list == "modes" && all.is_empty() && rec[0] != "-" {
            all.push([vec!["-".to_string()], vec![String::new(); 10]].concat());
        }
        match all.iter().position(|r| r[0].eq_ignore_ascii_case(&rec[0])) {
            Some(n) => all[n] = rec,
            None if all.len() >= 200 => return false,
            None => all.push(rec),
        }
        self.set.set_recs(list, &all);
        true
    }

    fn import_put(&mut self, p: Put) -> bool {
        match p {
            Put::Set(k, v) => {
                self.set.load(&k, &v);
                return self.set.get(&k) == v;
            }
            Put::Free(k, v) => self.set.set_free(&k, &v),
            Put::Colour(n, c) => {
                let key = "farben.andere_farbe";
                let old = self.set.get(key).to_string();
                let mark = format!("{n}=");
                let mut all: Vec<String> =
                    old.split(',').filter(|p| p.contains('=') && !p.starts_with(&mark)).map(String::from).collect();
                all.push(format!("{n}={c}"));
                self.set.load(key, &all.join(","));
            }
            Put::Remember(field, v) => form::remember(&mut self.set, field, &v),
            Put::Window(px, max) => return self.import_window(px, max),
            Put::ModeColumns(title, mut rec) => {
                if let Some(n) = self.columns_named(&title) {
                    rec[1] = (n + 6).to_string();
                }
                return self.import_put(Put::Rec("modes", rec));
            }
            Put::Rec(list, rec) => return self.import_rec(list, rec),
            Put::Auto(dirs, title) => {
                let modes = self.set.recs("modes");
                let at = modes.iter().position(|m| m[0].eq_ignore_ascii_case(&title));
                let Some(n) = at.or(standard(&title).then_some(0)) else { return false };
                let mut rec = vec![dirs[0].clone(), n.to_string()];
                rec.extend(dirs.into_iter().flat_map(|d| [d, String::new()]));
                return self.import_put(Put::Rec("rules", rec));
            }
            Put::Line(k, v) => match k.as_str() {
                "hidden" => self.hidden = v == "1",
                "lang" => {
                    self.de = v == "de";
                    crate::update::set_german(self.de);
                }
                _ => self.conf_line(&k, &v),
            },
            Put::Button(k, b) => {
                self.bars[k].retain(|o| k != 2 || !o.name.eq_ignore_ascii_case(&b.name));
                if self.bars[k].len() >= bars::MAX {
                    return false;
                }
                self.bars[k].push(b);
            }
            Put::Menu(true, f) => self.hot.push(f),
            Put::Menu(false, f) => self.starts.push(f),
            Put::Site(e) => self.import_site(*e),
            Put::Dir(i, d) => {
                if !d.is_dir() {
                    return false;
                }
                self.panels[i].dir = d;
            }
            Put::View(i, mode) => self.panels[i].mode = mode,
            Put::Tree(i) => self.tree_set(i),
            Put::Columns(i, title) => {
                let Some(n) = self.columns_named(&title) else { return false };
                (self.panels[i].mode, self.panels[i].x.cols) = (4, n);
            }
        }
        true
    }

    /// The place of a column view in the list of them.
    fn columns_named(&self, title: &str) -> Option<usize> {
        self.set.recs("cols").iter().position(|r| r[0].eq_ignore_ascii_case(title))
    }

    fn import_window(&mut self, px: [f32; 4], max: bool) -> bool {
        // ponytail: the frame counts as part of the inside, a few points; "Save position" makes it exact
        let k = if self.x.scale > 0.0 { self.x.scale } else { 1.0 };
        let [x, y, w, h] = px.map(|n| (n / k).round());
        let Some(pos) = saved::parse_pos(&format!("{x},{y},{w},{h}")) else { return false };
        (self.pos, self.x.maxed) = (Some(pos), max);
        true
    }

    fn import_site(&mut self, mut e: ftpdlg::Entry) {
        if !e.folder.is_empty() && !self.ftps.iter().any(|f| f.dir && f.name == e.folder) {
            let line = |n: &str| [n, &"\t".repeat(18), "\t1"].concat();
            self.ftps.extend(ftpdlg::Entry::parse(&line(&e.folder)));
        }
        match self.ftps.iter_mut().find(|o| !o.dir && o.name == e.name) {
            // the password entered here stays with its server
            Some(o) => {
                if o.host == e.host && o.user == e.user {
                    (e.pass, e.protect) = (o.pass.clone(), o.protect);
                }
                *o = e;
            }
            None => self.ftps.push(e),
        }
    }

    /// Saves a copy of the settings, takes over the areas ticked, and tells what came of it.
    fn import_apply(&mut self, plan: Plan, on: [bool; AREAS.len()]) -> std::io::Result<Report> {
        let copy = self.import_backup()?;
        let mut report = Report { copy, done: vec![], lost: vec![], undone: String::new() };
        self.import_clear(&plan, on);
        let new_tabs = plan.brings(on, DIRS, |p| matches!(p, Put::Line(k, _) if k.starts_with("tab")));
        let own = [true, false]
            .map(|hot| plan.brings(on, MENUS, |p| matches!(p, Put::Menu(h, _) if *h == hot)))
            .into_iter()
            .zip([&mut self.hot, &mut self.starts])
            .map(|(new, l)| if new { Some(std::mem::take(l)) } else { None })
            .collect::<Vec<_>>();
        for (a, part) in plan.parts.into_iter().enumerate().filter(|(a, _)| on[*a]) {
            self.import_part(a, part, plan.de, &mut report);
        }
        report.lost.extend(plan.lost.into_iter().filter(|l| on[l.0]).map(|l| l.1));
        for (old, list) in own.into_iter().zip([&mut self.hot, &mut self.starts]) {
            if let Some(old) = old {
                *list = joined(std::mem::take(list), old);
            }
        }
        if new_tabs {
            self.conf_done();
        } else {
            self.opts_changed();
            self.reload();
        }
        self.start_state = ([0, 1].map(|i| self.panels[i].dir.clone()), [0, 1].map(|i| self.panels[i].mode));
        self.set.set_free(ASKED, "1");
        self.save_conf();
        Ok(report)
    }

    /// Empties what `plan` replaces rather than adds to: a bar and the tabs of a side.
    fn import_clear(&mut self, plan: &Plan, on: [bool; AREAS.len()]) {
        for (k, bar) in self.bars.iter_mut().enumerate().take(2) {
            if plan.brings(on, BARS, |p| matches!(p, Put::Button(n, _) if *n == k)) {
                bar.clear();
            }
        }
        for i in 0..2 {
            if plan.brings(on, DIRS, |p| matches!(p, Put::Line(k, _) if *k == format!("tab{i}"))) {
                self.tabs[i].clear();
                self.tab[i] = 0;
            }
        }
    }

    /// Takes over the values of area `a` and notes in `report` how many went.
    fn import_part(&mut self, a: usize, part: Vec<Put>, de: bool, report: &mut Report) {
        let (all, mut good) = (part.len(), 0);
        for p in part {
            good += usize::from(self.import_put(p));
        }
        if all > 0 {
            report.done.push(tr(de, AREAS[a].0, AREAS[a].1).to_string() + &format!(": {good}"));
        }
        if good < all {
            let text = tr(de, "Werte, die hier nicht passen", "values that do not fit here");
            report.lost.push(format!("{}: {} {text}", tr(de, AREAS[a].0, AREAS[a].1), all - good));
        }
    }

    /// The settings as they are now, in a file beside the settings file.
    fn import_backup(&mut self) -> std::io::Result<PathBuf> {
        // the picture mode and the tests keep no settings
        if self.shot.is_some() {
            return Ok(PathBuf::new());
        }
        self.try_save_conf()?;
        let own = conf_path().ok_or(std::io::ErrorKind::NotFound)?;
        let now = jiff::ZonedDateTime::now().strftime("%Y-%m-%d_%H%M%S");
        let copy = own.with_file_name(format!("twin-panel_{now}.json"));
        fs::copy(&own, &copy)?;
        // the servers can have a file of their own
        if let Some(f) = startargs::SERVERS.get() {
            fs::copy(f, copy.with_extension("ftp"))?;
        }
        Ok(copy)
    }

    /// Puts the copy made before the import back and starts from it.
    fn import_undo(&mut self, copy: &Path) -> std::io::Result<()> {
        let own = conf_path().ok_or(std::io::ErrorKind::NotFound)?;
        fs::copy(copy, own)?;
        if let Some(f) = startargs::SERVERS.get() {
            fs::copy(copy.with_extension("ftp"), f)?;
        }
        *self = App::new(None);
        self.set.set_free(ASKED, "1");
        self.save_conf();
        Ok(())
    }

    /// Asks once after a start, and only when there is something to take over.
    pub fn import_frame(&mut self) {
        if self.shot.is_some() || cfg!(test) || std::mem::replace(&mut self.x.import_asked, true) {
            return;
        }
        if self.set.free(ASKED) != "1" && matches!(self.dlg, Dlg::None) {
            if let Some(f) = find() {
                self.import_read(f, true);
            }
        }
    }

    /// The menu entry: with the file found, the one under the cursor, or an empty field.
    pub fn import_open(&mut self) {
        let p = &self.panels[self.active];
        let here = p.cur().filter(|e| e.name.to_lowercase().ends_with(".ini")).map(|e| p.dir.at(&e.name));
        match here.filter(|f| f.is_file()).or_else(find) {
            Some(f) => self.import_read(f, false),
            None => self.tool(Import::new(String::new(), None, false)),
        }
    }

    fn import_read(&mut self, file: PathBuf, asked: bool) {
        let de = self.de;
        self.spawn_reading(tr(de, "Einstellungen lesen", "Reading the settings"), move |_, _| {
            let r = plan(&file, de, &more::font_files()).map_err(|e| e.to_string());
            Out::Then(Box::new(move |app| {
                let mut t = Import::new(file.display().to_string(), None, asked);
                match r {
                    Ok(p) => t = Import::new(file.display().to_string(), Some(p), asked),
                    Err(e) => t.bad = e,
                }
                app.tool(t);
            }))
        });
    }
}

// ----- the windows -----

struct Import {
    file: String,
    plan: Option<Plan>,
    on: [bool; AREAS.len()],
    /// opened by the program itself: then the text says what this is about
    asked: bool,
    bad: String,
}

impl Import {
    fn new(file: String, plan: Option<Plan>, asked: bool) -> Import {
        let on = std::array::from_fn(|a| plan.as_ref().is_some_and(|p| !p.parts[a].is_empty()));
        Import { file, plan, on, asked, bad: String::new() }
    }

    fn body(&mut self, ui: &mut egui::Ui, de: bool, read: &mut bool) {
        ui.set_width(460.0);
        more::title(
            ui,
            tr(de, "Einstellungen aus Total Commander übernehmen", "Take over the settings of Total Commander"),
        );
        if self.asked {
            let text = "Auf diesem Computer gibt es Einstellungen von Total Commander. Sollen sie übernommen werden? \
                        Später geht das über Konfigurieren > Aus Total Commander übernehmen.";
            let en = "There are settings of Total Commander on this computer. Do you want to take them over? \
                      Later you can do so with Configuration > Take over from Total Commander.";
            ui.label(tr(de, text, en));
        }
        ui.horizontal(|ui| {
            ui.label("wincmd.ini:");
            let r = ui.add(egui::TextEdit::singleline(&mut self.file).desired_width(280.0));
            *read = more::push(ui, tr(de, "Lesen", "Read")) || r.lost_focus() && r.changed();
        });
        more::wrong(ui, de, &self.bad);
        ui.separator();
        for (a, (d, e)) in AREAS.iter().enumerate() {
            let n = self.plan.as_ref().map_or(0, |p| p.parts[a].len());
            let text = format!("{} ({n})", tr(de, d, e));
            ui.add_enabled(n > 0, egui::Checkbox::new(&mut self.on[a], text));
        }
        ui.separator();
        ui.label(tr(
            de,
            "Die Dateien von Total Commander werden nur gelesen. Die jetzigen Einstellungen werden vorher gesichert.",
            "The files of Total Commander are only read. A copy of the present settings is made first.",
        ));
    }
}

impl form::Tool for Import {
    fn show(&mut self, app: &mut App, ctx: &egui::Context, enter: bool) -> bool {
        let (de, mut read, mut go, mut no) = (app.de, false, enter, false);
        let r = more::modal(ctx, "import").show(ctx, |ui| {
            self.body(ui, de, &mut read);
            ui.separator();
            more::buttons(ui, |ui| {
                let ready = self.plan.is_some() && self.on.contains(&true);
                go = more::push_if(ui, ready, tr(de, "Übernehmen", "Take over")) || go && ready;
                no = more::push(ui, tr(de, "Nicht jetzt", "Not now"));
            });
        });
        if read {
            app.import_read(PathBuf::from(self.file.trim()), self.asked);
            return false;
        }
        if go {
            let plan = self.plan.take();
            match plan.map(|p| app.import_apply(p, self.on)) {
                Some(Ok(r)) => app.tool(r),
                Some(Err(e)) => app.error(e),
                None => {}
            }
            return false;
        }
        let close = no || r.should_close();
        if close && self.asked {
            app.set.set_free(ASKED, "1");
            app.save_conf();
        }
        !close
    }
}

/// What was taken over and what was not.
struct Report {
    copy: PathBuf,
    done: Vec<String>,
    lost: Vec<String>,
    /// why going back failed
    undone: String,
}

impl form::Tool for Report {
    fn show(&mut self, app: &mut App, ctx: &egui::Context, enter: bool) -> bool {
        let (de, mut ok, mut back) = (app.de, enter, false);
        let r = more::modal(ctx, "import").show(ctx, |ui| {
            ui.set_width(460.0);
            more::title(ui, tr(de, "Übernommen", "Taken over"));
            self.done.iter().for_each(|l| _ = ui.label(l));
            if !self.lost.is_empty() {
                ui.add_space(step::S);
                more::title(ui, tr(de, "Nicht übernommen", "Not taken over"));
                egui::ScrollArea::vertical().max_height(180.0).auto_shrink([false, true]).show(ui, |ui| {
                    self.lost.iter().for_each(|l| _ = ui.label(l));
                });
            }
            ui.separator();
            ui.label(format!("{} {}", tr(de, "Vorherige Einstellungen:", "Settings before:"), self.copy.display()));
            more::wrong(ui, de, &self.undone);
            ui.separator();
            more::buttons(ui, |ui| {
                ok |= more::push(ui, "OK");
                back = more::push(ui, tr(de, "Rückgängig machen", "Undo"));
            });
        });
        if back {
            return match app.import_undo(&self.copy) {
                Ok(()) => false,
                Err(e) => {
                    self.undone = e.to_string();
                    true
                }
            };
        }
        !ok && !r.should_close()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn special_keys_are_found_by_their_place() {
        assert_eq!(
            ["US[{", "[", "4", "US;:", "COMMA", "X"].map(oem_number),
            [Some(0xDB), Some(0xDB), Some(0xDB), Some(0xBA), Some(0xBC), None]
        );
        // every keyboard has a comma key of its own; alone it types
        assert_eq!((key("CA+OEM_COMMA", false).as_deref(), key("OEM_COMMA", false)), (Some("CTRL+ALT+,"), None));
        assert_eq!(key("CS+OEM_US-_", false).as_deref(), Some("CTRL+SHIFT+-"));
        #[cfg(not(windows))]
        assert_eq!(key("A+OEM_US[{", false).as_deref(), Some("ALT+["));
    }

    #[test]
    fn a_firewall_server_comes_along() {
        let ways = |m: &str| firewall_kind(&Ini::parse(&format!("[Firewall]\nhost=p.example:80\nMethod={m}\n")));
        assert_eq!((ways("0"), ways("7")), (Some(ftp::ProxyKind::User), Some(ftp::ProxyKind::Socks5)));
        assert_eq!((ways("4"), ways("10"), ways("-1"), firewall_kind(&Ini::default())), (None, None, None, None));
    }

    #[test]
    fn tables_name_real_settings() {
        let known = |k: &str| assert!(super::super::conf::slot(k).is_some(), "{k}");
        for ([_, page], list) in rows(SAME) {
            pairs(list).for_each(|p| known(&format!("{page}.{}", p.1)));
        }
        for ([_, page, _], list) in rows(BITS) {
            pairs(list).for_each(|p| known(&format!("{page}.{}", p.1)));
        }
        assert!(rows::<2>(SAME).count() > 15 && rows::<3>(BITS).count() == 15);
    }

    #[test]
    fn values_are_read_as_they_are_meant() {
        assert_eq!(colour("255").as_deref(), Some("#ff0000"));
        assert_eq!(colour("$102030").as_deref(), Some("#302010"));
        assert_eq!((colour("-1").as_deref(), colour("x")), (Some("0"), None));
        assert_eq!(key("CAS+F2", false).as_deref(), Some("CTRL+ALT+SHIFT+F2"));
        assert_eq!(key("a", true).as_deref(), Some("WIN+A"));
        assert_eq!((key("C++", false).as_deref(), key("C+OEM_X", false)), (Some("CTRL++"), None));
        assert_eq!((bare_dir("c:\\a#1\\ #12,b.txt"), bare_dir("c:\\c#\\")), ("c:\\a#1\\", "c:\\c#\\"));
        assert_eq!(first_word("\"c:\\a b\" -x y"), ("\"c:\\a b\"", "-x y"));
        assert_eq!(
            (field("[=tc.size.bkM2]"), field("[=tc.writedate.D.M.Y]"), field("[=x.y]")),
            (Some(0), Some(7), None)
        );
        // one line in the old code page, one in UTF-8 with its mark
        assert_eq!(text_of(b"a=\xfc\nb=\xef\xbb\xbf\xc3\xbc"), "a=ü\nb=ü");
        let root = Path::new("/w");
        assert_eq!(
            wine_path(root, "cd c:\\a\\b"),
            "cd /w/drive_c/a/b".replace("/w/drive_c", &root.join("drive_c").to_string_lossy())
        );
        assert_eq!(wine_path(root, "z:\\home\\me"), "/home/me");
        assert_eq!(wine_path(root, "http://x"), "http://x");
    }

    #[test]
    fn redirected_sections_come_from_their_files() {
        let mut ini = Ini::parse(
            "[Configuration]\nAlternateUserIni=u.ini\n[user]\nmenu1=old\n[Colors]\nRedirectSection=c.ini\n[left]\nRedirectSection=0\npath=x",
        );
        ini.follow(|f| {
            Some(Ini::parse(if f == "u.ini" {
                "[user]\nmenu1=new\n[left]\npath=y\n[Packer]\nZIP=z"
            } else {
                "[Colors]\nForeColor=1"
            }))
        });
        assert_eq!((ini.get("USER", "Menu1"), ini.get("Colors", "forecolor")), (Some("new"), Some("1")));
        assert_eq!((ini.get("left", "path"), ini.get("Packer", "ZIP")), (Some("x"), None));
    }

    #[test]
    fn own_entries_stay_behind_theirs() {
        let f = |t: &str| favs::fav(t, t, "");
        let own = vec![f("a"), f("-Sub"), f("b"), f("--"), f("-Own"), f("c"), f("--")];
        let all = joined(vec![f("a"), f("b")], own);
        assert_eq!(all.iter().map(|x| x[0].as_str()).collect::<Vec<_>>(), ["a", "b", "-Own", "c", "--"]);
        // a second time nothing is added
        assert_eq!(joined(vec![f("a"), f("b")], all.clone()), all);
    }

    #[test]
    fn a_whole_set_of_files_is_taken_over() {
        let mut r =
            super::super::e2e::Rig::new("import", &[("tc/", ""), ("one/x.txt", "x"), ("two/", ""), ("three/", "")]);
        let d = |n: &str| r.p(n).display().to_string();
        let (one, two, three) = (d("one"), d("two"), d("three"));
        let ini = format!(
            "[Configuration]\nInstallDir=C:\\tc\nUseTrash=0\nUseRightButton=1\nCustomDateFormat=2\nAlignedX=1\nSizeStyle=77\n\
             DirTabOptions=3\nShowHiddenSystem=2\nCustomSeparators=0-0,\n\
             [left]\npath={one}\nShowAllDetails=1\nSpecialView=3\n[right]\npath={two}\nShowAllDetails=0\nsortorder=2\nNegative Sortorder=1\n\
             [lefttabs]\n0_path={three}\n0_caption=Drei\n0_options=1|0|0|0|0|1\n1_path={three}x\nactivetab=1\n\
             [LeftHistory]\n0={one}\n1={three}\n[Command line history]\n0=new\n1=old\n\
             [Colors]\nForeColor=255\nCompareText=16711680\nColorFilter1=*.exe\nColorFilter1Color=65280\n\
             [CustomFields]\nTitles=Meine|\nHeaders1=Bytes\\nPlugin\\nDatum\nWidths1=200,30,-60,10,90\n\
             Contents1=[=tc.size.bytes]\\n[=audio.len]\\n[=tc.writedate.D.M.Y]\n\
             [ViewModes]\n0_name=<default>\n0_options=0|-1\n1_name=Rot\n1_options=1|2|1|1,-4|255|-1|-1|-1|-1|-1\n1_commands=cm_SrcThumbs\n\
             2_name=Ast\n2_options=2|-1\n3_name=Breit\n3_options=5|-1\n4_name=Klein\n4_options=4|-1\n\
             [ViewModeSwitch]\nEnabled=1\n0_rules=+{three}||+*xyz\n0_mode=1\n1_rules=A\n1_mode=1\n\
             [Searches]\nBig one_SearchFor=*.iso\nBig one_SearchIn={one};{two}\nBig one_SearchText=\n\
             Big one_SearchFlags=1|002002000021|||3|1|1|700|2|22122|0000|2|\n\
             [rename]\nMine_name=[N]-[C]\nMine_ext=[E]\nMine_search=a\nMine_replace=b\nMine_params=2|5|10|3\n\
             [DirMenu]\nmenu1=&Eins\ncmd1=cd {one}\nmenu2=-Mehr\nmenu3=Tool\ncmd3=%COMMANDER_PATH%\\x.exe\nparam3=-a\nmenu4=--\n\
             [user]\nmenu1=Fehlt\ncmd1=cm_GibtEsNicht\n\
             [Shortcuts]\nC+F5=cm_SelectAll\nC+F6=cm_LeftOpenDrives\nC+F6_params=c:\\\nOEM_5=cm_List\nC+OEM_COMMA=cm_List\n[Alias]\nalle=cm_SelectAll x\n\
             [Associations]\nFilter1=*.abc\nFilter1_open=\"\"C:\\e.exe\" \"%1\"\"\nFilter1_Ansehen=v.exe\n\
             [PackerPlugins]\nx=1,x.wcx\n[MkDirHistory]\n0=neu\n1=alt\n[CopyFilter]\n0=*.txt\n[DriveHints]\nQ=Ablage\n\
             [1920x1080 (8x16)]\nx=40\ny=20\ndx=2000\ndy=1400\nmaximized=0\nDivider=300\nFontName=Gibt es nicht\nFontSize=10\n"
        );
        let put = |n: &str, t: &str| fs::write(r.p("tc").join(n), t).unwrap();
        put("wincmd.ini", &ini);
        put("default.bar", "[Buttonbar]\nButtoncount=2\ncmd1=cm_List\nbutton1=wcmicons.dll,3\ncmd2=%commander_path%\\a.exe\nbutton2=a.exe\n");
        put("usercmd.ini", "[em_test]\ncmd=cm_List\nmenu=Mein\n[em_two]\ncmd=x\niconic=1\n");
        // any value will do: it is only told that there is one
        let hidden = "0".repeat(4);
        let servers = format!(
            "[General]\nTransferMode=A\nAutoResume=-1\n[connections]\n1=Web\n2=Work\\Two\n[Web]\nhost=ftp.example.com:2121\n\
             username=me\npassword={hidden}\npasvmode=0\nkeepalive=60,PWD\nfirewall=1\n\
             [Firewall]\nhost=proxy.example.com:1080\nusername=me\npassword={hidden}\nMethod=7\n[Work\\Two]\nhost=ftps://b.example.com\nanonymous=1\n"
        );
        put("wcx_ftp.ini", &servers);
        r.app.hot = vec![favs::fav("Own", "cd own", "")];
        r.app.x.scale = 2.0;
        let p = plan(&r.p("tc").join("wincmd.ini"), true, &[]).unwrap();
        let sites = |p: &Plan| p.parts[FTP].iter().filter(|p| matches!(p, Put::Site(_))).count();
        // on Windows the registry of this computer can name another FTP file
        let has_sites = sites(&p) == 2;
        let report = r.app.import_apply(p, [true; AREAS.len()]).unwrap();
        r.settle();
        let a = &r.app;
        assert_eq!((a.set.get("kopieren.f8_entf_loescht"), a.set.get("format.datumsformat")), ("0", "3"));
        assert_eq!((a.set.get("operation.markieren_mit_der"), a.hidden), ("0", true));
        assert_eq!((a.set.get("tabs.tabs_auf_mehreren"), a.set.get("tabs.strg_auf_oeffnet")), ("1", "0"));
        assert_eq!((a.set.get("farben.text"), a.set.free("split")), ("#ff0000", "30"));
        assert!(a.set.get("farben.andere_farbe").contains("9=#0000ff"));
        assert_eq!(a.set.recs("types"), [["*.exe", "#00ff00"]]);
        assert_eq!(a.set.recs("cols"), [["Meine", "Bytes", "90", "1", "4", "Datum", "135", "0", "7"]]);
        assert_eq!(a.set.recs("modes")[1][..6], ["Rot", "2", "3", "1", "name,-date", "#ff0000"]);
        assert_eq!(a.set.recs("modes")[0][..2], ["-", "1"]);
        let looks: Vec<_> = a.set.recs("modes")[2..].iter().map(|m| m[1].clone()).collect();
        assert_eq!(looks, ["5", "6", "4"]);
        assert_eq!(form::history(&a.set, "mkdir"), ["neu", "alt"]);
        assert_eq!(form::history(&a.set, "copy.type"), ["*.txt"]);
        assert_eq!((a.pos, a.x.maxed), (Some([20.0, 10.0, 1000.0, 700.0]), false));
        if cfg!(windows) {
            assert_eq!(a.set.recs(drivelist::TEXTS), [["q", "Ablage"]]);
        }
        assert_eq!(a.panels[1].sort, (2, true));
        assert_eq!(a.set.recs("rules"), [[three.as_str(), "1", three.as_str(), "", "*xyz", ""]]);
        let (name, q) = find::saved(&a.set).remove(0);
        assert_eq!((name.as_str(), q.pat.as_str(), q.dirs), ("Big one", "*.iso", format!("{one};{two}")));
        assert_eq!((q.archives, q.newer_on, q.newer, q.newer_unit), (true, true, 3, 2));
        assert_eq!((q.size_on, q.size_op, q.size, q.size_unit), (true, 1, 700, 2));
        assert_eq!((q.attrs[..3].to_vec(), q.depth, q.text_on), (vec![None, None, Some(true)], 2, false));
        assert_eq!(q.enc, [true, false, false, true, false, false]);
        let rule = renamer::load(&a.set, "Mine").unwrap();
        assert_eq!((rule.name.as_str(), rule.find.as_str(), rule.case), ("[N]-[C]", "a", 2));
        assert_eq!((rule.start, rule.step, rule.digits), (5, 10, 3));
        assert_eq!((a.panels[0].mode, a.panels[0].x.cols, a.panels[1].mode), (4, 0, 1));
        assert_eq!((a.panels[0].dir.clone(), a.panels[1].dir.clone()), (r.p("one"), r.p("two")));
        assert_eq!((a.tabs[0].len(), a.tab[0]), (2, 1));
        assert_eq!(
            (a.tabs[0][0].dir.clone(), a.tabs[0][0].x.title.as_str(), a.tabs[0][0].x.lock),
            (r.p("three"), "Drei", 1)
        );
        assert_eq!(a.cmd_hist, ["new", "old"]);
        assert_eq!(a.hot.iter().map(|f| f[0].as_str()).collect::<Vec<_>>(), ["&Eins", "-Mehr", "Tool", "--", "Own"]);
        assert_eq!(a.hot[2][1], "C:\\tc\\x.exe -a");
        let keys =
            [["CTRL+F5", "cm_SelectAll", ""], ["CTRL+F6", "cm_LeftOpenDrives", "c:\\"], ["CTRL+,", "cm_List", ""]];
        assert_eq!(a.set.recs("keys"), keys);
        assert_eq!(a.set.recs("alias"), [["alle", "cm_SelectAll", "x"]]);
        assert_eq!(a.set.recs("assoc"), [["*.abc", "open", "open", "\"C:\\e.exe\" \"%1\"", "Ansehen", "v.exe"]]);
        assert_eq!(a.bars[0].len(), 2);
        assert_eq!((a.bars[0][0].icon.as_str(), a.bars[0][1].cmd.as_str()), ("", "C:\\tc\\a.exe"));
        assert_eq!(
            a.bars[2].iter().map(|b| (b.name.as_str(), b.show)).collect::<Vec<_>>(),
            [("em_test", 0), ("em_two", 1)]
        );
        if has_sites {
            let f: Vec<_> = a.ftps.iter().map(|e| (e.name.as_str(), e.host.as_str(), e.port, e.dir)).collect();
            assert_eq!(
                f,
                [("Web", "ftp.example.com", 2121, false), ("Work", "", 21, true), ("Two", "b.example.com", 21, false)]
            );
            assert_eq!(
                (a.ftps[0].passive, a.ftps[0].keep_cmd, a.ftps[0].keep_secs, a.ftps[0].pass.as_str()),
                (false, 1, 60, "")
            );
            assert_eq!((a.ftps[0].proxy.as_str(), a.ftps[2].proxy.as_str()), (FIREWALL, ""));
            let wall = [FIREWALL, "socks", "proxy.example.com", "1080", "me", ""];
            assert_eq!(a.set.recs(ftpdlg::PROXY), [wall]);
            assert_eq!(
                (a.ftps[2].ssl, a.ftps[2].folder.as_str(), a.ftps[2].user.as_str()),
                (true, "Work", "anonymous")
            );
        }
        let lost = report.lost.join("\n");
        for part in [
            "cm_GibtEsNicht",
            "OEM_5",
            "audio.len",
            "Plugins (1)",
            "Gibt es nicht",
            "Einstellungen: 1 ",
            "Tab: ",
            "Ansichtsmodus (1)",
            "Ansichtsmodus „Breit“",
        ] {
            assert!(lost.contains(part), "{part} in {lost}");
        }
        // the files are only read, and a second time changes nothing
        assert_eq!(fs::read_to_string(r.p("tc").join("wincmd.ini")).unwrap(), ini);
        let before = r.app.conf_extra();
        r.app.x.scale = 2.0;
        let p = plan(&r.p("tc").join("wincmd.ini"), true, &[]).unwrap();
        r.app.import_apply(p, [true; AREAS.len()]).unwrap();
        r.settle();
        let same = |s: &str| {
            s.lines().filter(|l| !l.starts_with("hist") && !l.starts_with("cmd=")).collect::<Vec<_>>().join("\n")
        };
        assert_eq!(same(&r.app.conf_extra()), same(&before));
    }

    /// Real settings files are needed here, so the test runs once more in a process with a folder of its own for them.
    #[test]
    fn an_import_can_be_taken_back() {
        let Some(base) = std::env::var_os("TWIN_PANEL_IMPORT_TEST").map(PathBuf::from) else {
            let base = std::env::temp_dir().join(format!("twin-panel-test-undo-{}", std::process::id()));
            fs::create_dir_all(&base).unwrap();
            let mut again = std::process::Command::new(std::env::current_exe().unwrap());
            again.args(["--exact", "import::tests::an_import_can_be_taken_back", "--nocapture"]);
            for var in ["APPDATA", "LOCALAPPDATA", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "HOME", "TWIN_PANEL_IMPORT_TEST"]
            {
                again.env(var, &base);
            }
            let out = again.output().unwrap();
            fs::remove_dir_all(&base).unwrap();
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
            return;
        };
        let own = conf_path().unwrap();
        assert!(own.starts_with(&base));
        let mut app = App::new(None);
        app.hot = vec![favs::fav("Own", "cd own", "")];
        app.set.load("farben.text", "#123456");
        app.save_conf();
        let before = app.conf_extra();
        let ini = "[Configuration]\nUseTrash=0\n[Colors]\nForeColor=255\n[DirMenu]\nmenu1=Theirs\ncmd1=cd x\n";
        fs::write(base.join("wincmd.ini"), ini).unwrap();
        let p = plan(&base.join("wincmd.ini"), true, &[]).unwrap();
        let report = app.import_apply(p, [true; AREAS.len()]).unwrap();
        assert!(report.copy.is_file());
        assert_eq!((app.set.get("farben.text"), app.hot.len()), ("#ff0000", 2));
        assert!(fs::read_to_string(&own).unwrap().contains("Theirs"));
        // a program started now begins with what was taken over
        assert_eq!(App::new(None).hot.len(), 2);
        app.import_undo(&report.copy).unwrap();
        assert_eq!((app.set.get("farben.text"), app.hot.len()), ("#123456", 1));
        let bare = |s: &str| s.lines().filter(|l| !l.contains(ASKED)).map(String::from).collect::<Vec<_>>();
        assert_eq!(bare(&app.conf_extra()), bare(&before));
        assert_eq!(app.set.free(ASKED), "1");
        assert!(!fs::read_to_string(&own).unwrap().contains("Theirs"));
    }
}
