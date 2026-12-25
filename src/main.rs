#![windows_subsystem = "windows"]
//! Twin Panel: a two-panel file manager. Window, keys, menus and dialogs live here.
mod address;
mod admin;
#[cfg(all(unix, not(target_os = "macos")))]
mod apps;
mod arcedit;
mod arcfmt;
mod arch;
mod arcwin;
mod assoc;
mod attrdlg;
mod bars;
mod branch;
#[cfg(all(unix, not(target_os = "macos")))]
mod bus;
mod clip;
mod cmds;
mod cmpdlg;
mod codec;
mod complete;
mod conf;
#[rustfmt::skip]
mod conf_data;
mod confpages;
mod copydlg;
mod dialogs;
#[cfg(all(unix, not(target_os = "macos")))]
mod disks;
mod dnd;
mod drivelist;
mod fastsearch;
mod favs;
mod filter;
mod find;
mod folder;
mod foldersizes;
mod form;
mod fsops;
mod ftp;
mod ftpcopy;
mod ftpdlg;
mod ftpget;
mod ftplink;
mod ftppanel;
mod ftptemp;
mod hash;
mod history;
mod icons;
mod import;
mod jobsound;
#[cfg(all(unix, not(target_os = "macos")))]
mod keyring;
mod keys;
mod listing;
mod lists;
#[cfg(all(unix, not(target_os = "macos")))]
mod lnx;
mod locale;
mod marks;
mod mech;
mod menucmds;
mod menus;
mod modes;
mod more;
mod names;
#[cfg(all(unix, not(target_os = "macos")))]
mod net;
mod newnames;
mod oplog;
mod osdrag;
mod overask;
mod pack;
mod panes;
mod params;
mod picks;
#[rustfmt::skip]
mod picks_data;
mod place;
mod props;
mod raw;
mod renamer;
#[cfg(all(unix, not(target_os = "macos")))]
mod rights;
mod runas;
mod saved;
mod sound;
mod startargs;
mod syncdlg;
mod sys;
mod tabs;
mod theme;
mod thumbs;
mod tools;
#[cfg(all(unix, not(target_os = "macos")))]
mod trashwin;
mod tray;
mod tree;
mod update;
mod usermenu;
mod viewer;
mod views;
mod watch;
#[cfg(all(unix, not(target_os = "macos")))]
mod wldrag;
mod work;
#[cfg(all(unix, not(target_os = "macos")))]
mod xdnd;

use crate::raw::{At, Raw};
use eframe::egui::{
    self, pos2, vec2, Align2, Color32, FontId, Key, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, UiBuilder,
};
use fsops::{Entry, Job};
use icons::{icon, icon_at};
use rust_bausteine::look;
use rust_bausteine::settings::Problem;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

const fn rgb(r: u8, g: u8, b: u8) -> Color32 {
    Color32::from_rgb(r, g, b)
}
/// Marked files on white: as red as it can be and still 5 : 1 against the paper.
const RED: Color32 = rgb(215, 0, 0);
const ROW: f32 = 17.0;
const DIGIT_GAP: f32 = -0.45;
const VIEW_MAX: u64 = 16 << 20;

fn tr<'a>(de: bool, a: &'a str, b: &'a str) -> &'a str {
    if de {
        a
    } else {
        b
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Cmd {
    Reread,
    Open,
    Parent,
    Root,
    Back,
    Forward,
    View,
    Edit,
    Copy,
    Move,
    MkDir,
    Delete,
    DeleteHard,
    Pack,
    Unpack,
    Search,
    SelGroup,
    UnselGroup,
    SelAll,
    UnselAll,
    Invert,
    SelExt,
    Sort(u8),
    Reverse,
    Swap,
    Match,
    Hidden,
    CopyNames,
    CopyPaths,
    CalcSpace,
    NewFile,
    Rename,
    Props,
    Shell,
    Desktop,
    Cd,
    Exit,
    About,
    Keys,
    Lang,
    Attr,
    TestZip,
    Diff,
    Assoc,
    InternalAssoc,
    OpenWith,
    MultiRename,
    Note,
    Print,
    Split,
    Combine,
    Encode,
    Decode,
    SumMake,
    SumCheck,
    SelSave,
    SelRestore,
    SelToFile,
    SelFromFile,
    CopyDetails,
    CmpDirs,
    CmpHide,
    CdTree,
    VolLabel,
    SysInfo,
    Sync,
    Hotlist,
    Branch,
    Transfers,
    NetMap,
    NetUnmap,
    Share,
    Unshare,
    FtpList,
    FtpNew,
    FtpOff,
    /// list style: 0 full, 1 brief, 2 comments, 3 thumbnails
    Mode(u8),
    Tree,
    Quick,
    Vertical,
    NewTab,
    CloseTab,
    /// closes every tab of the side but the open one
    CloseTabs,
    /// internal viewer with the file under the cursor
    ViewCur,
    /// the external viewer of the settings
    ViewExt,
    /// next (1) or previous (-1) folder tab
    Tab(i8),
    Options,
    EditBar,
    SavePos,
    EditStart,
    /// entry of the start menu
    Start(usize),
    /// the commands of cmds.rs
    X(cmds::X),
}

/// (German, English, shortcut, command). No command = shown greyed out, not built.
type Item = (&'static str, &'static str, &'static str, Option<Cmd>);
const SEP: Item = ("-", "", "", None);
const MENUS: &[(&str, &str, &[Item])] = &[
    (
        "Dateien",
        "Files",
        &[
            ("Dateiattribute ändern...", "Change attributes...", "", Some(Cmd::Attr)),
            ("Packen...", "Pack...", "Alt+F5", Some(Cmd::Pack)),
            ("Entpacken...", "Unpack...", "Alt+F9", Some(Cmd::Unpack)),
            ("Teste Archiv(e)...", "Test archive(s)...", "Alt+Umschalt+F9", Some(Cmd::TestZip)),
            ("Vergleich nach Inhalt...", "Compare by content...", "", Some(Cmd::Diff)),
            ("Verknüpfen...", "Associate with...", "", Some(Cmd::Assoc)),
            ("Eigenschaften...", "Properties...", "Alt+Enter", Some(Cmd::Props)),
            ("Speicherbedarf ermitteln...", "Calculate occupied space...", "Strg+L", Some(Cmd::CalcSpace)),
            ("Mehrere umbenennen...", "Rename several files...", "Strg+M", Some(Cmd::MultiRename)),
            ("Kommentar bearbeiten...", "Edit comment...", "Strg+Z", Some(Cmd::Note)),
            ("Drucken", "Print", "", Some(Cmd::Print)),
            SEP,
            ("Datei aufspalten...", "Split file...", "", Some(Cmd::Split)),
            ("Dateien zusammenfügen...", "Combine files...", "", Some(Cmd::Combine)),
            ("Datei codieren...", "Encode file...", "", Some(Cmd::Encode)),
            ("Datei decodieren...", "Decode file...", "", Some(Cmd::Decode)),
            ("Erzeuge Prüfsummen...", "Create checksums...", "", Some(Cmd::SumMake)),
            ("Verifiziere Prüfsummen", "Verify checksums", "", Some(Cmd::SumCheck)),
            SEP,
            ("Beenden", "Exit", "Alt+F4", Some(Cmd::Exit)),
        ],
    ),
    (
        "Markieren",
        "Mark",
        &[
            ("Gruppe markieren...", "Select group...", "Num +", Some(Cmd::SelGroup)),
            ("Gruppenauswahl rückgängig...", "Unselect group...", "Num -", Some(Cmd::UnselGroup)),
            ("Alle Dateien markieren", "Select all", "Strg Num +", Some(Cmd::SelAll)),
            ("Keine Datei markieren", "Unselect all", "Strg Num -", Some(Cmd::UnselAll)),
            ("Auswahl umkehren", "Invert selection", "Num *", Some(Cmd::Invert)),
            (
                "Alle Dateien mit gleicher Erweiterung markieren",
                "Select all with same extension",
                "Alt Num +",
                Some(Cmd::SelExt),
            ),
            SEP,
            ("Auswahl merken", "Save selection", "", Some(Cmd::SelSave)),
            ("Auswahl wiederherstellen", "Restore selection", "Num /", Some(Cmd::SelRestore)),
            ("Auswahl in Datei speichern", "Save selection to file", "", Some(Cmd::SelToFile)),
            ("Auswahl aus Datei laden", "Load selection from file", "", Some(Cmd::SelFromFile)),
            SEP,
            ("Kopiere markierte Namen in Zwischenablage", "Copy selected names to clipboard", "", Some(Cmd::CopyNames)),
            ("Kopiere Namen mit Pfad in Zwischenablage", "Copy names with path to clipboard", "", Some(Cmd::CopyPaths)),
            ("Kopiere Namen mit allen Details", "Copy names with all details", "", Some(Cmd::CopyDetails)),
            SEP,
            ("Verzeichnisse vergleichen", "Compare directories", "Umschalt+F2", Some(Cmd::CmpDirs)),
            ("Neue markieren, gleiche verstecken", "Mark newer, hide same", "", Some(Cmd::CmpHide)),
        ],
    ),
    (
        "Befehle",
        "Commands",
        &[
            ("CD-Verzeichnisbaum...", "CD tree...", "Alt+F10", Some(Cmd::CdTree)),
            ("Suchen...", "Search...", "Alt+F7", Some(Cmd::Search)),
            ("Name des Datenträgers...", "Name of the drive...", "", Some(Cmd::VolLabel)),
            ("System-Information...", "System information...", "", Some(Cmd::SysInfo)),
            ("Ordner abgleichen...", "Match folders...", "", Some(Cmd::Sync)),
            ("Ordnerfavoriten", "Folder favourites", "Strg+D", Some(Cmd::Hotlist)),
            ("Zurück", "Go back", "Alt+Pfeil links", Some(Cmd::Back)),
            SEP,
            ("Kommandozeilenfenster öffnen", "Open command prompt window", "", Some(Cmd::Shell)),
            SEP,
            ("Zweigansicht (mit Unterverzeichnissen)", "Branch view (with subdirs)", "Strg+B", Some(Cmd::Branch)),
            ("Öffne Desktop-Verzeichnis", "Open Desktop folder", "", Some(Cmd::Desktop)),
            ("Papierkorb öffnen...", "Open the trash...", "", Some(Cmd::X(cmds::X::Place(4)))),
            ("Hintergrund-Transfermanager...", "Background transfer manager...", "", Some(Cmd::Transfers)),
            SEP,
            ("Fenster tauschen", "Exchange panels", "Strg+U", Some(Cmd::Swap)),
            ("Fenster angleichen", "Target = Source", "", Some(Cmd::Match)),
        ],
    ),
    (
        "Netz",
        "Net",
        &[
            ("Netzlaufwerke verbinden...", "Map network drive...", "", Some(Cmd::NetMap)),
            ("Netzlaufwerke trennen...", "Disconnect network drive...", "", Some(Cmd::NetUnmap)),
            ("Netzwerk durchsuchen...", "Browse the network...", "", Some(Cmd::X(cmds::X::Place(2)))),
            ("Freigeben als...", "Share as...", "", Some(Cmd::Share)),
            ("Freigabe beenden...", "Stop sharing...", "", Some(Cmd::Unshare)),
            SEP,
            ("FTP Verbinden...", "FTP connect...", "Strg+F", Some(Cmd::FtpList)),
            ("FTP Neue Verbindung...", "FTP new connection...", "Strg+N", Some(Cmd::FtpNew)),
            ("FTP Verbindung trennen", "FTP disconnect", "Strg+Umschalt+F", Some(Cmd::FtpOff)),
            SEP,
            ("Von Adresse herunterladen...", "Download from address...", "", Some(Cmd::X(cmds::X::FtpDo(8)))),
            ("Download-Liste...", "Download list...", "", Some(Cmd::X(cmds::X::FtpDo(5)))),
            ("Zur Download-Liste hinzufügen", "Add to download list", "", Some(Cmd::X(cmds::X::FtpDo(4)))),
            ("Download fortsetzen", "Resume download", "", Some(Cmd::X(cmds::X::FtpDo(2)))),
            SEP,
            ("Rechte ändern...", "Change rights...", "", Some(Cmd::X(cmds::X::FtpDo(6)))),
            ("Befehl an den Server...", "Command to the server...", "", Some(Cmd::X(cmds::X::FtpDo(7)))),
            ("Übertragungsmodus...", "Transfer mode...", "Strg+Umschalt+M", Some(Cmd::X(cmds::X::FtpDo(3)))),
            ("Versteckte Dateien des Servers", "Hidden files of the server", "", Some(Cmd::X(cmds::X::FtpDo(0)))),
            ("FTP-Übertragung abbrechen", "Abort FTP transfer", "", Some(Cmd::X(cmds::X::FtpDo(1)))),
        ],
    ),
    (
        "Ansicht",
        "Show",
        &[
            ("Kurz", "Brief", "Strg+F1", Some(Cmd::Mode(1))),
            ("Lang", "Full", "Strg+F2", Some(Cmd::Mode(0))),
            ("Kommentare", "Comments", "Strg+Umschalt+F2", Some(Cmd::Mode(2))),
            ("Verzeichnisbaum", "Folder tree", "Strg+F8", Some(Cmd::Tree)),
            ("Vorschaubilder", "Thumbnails", "Strg+Umschalt+F1", Some(Cmd::Mode(3))),
            ("Schnellansicht", "Quick view", "Strg+Q", Some(Cmd::Quick)),
            ("Vertikale Anordnung", "Vertical arrangement", "", Some(Cmd::Vertical)),
            (
                "Verzeichnisbaum daneben",
                "Folder tree beside the lists",
                "Strg+Umschalt+F8",
                Some(Cmd::X(cmds::X::Sep(3))),
            ),
            SEP,
            ("Eigene Spalten...", "Columns of your own...", "Umschalt+F1", Some(Cmd::X(cmds::X::View(0)))),
            ("Ansichtsmodus...", "View mode...", "", Some(Cmd::X(cmds::X::VMode(100)))),
            SEP,
            ("Alle Dateien", "All files", "Strg+F10", Some(Cmd::X(cmds::X::Filter(0)))),
            ("Nur Programme", "Only programs", "Strg+F11", Some(Cmd::X(cmds::X::Filter(1)))),
            ("Eigener Filter...", "Filter of your own...", "Strg+F12", Some(Cmd::X(cmds::X::Filter(3)))),
            ("Nur Markiertes", "Only what is marked", "", Some(Cmd::X(cmds::X::Filter(4)))),
            ("Schnellfilter...", "Quick filter...", "Strg+S", Some(Cmd::X(cmds::X::Filter(5)))),
            ("Verstecktes zeigen", "Show what is hidden", "", Some(Cmd::Hidden)),
            SEP,
            ("Nach Namen", "By name", "Strg+F3", Some(Cmd::Sort(0))),
            ("Nach Erweiterung", "By extension", "Strg+F4", Some(Cmd::Sort(1))),
            ("Nach Datum/Zeit", "By date/time", "Strg+F5", Some(Cmd::Sort(3))),
            ("Nach Größe", "By size", "Strg+F6", Some(Cmd::Sort(2))),
            ("Unsortiert", "Unsorted", "Strg+F7", Some(Cmd::Sort(4))),
            SEP,
            ("Absteigend sortiert", "Reversed order", "", Some(Cmd::Reverse)),
            SEP,
            ("Quelle neu einlesen", "Reread source", "Strg+R", Some(Cmd::Reread)),
        ],
    ),
    (
        "Tabs",
        "Tabs",
        &[
            ("Neuer Ordner-Tab", "New folder tab", "Strg+T", Some(Cmd::NewTab)),
            ("Tab umbenennen...", "Rename tab...", "", Some(Cmd::X(cmds::X::TabDo(6)))),
            ("Tab sperren", "Lock tab", "", Some(Cmd::X(cmds::X::TabDo(7)))),
            ("Liste aller Tabs...", "List of all tabs...", "Strg+Umschalt+A", Some(Cmd::X(cmds::X::TabList))),
            SEP,
            ("Tab schließen", "Close tab", "Strg+W", Some(Cmd::CloseTab)),
            ("Alle anderen Tabs schließen", "Close all other tabs", "Strg+Umschalt+W", Some(Cmd::CloseTabs)),
            ("Doppelte Tabs schließen", "Close duplicate tabs", "", Some(Cmd::X(cmds::X::TabDo(5)))),
            SEP,
            ("Tabs laden...", "Load tabs...", "", Some(Cmd::X(cmds::X::Text("OPENTABS")))),
            ("Tabs anhängen...", "Append tabs...", "", Some(Cmd::X(cmds::X::Text("APPENDTABS")))),
            ("Tabs speichern...", "Save tabs...", "", Some(Cmd::X(cmds::X::Text("SAVETABS")))),
            (
                "Tabs beider Seiten speichern...",
                "Save tabs of both sides...",
                "",
                Some(Cmd::X(cmds::X::Text("SAVETABS2"))),
            ),
        ],
    ),
    (
        "Konfigurieren",
        "Configuration",
        &[
            ("Einstellungen...", "Options...", "", Some(Cmd::Options)),
            ("Symbolleiste bearbeiten...", "Edit the toolbar...", "", Some(Cmd::EditBar)),
            ("Eigene Befehle bearbeiten...", "Edit your own commands...", "", Some(Cmd::X(cmds::X::Own))),
            (
                "Aus Total Commander übernehmen...",
                "Take over from Total Commander...",
                "",
                Some(Cmd::X(cmds::X::Import)),
            ),
            ("Sprache: English", "Language: Deutsch", "", Some(Cmd::Lang)),
            ("Position speichern", "Save position", "", Some(Cmd::SavePos)),
        ],
    ),
    ("Starter", "Start", &[("Starter-Menü ändern...", "Change start menu...", "", Some(Cmd::EditStart))]),
    (
        "Hilfe",
        "Help",
        &[
            ("Tastatur", "Keyboard", "F1", Some(Cmd::Keys)),
            ("Befehle und Platzhalter", "Commands and marks", "", Some(Cmd::X(cmds::X::HelpCmds))),
            SEP,
            ("Nach Updates suchen...", "Look for updates...", "", Some(Cmd::X(cmds::X::Update(0)))),
            ("Andere Version installieren...", "Install another version...", "", Some(Cmd::X(cmds::X::Update(1)))),
            ("Was ist neu?", "What is new?", "", Some(Cmd::X(cmds::X::Update(2)))),
            SEP,
            ("Über Twin Panel...", "About Twin Panel...", "", Some(Cmd::About)),
        ],
    ),
];

/// (icon, command, German tip, English tip); icon 255 = gap.
type Tool = (u8, Option<Cmd>, &'static str, &'static str);
const GAP: Tool = (255, None, "", "");
const TOOLS: &[Tool] = &[
    (0, Some(Cmd::Reread), "Quelle neu einlesen", "Reread source"),
    GAP,
    (1, Some(Cmd::Mode(1)), "Kurz", "Brief"),
    (2, Some(Cmd::Mode(0)), "Lang", "Full"),
    (3, Some(Cmd::Mode(3)), "Vorschaubilder", "Thumbnails"),
    (4, Some(Cmd::Tree), "Verzeichnisbaum", "Folder tree"),
    GAP,
    (5, Some(Cmd::Branch), "Zweigansicht", "Branch view"),
    GAP,
    (6, Some(Cmd::Invert), "Auswahl umkehren", "Invert selection"),
    GAP,
    (7, Some(Cmd::Back), "Zurück", "Back"),
    (8, Some(Cmd::Forward), "Vorwärts", "Forward"),
    GAP,
    (9, Some(Cmd::Pack), "Packen", "Pack"),
    (10, Some(Cmd::Unpack), "Entpacken", "Unpack"),
    GAP,
    (11, Some(Cmd::FtpList), "FTP Verbinden", "FTP connect"),
    (12, Some(Cmd::FtpNew), "FTP Neue Verbindung", "FTP new connection"),
    GAP,
    (13, Some(Cmd::Search), "Suchen", "Search"),
    (14, Some(Cmd::MultiRename), "Mehrere umbenennen", "Rename several files"),
    (15, Some(Cmd::Sync), "Ordner abgleichen", "Match folders"),
    (16, Some(Cmd::CopyPaths), "Namen mit Pfad kopieren", "Copy names with path"),
    GAP,
    (17, Some(Cmd::Edit), "Editor", "Editor"),
];
/// Middle strip, one slot of 32 px each.
const SIDE: &[Tool] = &[
    GAP,
    GAP,
    (18, Some(Cmd::View), "Anzeigen", "View"),
    (19, Some(Cmd::Edit), "Bearbeiten", "Edit"),
    (20, Some(Cmd::Copy), "Kopieren", "Copy"),
    (21, Some(Cmd::Move), "Bewegen", "Move"),
    GAP,
    (9, Some(Cmd::Pack), "Packen", "Pack"),
    (22, Some(Cmd::MkDir), "Neuer Ordner", "New folder"),
];
const FKEYS: &[(&str, &str, Cmd)] = &[
    ("F3 Anzeigen", "F3 View", Cmd::View),
    ("F4 Bearbeiten", "F4 Edit", Cmd::Edit),
    ("F5 Kopieren", "F5 Copy", Cmd::Copy),
    ("F6 Bewegen", "F6 Move", Cmd::Move),
    ("F7 Neuer Ordner", "F7 New Folder", Cmd::MkDir),
    ("F8 Löschen", "F8 Delete", Cmd::Delete),
    ("Alt+F4 Beenden", "Alt+F4 Exit", Cmd::Exit),
];

const CMDS_DE: &str = include_str!("cmds_de.txt");
const CMDS_EN: &str = include_str!("cmds_en.txt");
const KEYS_DE: &str = include_str!("keys_de.txt");
const KEYS_EN: &str = include_str!("keys_en.txt");

/// The folder tree: the rows on screen, top-down (folder, depth, opened).
#[derive(Clone)]
struct Tree {
    rows: Vec<(PathBuf, usize, bool)>,
    cur: usize,
    top: usize,
    /// rows that fit on screen, known after the first drawing
    vis: usize,
    scroll: f32,
}

/// What the settings window changes.
#[derive(Clone, PartialEq)]
struct Opts {
    /// F8 moves to the recycle bin instead of deleting for good
    trash: bool,
    /// the right mouse button marks (otherwise Ctrl+click does)
    rmb: bool,
    brackets: bool,
    /// 0 bytes, 1 kilobytes, 2..=9 the unit that fits (see `mech::size_text`)
    size_fmt: u8,
    /// program for F4; empty = the system's text editor
    editor: String,
    show_bar: bool,
    show_cmd: bool,
    show_fkeys: bool,
    // page "Bereiche"
    side_bar: bool,
    /// drive buttons: 0 none, 1 one row for the active panel, 2 a row above each panel
    drive_bar: u8,
    flat: bool,
    drive_list: bool,
    tabs: bool,
    path: bool,
    crumbs: bool,
    path_buttons: bool,
    header: bool,
    status: bool,
    /// Enter starts the command line only while the cursor is in it
    cmd_focus: bool,
    // page "Dateiliste"
    slash: bool,
    /// widest column of the brief list, in points
    brief_max: Option<f32>,
    tips: bool,
    vol_names: bool,
    full_tip: bool,
    /// tree: the other panel follows on Enter only, not with the cursor
    tree_enter: bool,
    // pages "Symbole" and "Farben"
    icons: bool,
    dim_hidden: bool,
    bang_hidden: bool,
    look: conf::Look,
    // page "Formate"
    ext_tab: bool,
    fmt: mech::Fmt,
    count_dirs: bool,
    size_foot: u8,
    // page "Tabs"
    tab_always: bool,
    tab_same: bool,
    /// longest tab title in characters; 0 = no limit
    tab_max: usize,
    tab_dbl: bool,
    tab_next: bool,
    tab_activate: bool,
    tab_drive: bool,
    tab_confirm: bool,
    tab_star: bool,
    /// a padlock on locked tabs
    tab_icons: bool,
    /// tabs that do not fit go on a further row
    tab_rows: bool,
    // page "Bedienung"
    root_on_drive: bool,
    single_click: bool,
    rename_no_ext: bool,
    icon_marks: bool,
    touch_only: bool,
    num_dirs: bool,
    space_sizes: bool,
    save_dirs: bool,
    save_mode: bool,
    save_cmds: bool,
    hour_diff: bool,
    // pages "Anzeigen und Bearbeiten" and "Kopieren und Löschen"
    /// program for the external viewer; empty = none
    viewer: String,
    /// which key shows the file under the cursor: 0 F3, 1 Shift+F3, 2 Alt+F3
    viewer_key: u8,
    verify: bool,
    dir_dates: bool,
    // pages "Verlauf", "Archive", "ZIP", "Tasten und Rückfragen", "Vorschaubilder", "Schnellsuche"
    hist_max: usize,
    hist_save: bool,
    zip_dirs: bool,
    zip_level: i64,
    ask_nonempty: bool,
    ask_overwrite: bool,
    ask_readonly: bool,
    ask_hidden: bool,
    thumb: (f32, f32),
    /// thumbnails: who makes them, what stands below them, where they are kept
    th: thumbs::Conf,
    /// quick search: 0 Ctrl+Alt+letter, 1 Alt+letter, 2 letter only, 3 letter with the search box, 4 off
    quick: u8,
    quick_begin: bool,
    quick_end: bool,
    /// operation log: file, what to write (copy, delete, folders, archives; done, failed, skipped), rotation
    log: Option<oplog::LogConf>,
    /// how the program looks
    m: more::More,
}

impl Default for Opts {
    fn default() -> Opts {
        conf::opts(&conf::Settings::default())
    }
}

/// The settings a panel needs while it reads and sorts its folder.
#[derive(Clone, Default, PartialEq)]
struct ListOpts {
    system: bool,
    /// the list shows the short 8.3 names ("long file names" switched off)
    short: bool,
    /// old 8.3 names in small letters
    low83: bool,
    /// ".." in a drive's root too
    root_parent: bool,
    /// see `mech::ci`
    method: u8,
    dirs_like: bool,
    /// names and paths that are never listed
    ignore: Vec<String>,
    /// rows kept in view beyond the cursor
    margin: usize,
    /// columns of the user's own, view modes and their rules
    views: modes::Views,
    /// the saved searches, and the patterns of the colours by type: a filter, a colour or a rule can name a search
    saved: Vec<(String, find::Query)>,
    types: Vec<String>,
    /// what those searches found in the text of files
    looks: filter::Looks,
}

/// What `Panel` keeps in `dir`, `zip` and `remote`.
type Place = (PathBuf, Option<(PathBuf, String)>, Option<(String, String)>);

#[derive(Clone, Default)]
struct Panel {
    dir: PathBuf,
    /// archive file and the folder inside it ("" or "a/b/") while browsing a ZIP
    zip: Option<(PathBuf, String)>,
    entries: listing::Entries,
    /// where the rows are from: folder, archive, server. None: they may be long out of date
    rows_of: Option<Place>,
    cursor: usize,
    top: usize,
    rows: usize,
    sort: (u8, bool),
    hist: Vec<PathBuf>,
    hist_pos: usize,
    vol: (String, u64, u64),
    scroll: f32,
    /// list style: 0 full, 1 brief, 2 comments, 3 thumbnails
    mode: u8,
    /// cursor steps of the list style on screen: up/down, left/right, scroll unit (0 counts as 1)
    grid: (usize, usize, usize),
    /// the panel shows the folder tree instead of a list
    tree: Option<Tree>,
    /// branch view: all files below `dir` in one list
    branch: bool,
    /// FTP server and the folder on it; `dir` stays the local folder to come back to
    remote: Option<(String, String)>,
    /// the connection to that server, kept while the panel shows a folder of this computer in between
    link: Option<Arc<ftplink::Link>>,
    /// the folder as the server listed it
    listed: Arc<Vec<ftp::Item>>,
    /// names kept by "save selection"
    saved: Vec<String>,
    /// file comments, read for the comments style
    notes: HashMap<String, String>,
    list: Arc<ListOpts>,
    /// what the quick search has typed so far
    find: Option<String>,
    x: cmds::PanelX,
}

impl Panel {
    // conf_done loads both folders after applying the saved view and filters.
    fn unloaded(dir: PathBuf) -> Panel {
        Panel { dir: dir.clone(), hist: vec![dir], ..Default::default() }
    }

    /// Whether the rows are those of the place shown.
    fn rows_fit(&self) -> bool {
        matches!(&self.rows_of, Some((d, z, r)) if *d == self.dir && *z == self.zip && *r == self.remote)
    }

    /// Rows of another place go: with this folder in front, their names are other files or none. While a slow folder is
    /// read the list is empty instead.
    fn own_rows(&mut self) {
        if !self.rows_fit() && !self.entries.is_empty() {
            self.hide_rows();
            self.x.held = None;
        }
    }

    /// Empties the list until its folder is read. Marks and cursor come back with the new rows.
    fn hide_rows(&mut self) {
        let marked = self.entries.iter().filter(|e| e.selected).map(|e| e.name.clone()).collect();
        self.x.held = Some((marked, self.top));
        self.x.under = self.cur().map(|e| e.name.clone());
        (self.entries, self.x.all) = (Default::default(), None);
        (self.cursor, self.top) = (0, 0);
    }

    /// Puts the place shown now into the history, which keeps `most`.
    fn note_spot(&mut self, most: usize) {
        let spot = self.spot();
        if let Some(n) = self.x.step.take().filter(|n| self.hist.get(*n) == Some(&spot)) {
            self.hist_pos = n;
        }
        if self.hist.get(self.hist_pos) != Some(&spot) {
            self.hist.truncate(self.hist_pos + 1);
            self.hist.push(spot);
            if self.hist.len() > most {
                self.hist.remove(0);
            }
            self.hist_pos = self.hist.len() - 1;
        }
    }

    /// `list`: the files of the folder, when a thread has read them already. A failure leaves everything as it was: a
    /// list that is on its way for this side is still the right one.
    fn load(&mut self, hidden: bool, focus: Option<&str>, list: Option<fsops::Listed>) -> std::io::Result<()> {
        let at = Some(list.as_ref().map_or_else(std::time::SystemTime::now, |l| l.0));
        if self.tree.is_some() {
            self.x.read_at = at;
            // ponytail: the tree is rebuilt down to the folder; other opened branches close on a reread
            self.tree = Some(Tree::new(&self.dir, hidden));
            self.entries.clear();
            self.cursor = 0;
            self.vol = fsops::vol_info(&self.dir);
            return Ok(());
        }
        let plain = self.remote.is_none() && self.zip.is_none();
        let (mut v, cut) = match list {
            Some((_, v)) => (v?, false),
            None => self.read_source(hidden)?,
        };
        (self.x.read_at, self.x.cut, self.x.part) = (at, cut, cut);
        // names with a path: the rows are those of this view. They stay until all of it is read again
        if cut && self.rows_fit() && self.entries.iter().any(|e| e.name.contains(std::path::MAIN_SEPARATOR)) {
            return Ok(());
        }
        let (list, dir) = (self.list.clone(), self.dir.clone());
        self.filter_visible(&mut v, &list, &dir, plain);
        let local = plain.then_some(dir.as_path());
        self.filter_special(&mut v, &list, local);
        filter::tint(&mut v, &list, local);
        if plain && (list.short || list.low83) {
            Self::short_names(&mut v, &dir, &list);
        }
        // the quick filter goes on while its text is typed; it takes the rows anew
        self.x.all = None;
        if !self.x.live {
            self.find = None;
        }
        if !self.at_root() {
            v.push(Entry { name: "..".into(), is_dir: true, ..Default::default() });
        }
        let under = self.x.under.take();
        let keep = focus.map(str::to_string).or_else(|| self.cur().map(|e| e.name.clone())).or(under);
        if let Some((marked, top)) = self.x.held.take().filter(|_| self.rows_fit()) {
            v.iter_mut().for_each(|e| e.selected = marked.contains(&e.name));
            self.top = top;
        }
        self.entries = v.into();
        self.rows_of = Some((dir, self.zip.clone(), self.remote.clone()));
        self.x.times.clear();
        self.x.dims.clear();
        self.x.versions.clear();
        self.x.totals = None;
        self.notes = self.read_notes(plain);
        self.sort_keep(keep.as_deref());
        self.vol = self.volume();
        Ok(())
    }

    /// The files of the folder: from the FTP server, from a ZIP, a branch view or the disk. True = there are more.
    fn read_source(&self, hidden: bool) -> std::io::Result<(Vec<Entry>, bool)> {
        let all = match (&self.remote, &self.zip) {
            (Some(_), _) if self.link.is_none() => Err(std::io::Error::other("FTP: not connected")),
            (Some(_), _) => Ok(ftplink::entries(&self.listed)),
            (None, Some((z, pre))) => fsops::list_packed(z, pre, self.branch),
            (None, None) if self.branch && !self.x.feed.is_empty() => Ok(fsops::list_paths(&self.dir, &self.x.feed)),
            (None, None) if self.branch => return first_files(&self.dir, hidden, BRANCH_WAIT),
            (None, None) => fsops::list_dir(&self.dir, hidden),
        };
        all.map(|v| (v, false))
    }

    /// Drops what the settings hide: system files, ignored names, and what the view of the folder leaves out.
    fn filter_visible(&self, v: &mut Vec<Entry>, list: &ListOpts, dir: &Path, plain: bool) {
        let visible = self.x.visibility(dir, self.branch);
        let use_ignore = plain && !list.ignore.is_empty();
        v.retain(|e| {
            (!e.sys || list.system)
                && !(use_ignore && filter::ignored(&list.ignore, dir, &e.name))
                && (e.name == ".." || visible(e))
        });
    }

    /// The names as the list shows them: the short 8.3 names, or old names in small letters. Names with a path in front stay.
    fn short_names(v: &mut [Entry], dir: &Path, list: &ListOpts) {
        for e in v.iter_mut().filter(|e| !e.name.contains(['/', '\\'])) {
            let mut s = match sys::short_path(&dir.at(&e.name)).file_name() {
                Some(n) if list.short => n.text(),
                _ => e.name.clone(),
            };
            if list.low83 && mech::old83(&s) {
                s = s.to_lowercase();
            }
            if s != e.name {
                e.short = s;
            }
        }
    }

    /// A drive's root has no ".." row (ShowParentDirInRoot = 0) unless the settings ask for one.
    fn at_root(&self) -> bool {
        match &self.remote {
            Some((_, path)) => path == "/",
            None => self.zip.is_none() && self.dir.parent().is_none() && !self.list.root_parent,
        }
    }

    /// The comments of the files, read for the comments views only; their line breaks show as blanks.
    fn read_notes(&self, plain: bool) -> HashMap<String, String> {
        if matches!(self.mode, 2 | 4) && plain {
            // one row per file: the line breaks of a comment show as blanks
            tools::notes(&self.dir).into_iter().map(|(n, c)| (n, c.replace('\n', " "))).collect()
        } else {
            HashMap::new()
        }
    }

    /// Name, free space and total space of the drive, or the server's host for an FTP folder.
    fn volume(&self) -> (String, u64, u64) {
        match &self.remote {
            Some((host, _)) => (host.clone(), 0, 0),
            None => fsops::vol_info(&self.dir),
        }
    }

    fn resort(&mut self, focus: Option<&str>) {
        let keep = focus.map(str::to_string).or_else(|| self.cur().map(|e| e.name.clone()));
        self.sort_keep(keep.as_deref());
    }

    /// Sorts; the cursor goes to `keep`, without one it stays on its row.
    fn sort_keep(&mut self, keep: Option<&str>) {
        modes::sort(self);
        let last = self.entries.len().saturating_sub(1);
        self.cursor = keep.and_then(|k| self.entries.iter().position(|e| e.name == k)).unwrap_or(self.cursor.min(last));
        self.reveal();
    }

    fn reveal(&mut self) {
        // lists with several columns scroll by whole columns or lines
        let g = self.grid.2.max(1);
        if self.cursor < self.top {
            self.top = self.cursor / g * g;
        } else if self.rows > 0 && self.cursor >= self.top + self.rows {
            self.top = (self.cursor + 1 - self.rows).div_ceil(g) * g;
        }
    }

    fn cur(&self) -> Option<&Entry> {
        self.entries.get(self.cursor)
    }

    /// Marked names, or the one under the cursor.
    fn targets(&self) -> Vec<String> {
        let sel: Vec<String> = self.entries.iter().filter(|e| e.selected).map(|e| e.name.clone()).collect();
        if !sel.is_empty() {
            return sel;
        }
        self.cur().filter(|e| e.name != "..").map(|e| vec![e.name.clone()]).unwrap_or_default()
    }

    /// Path as shown in the path line and the prompt.
    fn shown(&self) -> String {
        if let Some((host, path)) = &self.remote {
            if host.starts_with("ftps://") {
                return format!("{host}{path}");
            }
            return format!("ftp://{host}{path}");
        }
        let mut s = self.dir.text();
        if cfg!(windows) && s.as_bytes().get(1) == Some(&b':') {
            s = s[..1].to_lowercase() + &s[1..];
        }
        if let Some((z, pre)) = &self.zip {
            let sep = std::path::MAIN_SEPARATOR;
            if !s.ends_with(sep) {
                s.push(sep);
            }
            s += &arcwin::shown(z);
            s.push(sep);
            s += pre.trim_end_matches('/').replace('/', &sep.to_string()).as_str();
        }
        s
    }
}

/// So long the window waits for the files of a branch view.
const BRANCH_WAIT: Duration = Duration::from_millis(400);

/// The files of a branch view that can be read within `wait`, and whether there are more: those are read beside the
/// window's work.
fn first_files(dir: &Path, hidden: bool, wait: Duration) -> std::io::Result<(Vec<Entry>, bool)> {
    let (start, had) = (Instant::now(), std::cell::Cell::new(0));
    let in_time = |n| {
        had.set(n);
        start.elapsed() < wait
    };
    match fsops::list_branch(dir, hidden, fsops::BRANCH_FIRST, in_time) {
        // what was read so far is fetched once more: a local drive has it in memory by now, a network drive may take
        // as long as the first time
        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {
            fsops::list_branch(dir, hidden, had.get(), |_| true).map(|v| (v, true))
        }
        v => v.map(|v| {
            let more = v.len() >= fsops::BRANCH_FIRST;
            (v, more)
        }),
    }
}

/// Match path components so /mnt/data2 does not belong to /mnt/data.
/// On Unix, / is always a match. More specific mount points take precedence.
fn drive_index(dir: &Path, drives: &[PathBuf]) -> Option<usize> {
    drives
        .iter()
        .enumerate()
        .filter(|(_, d)| dir.starts_with(d))
        .max_by_key(|(_, d)| d.components().count())
        .map(|(i, _)| i)
}

fn current_drive(dir: &Path, drives: &[PathBuf]) -> String {
    drive_index(dir, drives).map_or_else(|| drive_name(dir), |i| drive_name(&drives[i]))
}

fn drive_caption(path: &str) -> String {
    if cfg!(windows) || path == "/" || path == "ftp" {
        return path.to_owned();
    }
    if fsops::home().as_deref() == Some(Path::new(path)) {
        return "~".into();
    }
    let leaf = Path::new(path).file_name().unwrap_or_default().to_string_lossy();
    #[cfg(all(unix, not(target_os = "macos")))]
    let leaf = disks::share_label(Path::new(path)).map_or(leaf, Into::into);
    if leaf.chars().count() > 10 {
        format!("{}…", leaf.chars().take(9).collect::<String>())
    } else {
        leaf.into_owned()
    }
}

fn drive_name(p: &Path) -> String {
    let s = p.text();
    if cfg!(windows) {
        s.chars().take(1).collect::<String>().to_lowercase()
    } else {
        s
    }
}

#[derive(Clone, Copy)]
enum Ask {
    Copy,
    Cd,
    SelToFile,
    SelFromFile,
    /// network drive: connect (true) or disconnect, where the system has no window of its own
    #[cfg(any(windows, target_os = "macos"))]
    Net(bool),
    FtpMkDir,
    FtpChmod,
    FtpMove,
    FtpRaw,
    /// a new folder (true) or file in the archive the panel shows
    ArcNew(bool),
    X(cmds::Q),
}

/// A long-running tool in its own thread; the window shows `note` and offers to stop it.
struct Busy {
    can_background: bool,
    /// it only finds out something to show: the program may end meanwhile without a question
    reads: bool,
    /// what follows it, once it runs behind the panels
    chain: Option<Box<work::Chain>>,
    title: String,
    note: Arc<Mutex<String>>,
    stop: tools::Stop,
    rx: mpsc::Receiver<Out>,
}

/// A message with the errors of the system in the window's language, and without their numbers.
fn own_words(text: &str, de: bool) -> String {
    const MARK: &str = " (os error ";
    let mut out = fsops::say(de, text);
    while let Some((at, code)) = out.find(MARK).and_then(|at| Some((at, out[at + MARK.len()..].split(')').next()?))) {
        let end = at + MARK.len() + code.len() + 1;
        let code = code.parse().unwrap_or(0);
        let said = std::io::Error::from_raw_os_error(code).to_string();
        let own = match code {
            2 => tr(de, "Die Datei oder der Ordner wurde nicht gefunden.", "The file or folder was not found."),
            3 if cfg!(windows) => tr(de, "Der Ordner wurde nicht gefunden.", "The folder was not found."),
            5 if cfg!(windows) => tr(de, "Der Zugriff wurde verweigert.", "Access was denied."),
            13 if cfg!(unix) => tr(de, "Der Zugriff wurde verweigert.", "Access was denied."),
            32 if cfg!(windows) => {
                tr(de, "Ein anderes Programm benutzt die Datei gerade.", "Another program is using the file.")
            }
            _ => "",
        };
        // the whole sentence of the system goes, where this program has its own
        let end = end.min(out.len());
        match out[..end].rfind(&said).filter(|_| !own.is_empty()) {
            Some(from) => out.replace_range(from..end, own),
            None => out.replace_range(at..end, ""),
        }
    }
    out
}

/// What such a thread hands back.
enum Out {
    /// title, text (empty = say nothing), reread the panels
    Msg(String, String, bool),
    Err(String),
    /// work for the window once the thread is done
    Then(Box<dyn FnOnce(&mut App) + Send>),
}

/// Work run on the window once a dialog answer comes in.
type OnYes = Box<dyn FnOnce(&mut App)>;
/// Work run on the window with the picked option.
type OnPick = Box<dyn FnOnce(&mut App, usize)>;
/// Work run on the window once a background thread is done.
type OnDone = Box<dyn FnOnce(&mut App) + Send>;

enum Dlg {
    None,
    Input {
        ask: Ask,
        title: String,
        label: String,
        text: String,
        fresh: bool,
    },
    Info {
        title: String,
        text: String,
    },
    View(Box<viewer::Viewer>),
    Confirm {
        title: String,
        text: String,
        yes: Option<OnYes>,
    },
    /// one button per option
    Choice {
        title: String,
        options: Vec<String>,
        then: Option<OnPick>,
    },
    /// the folder favourites; the submenu that is open
    Hot(Option<usize>),
    Options(Box<conf::Win>),
    Bar(Box<bars::Edit>),
    /// changes the favourites or the start menu
    Favs(Box<favs::Edit>),
    /// the password of an archive, and what goes on once it opens
    Pass {
        arc: PathBuf,
        text: String,
        bad: String,
        /// the program for it will show the password to others
        shows_pass: bool,
        then: Option<OnDone>,
    },
    Pack(Box<arch::Draft>),
    Tool(Box<dyn form::Tool>),
}

struct App {
    panels: [Panel; 2],
    active: usize,
    cmdline: String,
    cmd_hist: Vec<String>,
    de: bool,
    hidden: bool,
    dlg: Dlg,
    job: Option<Job>,
    todo: Vec<Cmd>,
    go: Option<(usize, PathBuf)>,
    /// in-place rename: text and "needs focus"
    rename: Option<(String, bool)>,
    /// name the cursor goes to when the running job is done (a file renamed with F6)
    land: Option<String>,
    last_pat: String,
    clip: Option<(Vec<PathBuf>, bool)>,
    shot: Option<PathBuf>,
    frames: u32,
    shot_state: Arc<AtomicU8>,
    started: Instant,
    /// drives offered in the drive boxes, refreshed with the panels
    drives: Vec<PathBuf>,
    /// folder tabs per side (empty = one tab); the open one lives in `panels`, its slot here is a stand-in
    tabs: [Vec<Panel>; 2],
    tab: [usize; 2],
    /// panel that shows the quick view of the other panel's cursor file
    quick: Option<usize>,
    qcache: Option<viewer::Quick>,
    vertical: bool,
    /// every setting of the settings window; `opts` is what the program reads of it
    set: conf::Settings,
    opts: Opts,
    /// the buttons below the menu and those between the panels
    /// the two button bars, and the commands of the user's own
    bars: [Vec<bars::Btn>; 3],
    /// start menu: (title, command)
    starts: Vec<favs::Fav>,
    hot: Vec<favs::Fav>,
    /// saved window position and size: x, y, width, height
    pos: Option<[f32; 4]>,
    busy: Option<Busy>,
    /// saved FTP connections: name, host, port, user (never the password)
    ftps: Vec<ftpdlg::Entry>,
    /// copies running in the background, the first one is worked on
    bg: Vec<Job>,
    bg_open: bool,
    bg_pause: bool,
    /// the next copy goes to the background queue
    queue: bool,
    pics: views::Pics,
    /// a drive was chosen for a panel; where on it the panel lands is decided in `ui`
    drive_to: Option<(usize, PathBuf)>,
    /// the folder each drive showed last
    last_dir: HashMap<String, PathBuf>,
    /// panel whose list of drives opens in this frame
    pop_drives: Option<usize>,
    /// folders and list styles at program start; they are saved again when the settings say not to keep new ones
    start_state: ([PathBuf; 2], [u8; 2]),
    x: cmds::AppX,
}

fn conf_path() -> Option<PathBuf> {
    startargs::SETTINGS.get().cloned().or_else(folder::usual)
}

/// Keys besides letters and digits that type a character.
const TYPING: [Key; 12] = [
    Key::Space,
    Key::Minus,
    Key::Plus,
    Key::Equals,
    Key::Period,
    Key::Comma,
    Key::Semicolon,
    Key::Quote,
    Key::Slash,
    Key::Backslash,
    Key::OpenBracket,
    Key::CloseBracket,
];

fn cmd_id() -> egui::Id {
    egui::Id::unique("cmdline")
}

/// The files the viewer steps through and where it starts: the marked ones, or all with the one under the cursor.
fn view_names(p: &Panel, cur_only: bool) -> Option<(Vec<String>, usize)> {
    let files =
        |marked: bool| p.entries.iter().filter(move |e| !e.is_dir && (!marked || e.selected)).map(|e| e.name.clone());
    match p.cur().filter(|e| !e.is_dir) {
        _ if !cur_only && files(true).next().is_some() => Some((files(true).collect(), 0)),
        Some(c) => Some((files(false).collect(), files(false).position(|n| n == c.name).unwrap_or(0))),
        None => None,
    }
}

/// Where the viewer reads the files `names` of the panel from.
fn view_sources(p: &Panel, names: Vec<String>) -> Vec<viewer::Src> {
    names
        .into_iter()
        .map(|n| match &p.zip {
            Some((z, pre)) => viewer::Src::Zip(z.clone(), format!("{pre}{n}")),
            None => viewer::Src::File(p.dir.at(n)),
        })
        .collect()
}

/// The path line as text: the folder and what is shown of it.
fn path_text(pan: &Panel) -> String {
    let mut shown = pan.shown();
    let sep = if pan.remote.is_some() { '/' } else { std::path::MAIN_SEPARATOR };
    if !shown.ends_with(sep) {
        shown.push(sep);
    }
    shown += if pan.x.filter.is_empty() { "*.*" } else { &pan.x.filter };
    if pan.x.looking {
        shown += " …";
    }
    shown
}

/// The buttons of the job window; `free` = the job may go beside the panels, `queue` = others are waiting.
fn job_buttons(ui: &mut egui::Ui, de: bool, job: &mut Job, free: bool, queue: bool) -> Option<JobAct> {
    let mut act = None;
    let pause = if job.paused { tr(de, "Fortsetzen", "Resume") } else { tr(de, "Pause", "Pause") };
    job.paused ^= more::push(ui, pause);
    if more::push_if(ui, free, tr(de, "Im Hintergrund", "Background")) {
        act = Some(JobAct::Beside);
    }
    if queue && more::push_if(ui, free, tr(de, "Hinten einreihen", "To the queue")) {
        act = Some(JobAct::Queue);
    }
    if more::push(ui, tr(de, "Abbrechen", "Cancel")) {
        act = Some(JobAct::Cancel);
    }
    act
}

/// What the window of a running job does with it.
#[derive(PartialEq)]
enum JobAct {
    Beside,
    Queue,
    Cancel,
}

impl App {
    fn new(shot: Option<PathBuf>) -> App {
        let rig = shot.is_some();
        let root = if cfg!(windows) {
            PathBuf::from(format!("{}\\", std::env::var("SystemDrive").unwrap_or("C:".into())))
        } else {
            // a first start shows the person's own files, not those of the system
            fsops::home().filter(|h| !rig && h.is_dir()).unwrap_or_else(|| "/".into())
        };
        let (mut de, mut hidden, mut dirs) = (true, false, [root.clone(), root]);
        let mut more: Vec<(String, String)> = Vec::new();
        // the picture mode always shows the same thing: German, drive root, no saved settings
        let mut lost = Vec::new();
        let mut read = |p: PathBuf| {
            folder::read(&p).unwrap_or_else(|e| {
                lost.push(e);
                String::new()
            })
        };
        if shot.is_none() {
            for line in conf_path().map(&mut read).unwrap_or_default().lines() {
                match line.split_once('=') {
                    Some(("lang", v)) => de = v != "en",
                    Some(("hidden", v)) => hidden = v == "1",
                    Some(("left", v)) if fsops::worth_a_try(&raw::path(v)) => dirs[0] = raw::path(v),
                    Some(("right", v)) if fsops::worth_a_try(&raw::path(v)) => dirs[1] = raw::path(v),
                    Some((k, v)) => more.push((k.into(), v.into())),
                    None => {}
                }
            }
        }
        let [l, r] = dirs;
        let mut app = App {
            panels: [Panel::unloaded(l), Panel::unloaded(r)],
            active: 0,
            cmdline: String::new(),
            cmd_hist: vec![],
            de,
            hidden,
            dlg: Dlg::None,
            job: None,
            todo: vec![],
            go: None,
            rename: None,
            land: None,
            last_pat: "*.*".into(),
            clip: None,
            shot,
            frames: 0,
            shot_state: Arc::new(AtomicU8::new(0)),
            started: Instant::now(),
            drives: Vec::new(), // populated by the first reload in conf_done
            tabs: Default::default(),
            tab: [0; 2],
            quick: None,
            qcache: None,
            vertical: false,
            set: Default::default(),
            opts: conf::opts_of(&Default::default(), rig),
            bars: [0, 1, 2].map(bars::standard),
            starts: vec![],
            hot: vec![],
            pos: None,
            busy: None,
            ftps: vec![],
            bg: vec![],
            bg_open: false,
            bg_pause: false,
            queue: false,
            pics: Default::default(),
            drive_to: None,
            last_dir: HashMap::new(),
            pop_drives: None,
            start_state: Default::default(),
            x: Default::default(),
        };
        for (k, v) in &more {
            app.conf_line(k, v);
        }
        let servers = startargs::SERVERS.get().filter(|_| app.shot.is_none());
        for l in servers.cloned().map(&mut read).unwrap_or_default().lines() {
            app.ftps.extend(l.strip_prefix("ftp=").and_then(ftpdlg::Entry::parse));
        }
        app.conf_done();
        update::set_german(app.de);
        app.start_state = ([0, 1].map(|i| app.panels[i].dir.clone()), [0, 1].map(|i| app.panels[i].mode));
        for p in &app.panels {
            app.last_dir.insert(current_drive(&p.dir, &app.drives), p.dir.clone());
        }
        if app.shot.is_none() {
            app.conf_files().into_iter().for_each(|(file, lines)| folder::started(&file, lines));
        }
        if let Some(problem) = lost.first() {
            app.settings_lost(problem);
        }
        app
    }

    /// Tells once at the start why the program has forgotten everything.
    fn settings_lost(&mut self, problem: &Problem) {
        let de = self.de;
        let text = match problem {
            Problem::Damaged { kept } => {
                let text = "Die Datei war beschädigt, deshalb gelten die Standardwerte. Sie liegt jetzt hier:";
                format!(
                    "{}\n{}",
                    tr(de, text, "The file was damaged, so the defaults apply. It is now here:"),
                    kept.display()
                )
            }
            Problem::Unreadable(e) => {
                let text = "Bis zum nächsten Start gelten die Standardwerte, und Änderungen werden nicht gespeichert.";
                format!("{}\n{e}", tr(de, text, "Until the next start the defaults apply, and changes are not saved."))
            }
        };
        self.info(tr(de, "Einstellungen nicht geladen", "Settings not loaded"), text);
    }

    /// The tick in a menu and the pressed look of a button.
    fn checked(&self, c: Cmd) -> bool {
        let p = &self.panels[self.active];
        match c {
            Cmd::Sort(m) => p.sort.0 == m,
            Cmd::Reverse => p.sort.1,
            Cmd::Hidden => self.hidden,
            Cmd::Mode(m) => p.mode == m && p.tree.is_none(),
            Cmd::Tree => p.tree.is_some(),
            Cmd::Quick => self.quick.is_some(),
            Cmd::Vertical => self.vertical,
            Cmd::Branch => p.branch,
            Cmd::X(x) => self.x_checked(x),
            _ => false,
        }
    }

    /// The folder of side `i` that is saved: the one it shows, or the one from program start.
    fn kept_dir(&self, i: usize) -> &Path {
        // a folder on a drive the page "Aktualisieren" names is not kept
        if self.opts.save_dirs && !watch::listed(self.set.get("refresh.nicht_speichern"), &self.panels[i].dir) {
            &self.panels[i].dir
        } else {
            &self.start_state.0[i]
        }
    }

    /// The settings file and, when they have one of their own, that of the servers, each with its lines.
    fn conf_files(&self) -> Vec<(PathBuf, String)> {
        let lines = format!(
            "lang={}\nhidden={}\nleft={}\nright={}\n",
            if self.de { "de" } else { "en" },
            self.x.unsaved.get("hidden").map_or(self.hidden, |u| u.1) as u8,
            self.kept_dir(0).display(),
            self.kept_dir(1).display()
        ) + &self.conf_extra();
        let servers = startargs::SERVERS.get().map(|p| (p.clone(), self.servers_text()));
        conf_path().map(|p| (p, lines)).into_iter().chain(servers).collect()
    }

    fn save_conf(&self) {
        let _ = self.try_save_conf();
    }

    fn try_save_conf(&self) -> std::io::Result<()> {
        if self.shot.is_some() {
            return Ok(());
        }
        let files = self.conf_files();
        if files.is_empty() {
            return Err(std::io::Error::other("No settings directory"));
        }
        for (file, lines) in files {
            folder::save(&file, &lines)?;
        }
        self.often_save();
        Ok(())
    }

    fn info(&mut self, title: &str, text: impl ToString) {
        self.dlg = Dlg::Info { title: title.into(), text: own_words(&text.to_string(), self.de) };
    }

    fn error(&mut self, e: impl ToString) {
        let title = tr(self.de, "Fehler", "Error");
        let mut e = e.to_string();
        // a second error before the first one was read (both folders of a start) does not take its place
        if let Dlg::Info { title: t, text } = &self.dlg {
            let new = own_words(&e, self.de);
            if t == title {
                let told = text.split("\n\n").any(|t| t == new);
                e = if told { text.clone() } else { format!("{text}\n\n{e}") };
            }
        }
        self.info(title, e);
    }

    fn input(&mut self, ask: Ask, title: &str, label: String, text: String) {
        self.dlg = Dlg::Input { ask, title: title.into(), label, text, fresh: true };
    }

    /// Nothing is in front of the panels: keys and clicks belong to them.
    fn idle(&self, ctx: &egui::Context) -> bool {
        matches!(self.dlg, Dlg::None)
            && self.job.is_none()
            && self.busy.is_none()
            && !self.ftp_asks()
            && !egui::Popup::is_any_open(ctx)
    }

    fn reload(&mut self) {
        self.read_sides(false);
    }

    /// Reads both sides again. `later`: nobody needs the new rows at once, so a slow folder on the network may bring
    /// them later. A side without any rows can always wait.
    fn read_sides(&mut self, later: bool) {
        self.drives = fsops::drives();
        let under = self.under();
        for i in 0..2 {
            self.read_side(i, later);
            self.panels[i].own_rows();
        }
        self.rename_stays(under);
    }

    /// The file under the cursor of the active side and where it is: what a new name typed into the list is for.
    fn under(&self) -> Option<(PathBuf, String)> {
        let p = &self.panels[self.active];
        p.cur().map(|e| (p.spot(), e.name.clone()))
    }

    /// The side was read again, before that the cursor was on `under`. If it is elsewhere now, that file is gone, and
    /// a new name being typed must not go to its neighbour, or to its namesake in the folder above.
    fn rename_stays(&mut self, under: Option<(PathBuf, String)>) {
        if self.under() != under {
            self.rename = None;
        }
    }

    fn read_side(&mut self, i: usize, later: bool) {
        while self.answers(i) {
            let mut list = None;
            if later || self.panels[i].entries.is_empty() {
                match self.list_side(i, false) {
                    Some(l) => list = l,
                    None => return,
                }
            }
            let p = &mut self.panels[i];
            if p.load(self.hidden, None, list).is_ok() {
                return;
            }
            // the connection is gone: back to the local folder
            if p.remote.take().is_some() {
                continue;
            }
            // the folder is gone: climb up until one can be read
            p.zip = None;
            p.branch = false;
            match p.dir.parent() {
                Some(up) => p.dir = up.to_path_buf(),
                None => return,
            }
        }
    }

    fn goto(&mut self, i: usize, dir: PathBuf, zip: Option<(PathBuf, String)>, focus: Option<&str>) {
        self.goto_to(i, dir, zip, None, focus)
    }

    /// `remote`: the folder on the FTP server to show (then `dir` is the local folder to come back to).
    fn goto_to(
        &mut self,
        i: usize,
        dir: PathBuf,
        zip: Option<(PathBuf, String)>,
        remote: Option<(String, String)>,
        focus: Option<&str>,
    ) {
        if remote.is_none() {
            let (d, z, f) = (dir.clone(), zip.clone(), focus.map(str::to_string));
            let lists = zip.is_none() && self.panels[i].tree.is_none();
            if self.waits(&dir, lists, move |app| app.goto(i, d, z, f.as_deref())) {
                return;
            }
        }
        self.goto_hook(i, &dir);
        let hidden = self.hidden;
        let list = self.x.watch.listed(&dir, hidden).filter(|_| zip.is_none() && remote.is_none());
        let p = &mut self.panels[i];
        p.x.live = false;
        if p.zip != zip || p.remote != remote {
            // into an archive and out of it: what was filtered in the folder stays there
            p.x.quick.clear();
            p.x.only = None;
        }
        let old = (
            std::mem::replace(&mut p.dir, dir),
            std::mem::replace(&mut p.zip, zip),
            p.cursor,
            std::mem::take(&mut p.entries),
        );
        let old_more = (std::mem::replace(&mut p.remote, remote), std::mem::replace(&mut p.branch, false));
        let old_under = p.x.under.take();
        p.cursor = 0;
        match p.load(hidden, focus, list) {
            Ok(()) => {
                p.top = 0;
                p.reveal();
                p.x.far = None;
                let local = p.zip.is_none() && p.remote.is_none();
                p.note_spot(self.opts.hist_max);
                if local {
                    self.last_dir.insert(current_drive(&p.dir, &self.drives), p.dir.clone());
                }
                self.save_conf();
                self.went(i, &old.0);
            }
            Err(e) => {
                let shown = p.shown();
                (p.dir, p.zip, p.cursor, p.entries) = old;
                (p.remote, p.branch) = old_more;
                p.x.under = old_under;
                self.error(format!("{shown}\n{e}"));
            }
        }
    }

    fn open(&mut self) {
        let a = self.active;
        let p = &self.panels[a];
        let Some(e) = p.cur().cloned() else { return };
        let (dir, zip) = (p.dir.clone(), p.zip.clone());
        if e.name == ".." {
            // estimated: in a drive's root the row leads to the list of drives
            if dir.parent().is_none() && zip.is_none() && p.remote.is_none() && self.opts.drive_list {
                self.pop_drives = Some(a);
                return;
            }
            return self.parent();
        }
        match (zip, e.is_dir) {
            (Some((z, pre)), true) => self.goto(a, dir, Some((z, format!("{pre}{}/", e.name))), None),
            (Some((z, pre)), false) => self.arc_open(z, &pre, &e.name),
            (None, true) => self.goto(a, dir.at(&e.name), None, None),
            (None, false) if self.opts.zip_dirs && pack::openable(&self.pack_conf(), &dir.at(&e.name)) => {
                let z = dir.at(&e.name);
                self.arc_then(z.clone(), move |app: &mut App| app.goto(a, dir, Some((z, String::new())), None))
            }
            (None, false) => {
                // an entry of the program's own list opens the file first (Enter, double click)
                if assoc::open_internal(self, &dir, &e.name) {
                    return;
                }
                #[cfg(all(unix, not(target_os = "macos")))]
                return self.start_file(&dir, &dir.at(&e.name));
                #[cfg(any(windows, target_os = "macos"))]
                if let Err(err) = open::that_detached(dir.at(&e.name)) {
                    self.error(err);
                }
            }
        }
    }

    /// Linux: a program runs itself (scripts and console programs in a terminal), the desktop entry of a program starts
    /// it, every other file opens in the program of its type.
    #[cfg(all(unix, not(target_os = "macos")))]
    fn start_file(&mut self, dir: &Path, path: &Path) {
        let done = if lnx::runnable(path) {
            lnx::run_program(dir, path)
        } else if let Some(p) = apps::launcher(path, self.de) {
            p.open(&[], &fsops::home().unwrap_or_default())
        } else {
            return apps::enter(self, path);
        };
        if let Err(e) = done {
            self.error(e);
        }
    }

    fn parent(&mut self) {
        let a = self.active;
        let dir = self.panels[a].dir.clone();
        match self.panels[a].zip.clone() {
            Some((z, pre)) if pre.is_empty() => {
                // out of an archive that lies in another one: back to its place there
                if let Some((outer, inner)) = arcwin::outer(&z) {
                    let cut = inner.rfind('/').map_or(0, |i| i + 1);
                    return self.goto(a, dir, Some((outer, inner[..cut].into())), Some(&inner[cut..]));
                }
                let name = z.file_name().unwrap_or_default().text();
                self.goto(a, dir, None, Some(&name));
            }
            Some((z, pre)) => {
                let cut = pre.trim_end_matches('/');
                let (up, name) = match cut.rsplit_once('/') {
                    Some((u, n)) => (format!("{u}/"), n),
                    None => (String::new(), cut),
                };
                self.goto(a, dir, Some((z, up)), Some(name));
            }
            None => {
                if let Some(up) = dir.parent() {
                    let name = dir.file_name().unwrap_or_default().text();
                    self.goto(a, up.to_path_buf(), None, Some(&name));
                }
            }
        }
    }

    /// The internal viewer: with the marked files, or with the file under the cursor and its
    /// neighbours to step through.
    fn view(&mut self, cur_only: bool) {
        let p = &self.panels[self.active];
        let Some((names, at)) = view_names(p, cur_only) else {
            return;
        };
        let (ext, path) = (mech::split_name(&names[at]).1.to_lowercase(), p.dir.at(&names[at]));
        let on = |k: &str| viewer::val(&self.set, k) == "1";
        let other = viewer::val(&self.set, "view.ext");
        let own = if p.remote.is_none() { thumbs::viewer_line(&self.set, &names[at], &path) } else { None };
        #[cfg(all(unix, not(target_os = "macos")))]
        if own.is_none() && p.zip.is_none() && on("view.media") && viewer::MEDIA.contains(&ext.as_str()) {
            return apps::open(self, vec![path]);
        }
        // a program listed for the file type goes first; films and sounds go to the system's program,
        // pictures the viewer cannot read to the program named for them
        let handed = match &p.zip {
            None if own.is_some() => Some(fsops::run_cmd(&p.dir, own.as_deref().unwrap_or_default())),
            None if on("view.media") && viewer::MEDIA.contains(&ext.as_str()) => Some(open::that_detached(&path)),
            None if on("view.ext_on") && !other.trim().is_empty() && viewer::OTHER_PICS.contains(&ext.as_str()) => {
                Some(fsops::edit(&path, other.trim()))
            }
            _ => None,
        };
        let list = view_sources(p, names);
        self.view_open(handed, list, at);
    }

    /// Opens the internal viewer, unless a program was handed the file already.
    fn view_open(&mut self, handed: Option<std::io::Result<()>>, list: Vec<viewer::Src>, at: usize) {
        match handed {
            Some(Ok(())) => {}
            Some(Err(e)) => self.error(e),
            None => match viewer::Viewer::open(&self.set, list, at) {
                Ok(v) => self.view_show(v),
                Err(e) => self.error(e),
            },
        }
    }

    /// True (with a message) when the active panel shows an archive, which is read-only here.
    fn in_zip(&mut self) -> bool {
        if self.panels[self.active].remote.is_some() {
            let text = tr(self.de, "Das geht auf einem FTP-Server nicht.", "This does not work on an FTP server.");
            self.info("FTP", text);
            return true;
        }
        let z = self.panels[self.active].zip.is_some();
        if z {
            let text = tr(self.de, "Das geht innerhalb eines Archivs nicht.", "This does not work inside an archive.");
            self.info("ZIP", text);
        }
        z
    }

    fn toggle(&mut self, count_dir: bool) {
        let p = &mut self.panels[self.active];
        let in_zip = p.zip.is_some() || p.remote.is_some();
        let cursor = p.cursor;
        let Some(e) = p.entries.get_mut(cursor).filter(|e| e.name != "..") else {
            return;
        };
        e.selected ^= true;
        if count_dir && e.selected && e.is_dir && !e.sized && !in_zip {
            let name = e.name.clone();
            self.count_one(&name);
        }
    }

    fn step(&mut self, d: isize, select: bool) {
        // a long jump (page, Home, End) with Shift marks everything it passes; a step marks the cursor's row as before
        let jump = d.abs() > 1;
        if select && !jump {
            self.toggle(false);
        }
        let p = &mut self.panels[self.active];
        let last = p.entries.len().saturating_sub(1) as isize;
        let from = p.cursor;
        p.cursor = (p.cursor as isize).saturating_add(d).clamp(0, last) as usize;
        if select && jump {
            self.mark_span(self.active, from, self.panels[self.active].cursor);
        }
        let p = &mut self.panels[self.active];
        p.reveal();
        let m = p.list.margin;
        if m > 0 && p.grid.2 <= 1 && 2 * m <= p.rows {
            if d == -1 && p.cursor < p.top + m {
                p.top = p.cursor.saturating_sub(m);
            } else if d == 1 && p.cursor + m >= p.top + p.rows {
                p.top = (p.cursor + m + 1 - p.rows).min(p.entries.len().saturating_sub(p.rows));
            }
        }
    }

    /// Marks the rows from `a` to `b` (both included) in the active panel; the parent entry stays unmarked.
    fn mark_span(&mut self, i: usize, a: usize, b: usize) {
        let p = &mut self.panels[i];
        for e in p.entries.iter_mut().take(a.max(b) + 1).skip(a.min(b)).filter(|e| e.name != "..") {
            e.selected = true;
        }
    }

    fn exec(&mut self) {
        let line = std::mem::take(&mut self.cmdline).trim().to_string();
        if line.is_empty() {
            return;
        }
        // the password of a server's address is not kept
        let kept = if line.to_ascii_lowercase().contains("ftp") { ftpget::clean(&line) } else { line.clone() };
        self.cmd_hist.retain(|h| *h != kept);
        self.cmd_hist.insert(0, kept);
        self.cmd_hist.truncate(mech::CMD_HISTORY);
        self.save_conf();
        let line = self.alias(&line).unwrap_or(line);
        self.run_typed(&line);
    }

    fn clip_set(&mut self, ctx: &egui::Context, cut: bool) {
        let p = &self.panels[self.active];
        if p.zip.is_some() || p.remote.is_some() {
            return;
        }
        let paths: Vec<PathBuf> = p.targets().iter().map(|n| p.dir.at(n)).collect();
        if !paths.is_empty() {
            let files = clip::Files { paths, cut };
            if !clip::write(&files) {
                ctx.copy_text(Self::clip_paths(&files.paths));
            }
            self.clip = Some((files.paths, cut));
        }
    }

    fn clip_paths(paths: &[PathBuf]) -> String {
        paths.iter().map(|q| q.text()).collect::<Vec<_>>().join("\n")
    }

    fn paste(&mut self, clipboard: &str) {
        let arc = self.panels[self.active].zip.clone();
        if arc.is_none() && self.in_zip() {
            return;
        }
        let dir = self.panels[self.active].dir.clone();
        if let Some((paths, cut)) = self.clip.clone() {
            // Another copy operation invalidates the previously queued cut.
            if Self::clip_paths(&paths) != clipboard {
                self.clip = None;
                return;
            }
            if let Some(to) = arc {
                self.clip = self.clip.take().filter(|_| !cut);
                return self.arc_paste(to, paths, cut);
            }
            let items =
                paths.into_iter().filter_map(|s| Some((dir.join(s.file_name()?), s))).map(|(d, s)| (s, d)).collect();
            self.job = Some(Job::copy(tr(self.de, "Einfügen", "Paste"), items, cut));
            if cut {
                self.clip = None;
            }
        }
    }

    fn text_event(&mut self, ctx: &egui::Context, s: &str) {
        let m = ctx.input(|i| i.modifiers);
        // Alt with a key arrives as text too on Windows; the key itself is handled as a key, but the * has none
        if m.alt && !m.ctrl {
            if s == "*" {
                self.own_key(Some("*"), Key::Plus, egui::Modifiers::ALT);
            }
            return;
        }
        // without Ctrl and Alt these three arrive as text; a layout may need Shift for them, so a command
        // for the key with Shift counts first, then the one without
        let sign = matches!(s, "+" | "-" | "*") && self.cmdline.is_empty();
        let own = sign
            && (m.shift && self.own_key(Some(s), Key::Plus, egui::Modifiers::SHIFT)
                || self.own_key(Some(s), Key::Plus, Default::default()));
        if !own {
            self.text_key(ctx, s);
        }
    }

    fn keys(&mut self, ctx: &egui::Context) {
        let star = keys::num_star();
        if !self.idle(ctx)
            || self.rename.is_some()
            || self.x.update.updater.is_open()
            || ctx.egui_wants_keyboard_input()
        {
            return;
        }
        let events: Vec<egui::Event> = ctx.input_mut(|i| {
            let (mine, rest) = std::mem::take(&mut i.events).into_iter().partition(|e| {
                matches!(
                    e,
                    egui::Event::Key { .. }
                        | egui::Event::Text(_)
                        | egui::Event::Copy
                        | egui::Event::Cut
                        | egui::Event::Paste(_)
                )
            });
            i.events = rest;
            mine
        });
        if self.quick_active() {
            self.x.qfocus = self.quick_keys(ctx, &events);
            return;
        }
        let m = ctx.input(|i| if i.focused { i.modifiers } else { Default::default() });
        if star && m.ctrl {
            self.own_key(Some("*"), Key::Plus, m);
        }
        for e in events {
            match e {
                egui::Event::Text(s) => self.text_event(ctx, &s),
                egui::Event::Copy => self.clip_set(ctx, false),
                egui::Event::Cut => self.clip_set(ctx, true),
                egui::Event::Paste(s) => {
                    if !self.paste_text(&s) && !self.paste_files() {
                        self.paste(&s);
                    }
                }
                egui::Event::Key { key, pressed: true, modifiers, .. } => self.key(ctx, key, modifiers),
                _ => {}
            }
        }
    }

    /// Typed text: into the find box, the command line, or as the list's own sign (+ - * and space act on the list while the command line is empty).
    fn text_key(&mut self, ctx: &egui::Context, s: &str) {
        let finding = self.panels[self.active].find.is_some();
        let shift = ctx.input(|i| i.modifiers.shift);
        let cmd = text_cmd(s, shift);
        if finding {
            self.find_add(s);
        } else if !self.cmdline.is_empty() {
            self.comp_cut();
            self.cmdline.push_str(s);
        } else if let Some(c) = cmd {
            self.todo.push(c);
        } else if s == " " {
            self.toggle(self.opts.space_sizes);
        } else if matches!(self.opts.quick, 2 | 3) {
            // letters alone search; the kind with a search window works the same here
            self.find_add(s);
        } else if self.opts.show_cmd {
            self.cmdline.push_str(s);
        }
    }

    fn key(&mut self, ctx: &egui::Context, key: Key, m: egui::Modifiers) {
        let c = m.ctrl || m.command;
        let m = keys::with_super(ctx, m);
        if (m.is_none() && self.comp_key(key)) || self.own_key(None, key, m) {
            return;
        }
        if self.find_key(key, m) || (!c && !m.alt && (self.sep_key(key) || self.tree_key(key))) {
            return;
        }
        if let Some((side, cmd)) = cmds::key(key, m) {
            return self.fire(side, cmd);
        }
        // the key groups do not overlap; a group that does not take the key gives nothing
        let cmd = self
            .move_key(key, m, c)
            .or_else(|| self.edit_key(key, m, c))
            .or_else(|| self.view_key(ctx, key, m, c))
            .or_else(|| self.file_key(key, m, c))
            .or_else(|| self.letter_key(key, m, c));
        if let Some(cmd) = cmd {
            self.todo.push(cmd);
        }
    }

    /// Tab, arrows, page keys, Home and End: the cursor and the active panel move.
    fn move_key(&mut self, key: Key, m: egui::Modifiers, c: bool) -> Option<Cmd> {
        let page = self.panels[self.active].rows.max(2) as isize - 1;
        let grid = self.panels[self.active].grid;
        let (down, right) = (grid.0.max(1) as isize, grid.1 as isize);
        match key {
            // the settings can turn Ctrl+Tab into the list of tabs or the way back to the tab before
            Key::Tab if c && !m.shift && self.set.on("tabs.strg_tab_oeffnet") => Some(Cmd::X(cmds::X::TabList)),
            Key::Tab if c && !m.shift && self.set.on("tabs.strg_tab_zum") => {
                Some(Cmd::X(cmds::X::TabN(self.x.last_tab[self.active] as u8 + 1)))
            }
            Key::Tab if c => Some(Cmd::Tab(if m.shift { -1 } else { 1 })),
            // to the tree beside the lists; from there Tab comes back
            Key::Tab if m.shift && self.sep() > 0 => {
                self.tree_focus(self.active);
                None
            }
            // the quick view beside the list takes the keys; the same key gives them back
            Key::Tab if self.quick == Some(1 - self.active) => {
                self.x.qfocus = true;
                None
            }
            Key::Tab => {
                self.active ^= 1;
                None
            }
            Key::ArrowLeft if m.alt => Some(Cmd::Back),
            Key::ArrowRight if m.alt => Some(Cmd::Forward),
            // only lists with several columns have a sideways step
            Key::ArrowLeft => self.step_none(-right, false),
            Key::ArrowRight => self.step_none(right, false),
            Key::ArrowUp => self.step_none(-down, m.shift),
            Key::ArrowDown => self.step_none(down, m.shift),
            Key::PageUp if c => Some(Cmd::Parent),
            Key::PageDown if c => {
                self.arc_enter();
                None
            }
            Key::PageUp => self.step_none(-page, m.shift),
            Key::PageDown => self.step_none(page, m.shift),
            Key::Home => self.step_none(isize::MIN / 2, m.shift),
            Key::End => self.step_none(isize::MAX / 2, m.shift),
            _ => None,
        }
    }

    /// A cursor step that leaves nothing else to do.
    fn step_none(&mut self, d: isize, select: bool) -> Option<Cmd> {
        self.step(d, select);
        None
    }

    /// Enter, Backspace, Escape and Insert: the command line, and Enter starts the list or the typed command.
    fn edit_key(&mut self, key: Key, m: egui::Modifiers, c: bool) -> Option<Cmd> {
        match key {
            Key::Enter if m.alt => Some(Cmd::Props),
            Key::Enter if c => {
                // name (with Shift: full path) into the command line
                let p = &self.panels[self.active];
                if let Some(e) = p.cur() {
                    let s = if m.shift { p.dir.at(&e.name).text() } else { e.name.clone() };
                    self.cmdline += &if s.contains(' ') { format!("\"{s}\" ") } else { format!("{s} ") };
                }
                None
            }
            // typed text starts with Enter, unless the settings want the cursor in the command line for that
            Key::Enter if !self.opts.cmd_focus && !self.cmdline.trim().is_empty() => {
                self.exec();
                None
            }
            Key::Enter => Some(Cmd::Open),
            Key::Backspace if !self.cmdline.is_empty() => {
                // the first press only takes away what was appended by itself
                if !self.comp_cut() {
                    self.cmdline.pop();
                }
                None
            }
            Key::Backspace => Some(Cmd::Parent),
            Key::Escape => {
                self.cmdline.clear();
                None
            }
            Key::Insert => {
                self.toggle(false);
                self.step(1, false);
                None
            }
            _ => None,
        }
    }

    /// F1 to F3, F8 and Delete: help, the view modes, sorting, viewing and the trash.
    fn view_key(&mut self, ctx: &egui::Context, key: Key, m: egui::Modifiers, c: bool) -> Option<Cmd> {
        match key {
            Key::F8 if c => Some(Cmd::Tree),
            Key::Delete | Key::F8 if m.shift => Some(Cmd::DeleteHard),
            Key::Delete | Key::F8 => Some(Cmd::Delete),
            Key::F1 if c && m.shift => Some(Cmd::Mode(3)),
            Key::F1 if c => Some(Cmd::Mode(1)),
            Key::F2 if c && m.shift => Some(Cmd::Mode(2)),
            Key::F2 if c => Some(Cmd::Mode(0)),
            Key::F2 if m.shift => Some(Cmd::CmpDirs),
            Key::F1 | Key::F2 if m.alt => {
                egui::Popup::open_id(ctx, egui::Id::unique(("drives", (key == Key::F2) as usize)));
                None
            }
            Key::F1 => Some(Cmd::Keys),
            Key::F2 => Some(Cmd::Reread),
            Key::F3 if c => Some(Cmd::Sort(0)),
            Key::F3 => {
                // the settings give one of the three keys to "the file under the cursor"; estimated: the other
                // two keep their order, marked files first, then the external viewer
                let (k, cur) = (if m.alt { 2 } else { m.shift as usize }, self.opts.viewer_key as usize);
                Some(if k == cur {
                    Cmd::ViewCur
                } else if k == [1, 0, 0][cur.min(2)] {
                    Cmd::View
                } else {
                    Cmd::ViewExt
                })
            }
            _ => None,
        }
    }

    /// F4 to F7, F9 and F10: editing, copying, moving, searching and the archives.
    fn file_key(&mut self, key: Key, m: egui::Modifiers, c: bool) -> Option<Cmd> {
        match key {
            Key::F4 if c => Some(Cmd::Sort(1)),
            Key::F4 if m.alt => Some(Cmd::Exit),
            Key::F4 if m.shift => Some(Cmd::NewFile),
            Key::F4 => Some(Cmd::Edit),
            Key::F5 if c => Some(Cmd::Sort(3)),
            Key::F5 if m.alt => Some(Cmd::Pack),
            Key::F5 => Some(Cmd::Copy),
            Key::F6 if c => Some(Cmd::Sort(2)),
            Key::F6 if m.shift => Some(Cmd::Rename),
            Key::F6 if m.alt => Some(Cmd::Unpack),
            Key::F6 => Some(Cmd::Move),
            Key::F7 if c => Some(Cmd::Sort(4)),
            Key::F7 if m.alt => Some(Cmd::Search),
            Key::F7 => Some(Cmd::MkDir),
            Key::F9 if m.alt && m.shift => Some(Cmd::TestZip),
            Key::F9 if m.alt => Some(Cmd::Unpack),
            Key::F10 if m.alt => Some(Cmd::CdTree),
            _ => None,
        }
    }

    /// The letter keys with Ctrl: tabs, hot list, sorting-free shortcuts, FTP, and the command line's own keys.
    fn letter_key(&mut self, key: Key, m: egui::Modifiers, c: bool) -> Option<Cmd> {
        match key {
            Key::Q if c => Some(Cmd::Quick),
            Key::T if c => Some(Cmd::NewTab),
            Key::W if c && m.shift => Some(Cmd::CloseTabs),
            Key::W if c => Some(Cmd::CloseTab),
            Key::B if c => Some(Cmd::Branch),
            Key::D if c => Some(Cmd::Hotlist),
            Key::M if c => Some(Cmd::MultiRename),
            Key::Z if c => Some(Cmd::Note),
            Key::F if c && m.shift => Some(Cmd::FtpOff),
            Key::F if c => Some(Cmd::FtpList),
            Key::N if c => Some(Cmd::FtpNew),
            Key::Plus if c => Some(Cmd::SelAll),
            Key::Minus if c => Some(Cmd::UnselAll),
            Key::Plus if m.alt => Some(Cmd::SelExt),
            Key::A if c => Some(Cmd::SelAll),
            Key::R if c => Some(Cmd::Reread),
            Key::U if c => Some(Cmd::Swap),
            Key::L if c => Some(Cmd::CalcSpace),
            Key::Backslash if c => Some(Cmd::Root),
            Key::P if c => {
                self.cmdline += &self.panels[self.active].shown();
                None
            }
            Key::E if c => {
                if let Some(h) = self.cmd_hist.first() {
                    self.cmdline = h.clone();
                }
                None
            }
            Key::Y if c => {
                self.cmdline.clear();
                None
            }
            _ => None,
        }
    }

    fn run(&mut self, c: Cmd, ctx: &egui::Context) {
        let (a, o) = (self.active, 1 - self.active);
        let de = self.de;
        let dir = self.panels[a].dir.clone();
        let names = self.panels[a].targets();
        let other = self.panels[o].dir.clone();
        if names.is_empty() && needs_files(c) {
            self.x.arg = None;
            let text = "Bitte zuerst Dateien markieren oder den Cursor auf eine Datei stellen.";
            return self.info(
                tr(de, "Nichts markiert", "Nothing marked"),
                tr(de, text, "Please mark files first or put the cursor on a file."),
            );
        }
        if self.panels[a].remote.is_some() && self.run_remote(c) {
            return;
        }
        if self.panels[o].remote.is_some() && refused_by_ftp(c) {
            return self.info(
                "FTP",
                tr(
                    de,
                    "Das andere Fenster zeigt einen FTP-Server. Dorthin geht nur Kopieren und Verschieben (F5, F6).",
                    "The other panel shows an FTP server. Only copying and moving (F5, F6) go there.",
                ),
            );
        }
        match c {
            Cmd::Reread => self.ftp_reread(),
            Cmd::Open => self.open(),
            Cmd::Parent => self.parent(),
            Cmd::Root => self.goto_root(a, &dir),
            Cmd::Back => self.history_step(a, true),
            Cmd::Forward => self.history_step(a, false),
            Cmd::View => self.view(false),
            Cmd::ViewCur => self.view(true),
            Cmd::ViewExt => self.view_ext(a, &dir),
            Cmd::Edit => self.edit_cur(a, &dir),
            Cmd::Copy => self.copy_move(false, o),
            Cmd::Move => self.copy_move(true, o),
            Cmd::MkDir => self.make_folder(),
            Cmd::Delete => self.delete(true, a, &dir, names),
            Cmd::DeleteHard => self.delete(false, a, &dir, names),
            Cmd::Pack => self.pack_open(false),
            Cmd::Unpack => self.unpack(a, &dir, &other, de),
            Cmd::Search => self.search(),
            Cmd::SelGroup => self.select_group(true),
            Cmd::UnselGroup => self.select_group(false),
            // files and folders (MarkDirectories = 1), never the parent row; the settings can keep folders out of marking
            Cmd::SelAll | Cmd::UnselAll | Cmd::Invert => self.mark_all(a, c),
            Cmd::SelExt => self.select_ext(a),
            Cmd::Sort(m) => self.sort_by(a, m),
            Cmd::Reverse => {
                let p = &mut self.panels[a];
                p.sort.1 ^= true;
                p.resort(None);
            }
            Cmd::Swap => {
                self.panels.swap(0, 1);
                self.tabs.swap(0, 1);
                self.tab.swap(0, 1);
                self.quick = self.quick.map(|q| 1 - q);
                self.x.watch.swap();
                self.active = o;
                self.save_conf();
            }
            Cmd::Match => {
                let zip = self.panels[a].zip.clone();
                self.goto(o, dir, zip, None);
            }
            Cmd::Hidden => self.toggle_hidden(),
            Cmd::CopyNames => ctx.copy_text(names.join("\n")),
            Cmd::CopyPaths => ctx.copy_text(names.iter().map(|n| dir.at(n).text()).collect::<Vec<_>>().join("\n")),
            Cmd::CalcSpace => self.calc_space(&names, &dir),
            Cmd::NewFile => self.new_file(),
            Cmd::Rename => self.rename_one(&names),
            Cmd::Props => self.props(a, &dir),
            Cmd::Shell => self.shell(&dir),
            Cmd::Desktop => self.desktop(a),
            Cmd::Cd => self.input(
                Ask::Cd,
                tr(de, "Verzeichnis wechseln", "Change directory"),
                tr(de, "Pfad:", "Path:").into(),
                dir.text(),
            ),
            Cmd::Exit if overask::working(self) => self.x.quit = true,
            Cmd::Exit => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            Cmd::About => self.x.update.updater.open_about(),
            Cmd::Keys => self.info(tr(de, "Tastatur", "Keyboard"), tr(de, KEYS_DE, KEYS_EN)),
            Cmd::Lang => {
                self.de ^= true;
                update::set_german(self.de);
                self.save_conf();
            }
            _ => self.run_more(c, ctx),
        }
    }

    /// The root of the folder's drive, as a folder of the panel.
    fn goto_root(&mut self, a: usize, dir: &Path) {
        let root = dir.ancestors().last().unwrap_or(dir).to_path_buf();
        self.goto(a, root, None, None);
    }

    /// Back or forward in the folder history of a panel; a folder that does not open leaves the history where it was.
    fn history_step(&mut self, a: usize, back: bool) {
        let p = &mut self.panels[a];
        // the side may have come to another folder by itself, up from one that is gone
        let here = p.spot();
        if p.hist.get(p.hist_pos) != Some(&here) {
            p.hist_pos = p.hist.iter().rposition(|h| *h == here).unwrap_or(p.hist_pos);
        }
        let pos = if back { p.hist_pos.checked_sub(1) } else { Some(p.hist_pos + 1).filter(|n| *n < p.hist.len()) };
        if let Some(pos) = pos {
            // the position moves once the folder is open: a slow one can be given up, an archive ask for its password
            p.x.step = Some(pos);
            let d = p.hist[pos].clone();
            self.go_spot(a, &d);
        }
    }

    /// F4-style viewing with the external viewer; without one, or inside an archive, the internal viewer shows it.
    fn view_ext(&mut self, a: usize, dir: &Path) {
        let cur = self.panels[a].cur().filter(|e| !e.is_dir).map(|e| dir.at(&e.name));
        match cur {
            // the program of the file's type stands in for a viewer nobody set
            #[cfg(all(unix, not(target_os = "macos")))]
            Some(p) if self.opts.viewer.is_empty() && self.panels[a].zip.is_none() && apps::view(self, &p) => {}
            // no external viewer, or nothing on disk to hand it: the internal one shows the file
            _ if self.opts.viewer.is_empty() || self.panels[a].zip.is_some() => self.view(true),
            Some(p) => {
                if let Err(e) = fsops::edit(&p, &self.opts.viewer) {
                    self.error(e);
                }
            }
            None => {}
        }
    }

    /// Opens the file under the cursor in the editor; inside an archive a copy of it, which goes back once it is changed.
    fn edit_cur(&mut self, a: usize, dir: &Path) {
        let Some(name) = self.panels[a].cur().filter(|e| !e.is_dir).map(|e| e.name.clone()) else { return };
        if let Some((arc, pre)) = self.panels[a].zip.clone() {
            return self.arc_edit(arc, format!("{pre}{name}"));
        }
        if !self.in_zip() {
            if let Err(e) = fsops::edit(&dir.at(name), &self.opts.editor) {
                self.error(e);
            }
        }
    }

    /// Copy or move to the other panel; into an archive it is packing.
    fn copy_move(&mut self, mv: bool, o: usize) {
        if self.panels[o].zip.is_some() {
            return self.pack_open(mv); // copying into an archive is packing
        }
        copydlg::open_copy(self, if mv { copydlg::Kind::Move } else { copydlg::Kind::Copy });
    }

    fn make_folder(&mut self) {
        if self.panels[self.active].zip.is_some() {
            self.arc_ask_new(true);
        } else if !self.in_zip() {
            attrdlg::open_folder(self);
        }
    }

    fn new_file(&mut self) {
        if self.panels[self.active].zip.is_some() {
            self.arc_ask_new(false);
        } else if !self.in_zip() {
            attrdlg::open_file(self, true);
        }
    }

    /// Delete the names with the dialog; inside an archive they are removed from it. F8 goes to the bin when the settings say so.
    fn delete(&mut self, to_bin: bool, a: usize, dir: &Path, names: Vec<String>) {
        if let Some((zip, pre)) = self.panels[a].zip.clone() {
            return self.arc_delete(zip, pre, names);
        }
        if self.in_zip() {
            return;
        }
        let trash = to_bin && self.opts.trash;
        copydlg::open_delete(self, names.iter().map(|n| dir.at(n)).collect(), trash);
    }

    /// Unpack the marked archives (or the one under the cursor) into the other panel's folder; inside an archive it is copying out.
    fn unpack(&mut self, a: usize, dir: &Path, other: &Path, de: bool) {
        let names = self.panels[a].targets();
        if self.panels[a].zip.is_some() {
            return self.todo.push(Cmd::Copy); // inside an archive, unpacking is copying out
        }
        let conf = self.pack_conf();
        let arcs: Vec<PathBuf> =
            names.iter().map(|n| dir.at(n)).filter(|p| p.is_file() && conf.kind_at(p).is_some()).collect();
        if arcs.is_empty() {
            return self.info(
                "ZIP",
                tr(de, "Bitte den Cursor auf ein Archiv stellen.", "Please put the cursor on an archive."),
            );
        }
        copydlg::open_unpack(self, arcs, other.to_path_buf());
    }

    fn search(&mut self) {
        let f = find::Find::new(self);
        self.tool(f);
    }

    /// The search window with `dir` as the place to look in.
    fn search_in(&mut self, dir: String) {
        let mut f = find::Find::new(self);
        f.q.dirs = dir;
        self.tool(f);
    }

    fn toggle_hidden(&mut self) {
        self.x.unsaved.remove("hidden");
        self.hidden ^= true;
        self.reload();
        self.save_conf();
    }

    fn select_group(&mut self, on: bool) {
        let pat = self.last_pat.clone();
        self.tool(find::Group::new(Some(on), pat));
    }

    /// Marks or unmarks all rows of the panel; the parent row is never marked.
    fn mark_all(&mut self, a: usize, c: Cmd) {
        let dirs = self.opts.num_dirs;
        for e in self.panels[a].entries.iter_mut().filter(|e| e.name != "..") {
            e.selected = match c {
                Cmd::SelAll => e.selected || dirs || !e.is_dir,
                Cmd::UnselAll => false,
                _ => !e.selected && (dirs || !e.is_dir),
            };
        }
    }

    /// Marks the files with the cursor's extension.
    fn select_ext(&mut self, a: usize) {
        if let Some(e) = self.panels[a].cur().filter(|e| e.name != "..") {
            let ext = mech::split_name(&e.name).1;
            let pat = if ext.is_empty() { "*.".to_string() } else { format!("*.{ext}") };
            self.mark(&pat, true);
        }
    }

    /// Counts the files, folders and bytes of the marked names in the background.
    fn calc_space(&mut self, names: &[String], dir: &Path) {
        if self.in_zip() {
            return;
        }
        let (de, fmt) = (self.de, self.opts.fmt);
        let title = tr(de, "Speicherbedarf", "Occupied space");
        let paths: Vec<PathBuf> = names.iter().map(|n| dir.at(n)).collect();
        self.spawn_reading(title, move |stop, note| {
            let mut all = (0, 0, 0);
            for p in &paths {
                work::say(note, p.display());
                let Some(c) = fsops::count_until(p, stop) else {
                    return Out::Msg(title.into(), String::new(), false);
                };
                all = (all.0 + c.0, all.1 + c.1, all.2 + c.2);
            }
            let text = format!(
                "{} {}, {} {}\n{} Bytes ({})",
                all.0,
                tr(de, "Datei(en)", "file(s)"),
                all.1,
                tr(de, "Verzeichnis(se)", "folder(s)"),
                mech::thousands(all.2, &fmt),
                mech::size_k(all.2, &fmt)
            );
            Out::Msg(title.into(), text, false)
        });
    }

    /// Renames the cursor's name in place, when there is exactly one name and it is not inside an archive.
    fn rename_one(&mut self, names: &[String]) {
        if let [one] = names {
            if self.panels[self.active].zip.is_some() || !self.in_zip() {
                // in a branch view the file stays in its folder: only the name itself is written anew
                self.rename = Some((names::leaf(one).to_string(), true));
            }
        }
    }

    /// The properties of the cursor's entry in a dialog.
    fn props(&mut self, a: usize, dir: &Path) {
        if let Some(e) = self.panels[a].cur().cloned() {
            let de = self.de;
            let size = if e.is_dir && !e.sized {
                "<DIR>".to_string()
            } else {
                format!("{} Bytes", mech::thousands(e.size, &self.opts.fmt))
            };
            let path = dir.at(&e.name);
            #[cfg_attr(any(windows, target_os = "macos"), allow(unused_mut))]
            let mut text = format!("{}\n{}\n{size}\n{}\n{}", e.name, path.display(), e.date, e.attr);
            #[cfg(all(unix, not(target_os = "macos")))]
            if self.panels[a].zip.is_none() && self.panels[a].remote.is_none() {
                text += &rights::facts(&path, &e.link, de);
            }
            self.info(tr(de, "Eigenschaften", "Properties"), text);
        }
    }

    fn shell(&mut self, dir: &Path) {
        if let Err(e) = fsops::terminal(dir) {
            self.error(e);
        }
    }

    fn desktop(&mut self, a: usize) {
        if let Some(h) = fsops::home() {
            #[cfg(all(unix, not(target_os = "macos")))]
            let desk = lnx::user_dir("DESKTOP").unwrap_or_else(|| h.join("Desktop"));
            #[cfg(not(all(unix, not(target_os = "macos"))))]
            let desk = h.join("Desktop");
            self.goto(a, desk, None, None);
        }
    }

    /// Quick search: the cursor goes to the next name that fits `typed`, from row `from` on in direction `d`.
    fn find_step(&mut self, typed: &str, from: usize, d: isize) -> bool {
        let (begin, end) = (self.opts.quick_begin, self.opts.quick_end);
        let p = &mut self.panels[self.active];
        let len = p.entries.len() as isize;
        for k in 0..len {
            let n = (from as isize + d * k).rem_euclid(len) as usize;
            if p.entries[n].name != ".." && mech::quick_match(&p.entries[n].name, typed, begin, end) {
                p.cursor = n;
                p.reveal();
                return true;
            }
        }
        false
    }

    /// One more character for the quick search; one that leads to no name is not taken.
    fn find_add(&mut self, s: &str) {
        let p = &mut self.panels[self.active];
        if p.tree.is_some() {
            return;
        }
        p.x.live &= p.find.is_some();
        let typed = p.find.clone().unwrap_or_default() + s;
        if p.x.live {
            p.find = Some(typed.clone());
            return self.quick_set(self.active, &typed);
        }
        let from = p.cursor;
        if self.find_step(&typed, from, 1) {
            self.panels[self.active].find = Some(typed);
        }
    }

    /// Keys of the quick search; true = the key is used up.
    fn find_key(&mut self, key: Key, m: egui::Modifiers) -> bool {
        let a = self.active;
        // Ctrl+Alt+letter or Alt+letter starts the search (and goes on with it), as the settings say
        let combo = match self.opts.quick {
            0 => m.ctrl && m.alt,
            1 => m.alt && !m.ctrl,
            _ => false,
        };
        let letter = Some(key.name()).filter(|n| n.len() == 1 && n.chars().all(|c| c.is_ascii_alphanumeric()));
        if let (true, Some(n)) = (combo, letter) {
            self.find_add(&n.to_lowercase());
            return true;
        }
        let Some(mut typed) = self.panels[a].find.clone() else {
            return false;
        };
        let (cur, len) = (self.panels[a].cursor, self.panels[a].entries.len().max(1));
        let live = self.panels[a].x.live;
        match key {
            // the quick filter: the keys that move the cursor work in the shorter list
            Key::ArrowDown | Key::ArrowUp | Key::ArrowLeft | Key::ArrowRight if live => return false,
            Key::PageDown | Key::PageUp | Key::Home | Key::End | Key::Insert if live => return false,
            Key::Escape if live => self.quick_end(a),
            Key::Backspace if live && !typed.is_empty() => {
                typed.pop();
                self.panels[a].find = Some(typed.clone());
                self.quick_set(a, &typed);
            }
            Key::Backspace => {
                typed.pop();
                self.panels[a].find = Some(typed).filter(|t| !t.is_empty());
            }
            Key::ArrowDown => {
                self.find_step(&typed, (cur + 1) % len, 1);
            }
            Key::ArrowUp => {
                self.find_step(&typed, (cur + len - 1) % len, -1);
            }
            Key::Escape => self.panels[a].find = None,
            // a key that types: its character arrives as text
            _ if !m.ctrl && !m.alt && !m.command && (letter.is_some() || TYPING.contains(&key)) => {}
            // every other key ends the search and does its usual work
            _ => {
                self.panels[a].find = None;
                return false;
            }
        }
        true
    }

    /// Group select/unselect with a wildcard pattern, a regular expression ("<") or a saved search (">");
    /// files and folders, never the parent row.
    fn mark(&mut self, pat: &str, on: bool) {
        self.mark_of(pat, on, if on { 0 } else { 3 });
    }

    /// Marks what fits; `what`: 0 files, folders as the settings say, 1 files, 2 folders, 3 both.
    fn mark_of(&mut self, pat: &str, on: bool, what: u8) {
        let mut f = match find::Filter::new(&self.set, pat, self.de) {
            Ok(f) => f,
            Err(e) => return self.error(e),
        };
        let mut hit = false;
        let dirs = self.opts.num_dirs;
        let p = &mut self.panels[self.active];
        let local = (p.zip.is_none() && p.remote.is_none()).then(|| p.dir.clone());
        for e in p.entries.iter_mut().filter(|e| e.name != ".." && cmds::fits(what, e.is_dir, dirs)) {
            if f.ok(e, local.as_deref()) {
                e.selected = on;
                hit = true;
            }
        }
        if !hit {
            let (title, text) =
                (tr(self.de, "Markieren", "Mark"), tr(self.de, "Keine Dateien gefunden!", "No files found!"));
            self.info(title, text);
        }
    }

    fn input_done(&mut self, ask: Ask, text: String) {
        let a = self.active;
        let de = self.de;
        let dir = self.panels[a].dir.clone();
        let names = self.panels[a].targets();
        let text = text.trim();
        let full = |t: &str| dir.at(t); // an absolute path replaces dir
        match ask {
            Ask::Copy => {
                let title = tr(de, "Kopieren", "Copy");
                let t = text.strip_suffix("*.*").unwrap_or(text);
                if self.ftp_copy(t, 0, "", false) {
                    return;
                }
                let dst = full(t);
                if let Some((zip, pre)) = self.panels[a].zip.clone() {
                    let plan = fsops::Plan { paths: !self.panels[a].branch, ..Default::default() };
                    match Job::unpack_plan(title, &zip, &pre, Some(names.as_slice()), &dst, plan) {
                        Ok(j) => self.start(j),
                        Err(e) => self.error(e),
                    }
                } else {
                    // one file and a target that is no folder = copy under a new name
                    let into = t.is_empty() || t.ends_with(['/', '\\']) || dst.is_dir() || names.len() > 1;
                    // the branch view lists files with their sub-folder: they arrive side by side
                    let items = names
                        .iter()
                        .map(|n| {
                            let to = if into { dst.at(names::leaf(n)) } else { dst.clone() };
                            (dir.at(n), to)
                        })
                        .collect();
                    self.land = None;
                    self.start(Job::copy(title, items, false));
                }
            }
            Ask::Cd => self.open_place(a, text),
            other => self.input_more(other, text),
        }
    }

    fn do_rename(&mut self, new: &str) {
        let a = self.active;
        let p = &self.panels[a];
        let Some(old) = p.cur().map(|e| e.name.clone()) else {
            return;
        };
        let new = new.trim();
        if new.is_empty() || new == names::leaf(&old) {
            return;
        }
        if p.remote.is_some() {
            return self.ftp_rename(&old, new);
        }
        if let Some((arc, pre)) = p.zip.clone() {
            return self.arc_rename(arc, &pre, &old, new);
        }
        // in the branch view the name carries its sub-folder: the file stays in it
        let land = raw::path(&old).with_file_name(raw::path(new)).text();
        let (from, to) = (p.dir.at(&old), p.dir.at(&land));
        // a different existing file must not be replaced silently (same file = only upper/lower case changed)
        let taken = std::fs::symlink_metadata(&to).is_ok() && !same_file::is_same_file(&from, &to).unwrap_or(false);
        let res = if taken {
            Err(std::io::Error::other(tr(self.de, "Name existiert bereits", "Name already exists")))
        } else {
            std::fs::rename(&from, &to)
        };
        match res {
            Ok(()) => {
                self.reload();
                self.panels[a].resort(Some(&land));
            }
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                admin::report(self, e.to_string(), vec![admin::Op::Rename(from, to)])
            }
            Err(e) => self.error(e),
        }
    }

    /// File operations and searches advance a little every frame.
    fn work(&mut self, ctx: &egui::Context) {
        if self.job.is_some() {
            self.conf_jobs();
            self.step_job(ctx);
        }
        self.work_more(ctx);
    }

    /// Tells the jobs the settings as they are now. No job takes a step without them.
    pub(crate) fn conf_jobs(&mut self) {
        let conf = self.job_conf();
        let pics = self.opts.th.store.as_ref().filter(|s| s.1).map(|s| (s.0.clone(), thumbs::size(&self.opts)));
        for j in self.job.iter_mut().chain(self.bg.iter_mut()) {
            j.conf = conf;
            if let Some((ask, verify)) = j.sync {
                (j.conf.ask_overwrite, j.conf.verify) = (ask, verify);
            }
            j.thumbs = pics.clone();
        }
    }

    /// The settings a copy job runs with: the copy method, the buffer sizes, the drive groups, the questions and the rate.
    fn job_conf(&self) -> fsops::JobConf {
        let o = &self.opts;
        // the page "Kopieren und Löschen": the expert's values count once the usual method is switched off
        let own = !self.set.on("kopieren.standard_kopiermethode_benut");
        let compat = own && self.set.on("kopieren.kompatibilitaetsmodus_fuer_f");
        let kb = |k: &str| self.set.num(k, 1, 1 << 20) as u32;
        fsops::JobConf {
            method: if own { self.set.num("kopieren.kopiermethode_nur_fuer", 0, 2) as u8 } else { 0 },
            blocks: if own {
                ["kopieren.klein_selbes", "kopieren.klein_anderes", "kopieren.gross_selbes", "kopieren.gross_anderes"]
                    .map(kb)
            } else {
                mech::COPY_BLOCKS
            },
            same: fsops::drive_groups(self.set.get("kopieren.selbe_platte")),
            compat: if compat { fsops::letters(self.set.get("kopieren.kompat_laufwerke")) } else { 0 },
            compat_usb: compat && self.set.on("kopieren.usb_speichersticks"),
            shell_del: self.set.on("kopieren.benutze_explorer_loeschmetho"),
            verify: o.verify,
            dir_dates: o.dir_dates,
            ask_overwrite: o.ask_overwrite,
            ask_readonly: o.ask_readonly,
            ask_hidden: o.ask_hidden,
            ask_nonempty: o.ask_nonempty,
            ask_errors: true,
            keep_broken: self.set.on("zip.behalte_defekte_dateien"),
            precount: self.set.on("operation.vor_dem_kopieren"),
            rate: copydlg::rate(&self.set),
        }
    }

    /// Steps the running copy; when it is done, its sound plays, the panels reread and its errors are shown.
    fn step_job(&mut self, ctx: &egui::Context) {
        let ends = self.job.as_mut().is_some_and(|j| j.step(Duration::from_millis(12)));
        // a big file: the window looks again now and then; many small ones: at once
        let slow = self.job.as_ref().is_some_and(|j| j.slow() || j.paused || j.ask.is_some());
        if ends {
            let job = self.job.take().unwrap();
            self.job_sound(&job);
            self.reload();
            if let Some(name) = self.land.take() {
                self.panels[self.active].resort(Some(&name));
            }
            self.job_end(job);
        }
        ctx.request_repaint_after(Duration::from_millis(if slow { 40 } else { 0 }));
    }

    /// What went wrong in a job that is done is told, and what follows it runs.
    fn job_end(&mut self, job: Job) {
        let ok = job.errors.is_empty();
        if !ok {
            self.show_job_errors(&job.errors, job.denied);
        }
        self.job_after(ok, ok && job.left_out == 0);
    }

    /// The errors of a run (at most twelve, the rest is counted).
    fn job_report(&self, errors: &[String]) -> String {
        let more = errors.len().saturating_sub(12);
        let mut lines: Vec<String> = errors[..errors.len() - more].iter().map(|e| fsops::say(self.de, e)).collect();
        if more > 0 {
            lines.push(format!("... (+{more})"));
        }
        lines.join("\n")
    }

    /// `denied`: what of it the administrator could do.
    fn show_job_errors(&mut self, errors: &[String], denied: Vec<admin::Op>) {
        let text = self.job_report(errors);
        // the window that started a run comes back once the message is closed
        if matches!(self.dlg, Dlg::Tool(_)) {
            self.x.back.push(std::mem::replace(&mut self.dlg, Dlg::None));
        }
        admin::report(self, text, denied);
    }

    fn screenshot(&mut self, ctx: &egui::Context) {
        let Some(path) = &self.shot else { return };
        self.frames += 1;
        if self.frames == 120 {
            let (path, state, de) = (path.clone(), self.shot_state.clone(), self.de);
            ctx.request_screenshot(move |img: Arc<egui::ColorImage>| {
                let done = image::save_buffer(
                    &path,
                    img.as_raw(),
                    img.resolution()[0] as u32,
                    img.resolution()[1] as u32,
                    image::ExtendedColorType::Rgba8,
                );
                if let Err(e) = &done {
                    let what = tr(de, "Das Bild ließ sich nicht speichern", "The picture could not be saved");
                    startargs::print(&own_words(&format!("{what}: {}\n{e}", path.display()), de), true);
                }
                state.store(if done.is_ok() { 1 } else { 2 }, Ordering::SeqCst);
            });
        }
        match self.shot_state.load(Ordering::SeqCst) {
            1 => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            2 => std::process::exit(1),
            _ => {}
        }
        ctx.request_repaint();
    }

    fn menu(&mut self, ui: &mut egui::Ui) {
        let bounds = ui.max_rect();
        let scale = ui.ctx().pixels_per_point() as f64;
        egui::MenuBar::new().ui(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            // look: as wide as the menu bar of Windows
            ui.spacing_mut().button_padding.x = 6.5;
            ui.ctx().accesskit_node_builder(ui.unique_id(), |n| {
                n.set_role(egui::Role::MenuBar);
                n.set_label("Application");
                n.set_bounds(egui::accesskit::Rect {
                    x0: bounds.left() as f64 * scale,
                    x1: bounds.right() as f64 * scale,
                    y0: bounds.top() as f64 * scale,
                    y1: bounds.bottom() as f64 * scale,
                });
            });
            let as_item = |ui: &egui::Ui, resp: egui::Response| {
                ui.ctx().accesskit_node_builder(resp.id, |n| n.set_role(egui::Role::MenuItem))
            };
            // a menu file of the user's own takes the place of the built-in menu
            if let Some(own) = self.x.own_menu.clone() {
                let mut run = None;
                let lists = [favs::menu(&self.starts, None), favs::menu(&self.hot, None)];
                self.x.menu = usermenu::menu_bar(ui, &own, &lists, self.de, &mut run);
                if let Some(line) = run {
                    self.menu_run(&line);
                }
                return;
            }
            for (i, (de, en, items)) in MENUS.iter().enumerate() {
                let title = tr(self.de, de, en);
                if i + 1 == MENUS.len() {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let resp = look::menu_button(ui, title, |ui| self.menu_items(ui, items)).response;
                        as_item(ui, resp);
                        self.update_button(ui);
                    });
                } else {
                    let resp = look::menu_button(ui, title, |ui| self.menu_items(ui, items)).response;
                    if i == 0 {
                        self.x.menu = Some(resp.id);
                    }
                    as_item(ui, resp);
                }
            }
        });
    }

    fn menu_items(&mut self, ui: &mut egui::Ui, items: &[Item]) {
        // the start menu lists the person's own entries first
        if items.iter().any(|it| it.3 == Some(Cmd::EditStart)) && !self.starts.is_empty() {
            let mut run = None;
            usermenu::menu_rows(ui, &favs::menu(&self.starts, None), &Default::default(), &mut run);
            self.todo.extend(run.and_then(|n| n.parse().ok()).map(Cmd::Start));
            ui.separator();
        }
        for (de, en, key, cmd) in items {
            if *de == "-" {
                ui.separator();
                continue;
            }
            self.menu_item(ui, (de, en), key, *cmd);
        }
    }

    /// One entry of a menu: its text with the shortcut, its picture cell, and the command it gives when clicked.
    fn menu_item(&mut self, ui: &mut egui::Ui, (de, en): (&&str, &&str), key: &str, cmd: Option<Cmd>) {
        let checked = cmd.is_some_and(|c| self.checked(c));
        // with pictures in the menu a ticked entry can show as a pressed cell instead of a tick
        let m = &self.opts.m;
        let (pics, size, frame, cells) = (m.menu_icons, m.menu_size, m.menu_3d, m.menu_icons && m.menu_marks);
        let label = format!("{}{}", if checked && !cells { "✔ " } else { "" }, tr(self.de, de, en));
        let key = if self.de {
            key.to_string()
        } else {
            key.replace("Strg", "Ctrl").replace("Umschalt", "Shift").replace("Pfeil links", "Left")
        };
        let spot = egui::IdSalt::new("pic");
        let button = if pics {
            egui::Button::new((egui::Atom::custom(spot, vec2(size, size)), label))
        } else {
            egui::Button::new(label)
        };
        let r = ui.add_enabled_ui(cmd.is_some(), |ui| button.shortcut_text(key).atom_ui(ui)).inner;
        if let Some(b) = r.rect(spot) {
            let pic = cmd.and_then(icons::pic_of);
            let flags = (checked, cells, frame, r.response.hovered());
            paint_menu_cell(ui.painter(), b, flags, pic, size);
        }
        if r.response.clicked() {
            self.todo.extend(cmd);
            ui.close();
        }
    }

    fn layout(&mut self, ui: &mut egui::Ui) {
        let full = ui.max_rect();
        let p = ui.painter().clone();
        let (l, r, t) = (full.left(), full.right(), full.top());
        p.rect_filled(full, 0.0, more::pal().chrome);
        self.menu_band(ui, &p, full);

        let (show_bar, show_cmd, show_fkeys) = (self.opts.show_bar, self.opts.show_cmd, self.opts.show_fkeys);
        if show_bar {
            self.tool_bar(ui, &p, (l, r, t));
        }

        let tall = self.opts.m.tall;
        let mut top = t + 20.0 + tall + if show_bar { self.bar_h() } else { 0.0 };
        // one row of drive buttons, for the active panel
        if self.opts.drive_bar == 1 {
            self.active_drives(ui, &p, Rect::from_min_max(pos2(l, top), pos2(r, top + 24.0 + tall)));
            top += 24.0 + tall;
        }
        // The narrow divider precedes the optional vertical button strip.
        let gap = 3.0 + if self.opts.side_bar { self.side_w() } else { 0.0 };
        let line = |on: bool, h: f32| if on { h + tall } else { 0.0 };
        let bottom = full.bottom() - line(show_cmd, 27.0) - line(show_fkeys, 24.0);
        let strip = self.panes(ui, Rect::from_min_max(pos2(l, top), pos2(r, bottom)), gap);
        if self.opts.side_bar {
            self.bar_draw(ui, 1, pos2(strip + 3.0, top));
        }
        if show_cmd {
            self.cmd_bar(ui, bottom);
        }
        if show_fkeys {
            self.fkey_bar(ui);
        }
    }

    /// The menu line on top of the window; the themed background gives it the paper colour and an edge.
    fn menu_band(&mut self, ui: &mut egui::Ui, p: &egui::Painter, full: Rect) {
        let menu = Rect::from_min_max(full.min, pos2(full.right(), full.top() + 19.0 + self.opts.m.tall));
        // without the themed background the menu sits on the window's grey
        if self.opts.m.themed {
            p.rect_filled(menu, 0.0, more::pal().paper);
            p.hline(full.left()..=full.right(), menu.bottom() + 0.5, Stroke::new(1.0, more::pal().edge));
        }
        ui.scope_builder(UiBuilder::new().max_rect(menu), |ui| self.menu(ui));
    }

    /// The first bar of buttons under the menu, on the themed band when the settings want it.
    fn tool_bar(&mut self, ui: &mut egui::Ui, p: &egui::Painter, (l, r, t): (f32, f32, f32)) {
        let t = t + self.opts.m.tall;
        if self.opts.m.themed {
            let edge = t + 19.0 + self.bar_h();
            p.rect_filled(Rect::from_min_max(pos2(l, t + 20.0), pos2(r, edge)), 0.0, more::pal().paper);
            p.hline(l..=r, edge - 0.5, Stroke::new(1.0, more::pal().edge));
        }
        self.bar_draw(ui, 0, pos2(l, t + 19.0));
    }

    /// The drive buttons of the active panel, in one row (drive_bar = 1).
    fn active_drives(&mut self, ui: &mut egui::Ui, p: &egui::Painter, band: Rect) {
        let pan = &self.panels[self.active];
        let cur = if pan.remote.is_some() { "ftp".to_string() } else { current_drive(&pan.dir, &self.drives) };
        if let Some(d) = views::drive_buttons(ui, p, 2, band, &self.drives, &cur, &self.opts) {
            self.drive_to = Some((self.active, d));
        }
        if !self.opts.drive_list {
            views::nav_buttons(ui, p, 2, band, &mut self.todo);
        }
    }

    fn cmd_bar(&mut self, ui: &mut egui::Ui, bottom: f32) {
        let full = ui.max_rect();
        let p = ui.painter().clone();
        let (l, r, w) = (full.left(), full.right(), full.width());
        let cmd = Rect::from_min_max(
            pos2(l + (w / 3.0).round() + 2.0, bottom + 3.0),
            pos2(r - 1.0, bottom + 26.0 + self.opts.m.tall),
        );
        let prompt = self.panels[self.active].shown() + ">";
        let room = Rect::from_min_max(pos2(l + 1.0, cmd.top()), pos2(cmd.left() - 3.0, cmd.bottom()));
        let resp = ctl(ui, room, "prompt", Sense::hover(), egui::Role::Label, &prompt);
        let shown = path_end(&p, &prompt, room.width());
        p.text(room.right_center(), Align2::RIGHT_CENTER, &shown, more::font(), more::pal().ink);
        if shown != prompt {
            more::Tip::tip(resp, prompt);
        }
        p.rect(cmd, 0.0, more::pal().paper, Stroke::new(1.0, more::pal().edge), StrokeKind::Inside);
        let edit = Rect::from_min_max(cmd.min + vec2(3.0, 2.0), pos2(cmd.right() - 20.0, cmd.bottom() - 2.0));
        // keys of the line that the field does not know by itself
        if ui.memory(|m| m.has_focus(cmd_id())) {
            self.cmd_line_keys(ui);
        }
        let te = ui.put(
            edit,
            egui::TextEdit::singleline(&mut self.cmdline)
                .id(cmd_id())
                .frame(egui::Frame::NONE)
                .margin(egui::Margin::ZERO)
                .lock_focus(self.x.comp.shown) // Tab belongs to the list of names then
                .desired_width(f32::INFINITY),
        );
        self.cmd_leave(ui, &te);
        self.complete(ui, &te, cmd);
        let drop = Rect::from_min_max(pos2(cmd.right() - 19.0, cmd.top() + 1.0), cmd.max - vec2(1.0, 1.0));
        chevron(&p, drop.center());
        let resp =
            ctl(ui, drop, "cmdhist", Sense::click(), egui::Role::Button, tr(self.de, "Liste öffnen", "Open list"));
        self.cmd_hist_menu(&resp);
    }

    /// The command line's own keys: Ctrl+Y clears it, Ctrl+E takes the last command, Ctrl+T cuts the word on the right.
    fn cmd_line_keys(&mut self, ui: &egui::Ui) {
        for k in [Key::ArrowDown, Key::ArrowUp, Key::Tab, Key::Enter] {
            if ui.input(|i| i.modifiers.is_none() && i.key_pressed(k)) && self.comp_key(k) {
                ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, k));
                // typing goes on behind the name
                if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), cmd_id()) {
                    let end = egui::text::CCursor::new(self.cmdline.chars().count());
                    state.cursor.set_char_range(Some(egui::text::CCursorRange::one(end)));
                    state.store(ui.ctx(), cmd_id());
                }
            }
        }
        let hit = |k| ui.input_mut(|i| (i.modifiers.ctrl || i.modifiers.command) && i.consume_key(i.modifiers, k));
        if hit(Key::Y) {
            self.cmdline.clear();
        }
        if hit(Key::E) {
            if let Some(h) = self.cmd_hist.first() {
                self.cmdline.clone_from(h);
            }
        }
        if hit(Key::T) {
            let at = egui::TextEdit::load_state(ui.ctx(), cmd_id()).and_then(|s| s.cursor.char_range());
            self.cmdline = cut_word_right(&self.cmdline, at.map_or(usize::MAX, |r| r.primary.index.into()));
        }
    }

    /// Enter runs the typed command and Escape clears the line, once the line has lost the focus.
    fn cmd_leave(&mut self, ui: &egui::Ui, te: &egui::Response) {
        if te.lost_focus() {
            if ui.input(|i| i.key_pressed(Key::Enter)) {
                self.exec();
            } else if ui.input(|i| i.key_pressed(Key::Escape)) {
                self.cmdline.clear();
            }
        }
    }

    /// The drop-down list of earlier commands; a chosen one goes back into the line.
    fn cmd_hist_menu(&mut self, resp: &egui::Response) {
        let de = self.de;
        egui::Popup::menu(resp).show(|ui| {
            look::menu_rows(ui, Some(resp.rect), |ui| {
                if self.cmd_hist.is_empty() {
                    ui.label(tr(de, "(leer)", "(empty)"));
                }
                for h in self.cmd_hist.iter().take(mech::COMBO_ITEMS) {
                    if ui.button(h.as_str()).clicked() {
                        self.cmdline = h.clone();
                        ui.close(); // also when it was not the mouse that chose
                    }
                }
            })
        });
    }

    fn fkey_bar(&mut self, ui: &mut egui::Ui) {
        let full = ui.max_rect();
        let p = ui.painter().clone();
        let (l, r, w) = (full.left(), full.right(), full.width());
        let de = self.de;
        let seg = (w / FKEYS.len() as f32).floor();
        for (n, (kd, ke, cmd)) in FKEYS.iter().enumerate() {
            let b = Rect::from_min_max(
                pos2(l + n as f32 * seg, full.bottom() - 24.0 - self.opts.m.tall),
                pos2(if n + 1 == FKEYS.len() { r } else { l + (n + 1) as f32 * seg }, full.bottom()),
            );
            let resp = ctl(ui, b, ("fkey", n), Sense::click(), egui::Role::Button, tr(de, kd, ke));
            if resp.hovered() {
                p.rect(b.shrink(1.0), 2.0, more::pal().hot, Stroke::new(1.0, more::pal().hot_edge), StrokeKind::Inside);
            }
            p.text(b.center(), Align2::CENTER_CENTER, tr(de, kd, ke), more::font(), more::pal().ink);
            if self.opts.m.raised {
                more::raise(&p, b);
            }
            if n > 0 {
                p.vline(b.left() - 0.5, (b.top() + 4.0)..=(b.bottom() - 4.0), Stroke::new(1.0, more::pal().edge));
            }
            if resp.clicked() {
                self.todo.push(*cmd);
            }
            if *cmd == Cmd::Delete {
                self.x.f8 = Some(b);
            }
        }
    }

    fn panel(&mut self, ui: &mut egui::Ui, i: usize, r: Rect) {
        let idle = self.idle(ui.ctx());
        let mut o = self.opts.clone();
        let views = self.panels[i].list.clone();
        // the view mode of the side can bring its own background
        if let Some(m) = views.views.modes.get(self.panels[i].x.vmode) {
            let back = m.back.unwrap_or(o.look.back);
            (o.look.back, o.look.back2) = (back, m.back2.or(m.back).unwrap_or(o.look.back2));
        }
        // the bands above the list, top down: drive buttons, drive list, folder tabs, path
        let show_tabs = o.tabs && (self.tabs[i].len() > 1 || o.tab_always);
        let strip = self.tab_strip(ui, i, r, &o, &views, show_tabs);
        let bands = stack_bands(r, &o, show_tabs, strip.rows);
        self.take_focus(ui, i, r, idle, &o, bands.tab);
        let (de, active) = (self.de, self.active == i);
        let quick = self.quick == Some(i);
        if quick {
            self.quick_fill(1 - i);
        }
        let drive = self.drive_of(i);
        let pass = PanelPass {
            i,
            r,
            o,
            idle,
            active,
            de,
            quick,
            hidden: self.hidden,
            black: more::pal().ink,
            p: ui.painter().with_clip_rect(r),
        };
        let mut todo: Vec<Cmd> = Vec::new();
        self.drive_bars(ui, &pass, &bands, &drive, &mut todo);
        let (tab_hit, tab_cmd) = self.tab_row(ui, &pass, &strip, &bands);
        if let Some(b) = bands.path {
            self.path_bar(ui, &pass, b, &mut todo);
        }
        let geo = list_geometry(r, bands.frame_top, &pass.o);
        more::list_font(true);
        let (mut hit, name_rect) = self.list_body(ui, &pass, &geo, &mut todo);
        more::list_font(false);
        if let Some(text) = self.x.watch.hint(i, pass.de).filter(|_| self.panels[i].entries.is_empty()) {
            ui.put(geo.list.shrink(24.0), egui::Label::new(text).wrap());
        }
        // Shift+click marks the rows from the cursor to the clicked row, and does nothing else
        if let Some((row, mark, open)) = hit.as_mut().filter(|_| ui.input(|inp| inp.modifiers.shift)) {
            self.mark_span(i, self.panels[i].cursor, *row);
            (*mark, *open) = (false, false);
        }
        self.x.rows[i] = (self.panels[i].top, views::rows_take());
        self.x.rects[i] = Some(if quick { geo.area } else { geo.list });
        let (right, right_down, at) =
            ui.input(|inp| (inp.pointer.secondary_clicked(), inp.pointer.secondary_down(), inp.pointer.interact_pos()));
        let plain = idle && !quick && self.panels[i].tree.is_none();
        self.list_pick(&pass, hit, geo.list, plain, (right, at), &mut todo);
        self.list_hold(ui, &pass, plain, (right_down, at), &mut todo);
        self.find_box(ui, i, pass.active, geo.list, &mut todo);
        let renamed = self.rename_box(ui, &pass, name_rect);
        self.status_frame(ui, &pass, geo.list, bands.frame_top);

        // a click on this panel's controls that came without the mouse (screen reader) makes it the active one too
        if hit.is_some() || !todo.is_empty() {
            self.active = i;
        }
        self.todo.extend(todo);
        self.settle_tabs(i, pass.o.tab_activate, tab_hit, tab_cmd);
        if let Some(enter) = renamed {
            self.finish_rename(enter);
        }
    }

    /// Applies what the folder tabs were asked: a switch (or a close), and a command from a tab's menu.
    fn settle_tabs(&mut self, i: usize, activate: bool, hit: Option<(usize, bool)>, cmd: Option<(usize, Cmd)>) {
        if let Some((k, close)) = hit {
            if activate || close {
                self.active = i;
            }
            self.tab_switch(i, k);
            if close {
                self.todo.push(Cmd::CloseTab);
            }
        }
        if let Some((k, c)) = cmd {
            self.active = i;
            self.tab_switch(i, k);
            self.todo.push(c);
        }
    }

    /// The rename is left: with Enter the new name is written.
    fn finish_rename(&mut self, enter: bool) {
        let (buf, _) = self.rename.take().unwrap();
        if enter {
            self.do_rename(&buf);
        }
    }

    /// The folder last seen on drive `d`, or its root when the settings say so.
    fn drive_dir(&self, d: &Path) -> PathBuf {
        let last = self.last_dir.get(&drive_name(d)).filter(|l| !self.opts.root_on_drive && fsops::there(l));
        last.map_or_else(|| d.to_path_buf(), Clone::clone)
    }

    /// The panel's folder as the drive it is on, or "ftp" for a server.
    fn drive_of(&self, i: usize) -> String {
        let pan = &self.panels[i];
        if pan.remote.is_some() {
            "ftp".to_string()
        } else {
            current_drive(&pan.dir, &self.drives)
        }
    }

    /// Titles, locks, view-mode looks and places of the folder tabs of one panel.
    fn tab_strip(&self, ui: &egui::Ui, i: usize, r: Rect, o: &Opts, views: &ListOpts, show: bool) -> TabStrip {
        let tabs_n = self.tabs[i].len();
        // an own title wins over the folder; a star marks a locked tab
        let tab_of = |k: usize| {
            if tabs_n == 0 || k == self.tab[i] {
                &self.panels[i]
            } else {
                &self.tabs[i][k]
            }
        };
        let titles: Vec<String> = (0..if show { tabs_n.max(1) } else { 0 }).map(|k| tab_title(tab_of(k), o)).collect();
        let locks: Vec<bool> = (0..titles.len()).map(|k| o.tab_icons && tab_of(k).x.lock != 0).collect();
        // colour and picture a tab's view mode gives it
        let modes: Vec<(Option<Color32>, bool, u8)> = (0..titles.len())
            .map(|k| views.views.modes.get(tab_of(k).x.vmode).map_or((None, false, 0), |m| (m.tab, m.prio, m.icon)))
            .collect();
        let lock_w = if o.m.tab_lock > 0 { 18.0 } else { 12.0 };
        let width = |k: usize| {
            let g = ui.painter().layout_no_wrap(titles[k].clone(), more::font(), more::pal().ink);
            (g.size().x + 14.0).min(160.0)
                + if locks[k] { lock_w } else { 0.0 }
                + if modes[k].2 > 0 { 18.0 } else { 0.0 }
        };
        let widths: Vec<f32> = (0..titles.len()).map(width).collect();
        let (spots, rows) = tab_spots(&widths, o.tab_same, o.tab_rows, r.width());
        TabStrip { titles, locks, modes, spots, rows, lock_w }
    }

    /// Makes the panel the active one when the mouse goes down in it (a tab click may leave the other one active).
    fn take_focus(&mut self, ui: &egui::Ui, i: usize, r: Rect, idle: bool, o: &Opts, tab_band: Option<Rect>) {
        let on_tabs = |q: egui::Pos2| !o.tab_activate && tab_band.is_some_and(|b| b.contains(q));
        let pressed = ui.input(|inp| inp.pointer.any_pressed().then(|| inp.pointer.interact_pos()).flatten());
        if let Some(q) = pressed.filter(|q| idle && r.contains(*q)) {
            // a click into the quick view gives it the keys and leaves the other panel the active one
            self.x.qfocus = self.quick == Some(i) && self.x.rects[i].is_some_and(|b| b.contains(q));
            if self.x.qfocus {
                return;
            }
        }
        if idle
            && self.active != i
            && ui.input(|inp| {
                inp.pointer.any_pressed() && inp.pointer.interact_pos().is_some_and(|q| r.contains(q) && !on_tabs(q))
            })
        {
            self.active = i;
            self.rename = None;
            self.panels[1 - i].find = None;
        }
    }

    /// The drive buttons and the drive box, in that order.
    fn drive_bars(&mut self, ui: &mut egui::Ui, pass: &PanelPass, bands: &Bands, drive: &str, todo: &mut Vec<Cmd>) {
        let i = pass.i;
        // drive buttons; they carry the root and parent buttons when there is no drive list
        if let Some(b) = bands.drive {
            if let Some(d) = views::drive_buttons(ui, &pass.p, i, b, &self.drives, drive, &pass.o) {
                self.drive_to = Some((i, d));
            }
            if bands.list.is_none() {
                views::nav_buttons(ui, &pass.p, i, b, todo);
            }
        }
        if let Some(b) = bands.list {
            self.drive_box(ui, pass, b, drive, todo);
        }
    }

    /// The drive box with its drop-down list, and the root and parent buttons.
    fn drive_box(&mut self, ui: &mut egui::Ui, pass: &PanelPass, b: Rect, drive: &str, todo: &mut Vec<Cmd>) {
        let (i, p, black) = (pass.i, &pass.p, pass.black);
        let caption = drive_caption(drive);
        let width = if cfg!(windows) {
            54.0
        } else {
            (p.layout_no_wrap(caption.clone(), more::font(), black).size().x + 44.0)
                .clamp(54.0, (b.width() * 0.4).max(54.0))
        };
        let combo = Rect::from_min_size(b.min + vec2(1.0, 1.0), vec2(width, b.height() - 2.0));
        p.rect(combo, 0.0, more::pal().paper, Stroke::new(1.0, more::pal().edge), StrokeKind::Inside);
        icon(p, views::drive_icon(combo), 25);
        text(
            &p.with_clip_rect(Rect::from_min_max(combo.min, combo.max - vec2(16.0, 0.0))),
            combo.left() + 23.0,
            combo.center().y - 1.0,
            Align2::LEFT_CENTER,
            &caption,
            black,
        );
        chevron(p, pos2(combo.right() - 10.0, combo.center().y));
        let resp = ctl(ui, combo, ("drive", i), Sense::click(), egui::Role::ComboBox, &format!("[-{drive}-]"));
        let drop = Rect::from_min_max(pos2(combo.right() - 16.0, combo.top() + 1.0), combo.max - vec2(1.0, 1.0));
        let resp = resp
            | ctl(
                ui,
                drop,
                ("drivedrop", i),
                Sense::click(),
                egui::Role::Button,
                tr(self.de, "Liste öffnen", "Open list"),
            );
        self.drive_menu(&resp, i);
        self.drive_readers(ui, combo.left_bottom(), resp.id, i);
        self.free_space(ui, pass, b, combo.right());
        views::nav_buttons(ui, p, i, b, todo);
    }

    /// The drop-down list of the drive box: one entry per drive.
    fn drive_menu(&mut self, resp: &egui::Response, i: usize) {
        egui::Popup::menu(resp).id(egui::Id::unique(("drives", i))).show(|ui| {
            look::menu_rows(ui, Some(resp.rect), |ui| {
                self.drive_rows(ui, i);
                #[cfg(all(unix, not(target_os = "macos")))]
                self.mount_items(ui, i);
            })
        });
    }

    /// Linux: a button for every drive that is not mounted; true = one was chosen.
    #[cfg(all(unix, not(target_os = "macos")))]
    fn mount_buttons(&mut self, ui: &mut egui::Ui, i: usize, free: Vec<disks::Block>) -> bool {
        use more::Tip as _;
        let de = self.de;
        let mut picked = false;
        for b in free {
            let name = if b.label.is_empty() { &b.dev } else { &b.label };
            let size = mech::size_text(b.size, self.opts.size_fmt, &self.opts.fmt);
            let verb = tr(de, "Einbinden", "Mount");
            if ui.button(format!("{verb}: {name}  {size}")).tip(&b.dev).clicked() {
                self.disk_mount(i, b);
                picked = true;
            }
        }
        picked
    }

    /// Linux: a button to eject or disconnect every drive that can be taken away; true = one was chosen.
    #[cfg(all(unix, not(target_os = "macos")))]
    fn unmount_buttons(&mut self, ui: &mut egui::Ui, gone: Vec<PathBuf>) -> bool {
        use more::Tip as _;
        let de = self.de;
        let mut picked = false;
        for d in gone {
            let name = drive_caption(&d.display().to_string());
            let eject = sys::removable(&d) || sys::optical(&d);
            let verb = if eject { tr(de, "Auswerfen", "Eject") } else { tr(de, "Trennen", "Disconnect") };
            if ui.button(format!("{verb}: {name}")).tip(d.display().to_string()).clicked() {
                self.disk_unmount(&d, eject);
                picked = true;
            }
        }
        picked
    }

    /// Linux: below the drives those that are not mounted, and the way out for the ones that can be taken away.
    #[cfg(all(unix, not(target_os = "macos")))]
    fn mount_items(&mut self, ui: &mut egui::Ui, i: usize) {
        let (free, gone) = (disks::unmounted(), self.drives.iter().filter(|d| App::disk_can_go(d)).cloned());
        let gone: Vec<PathBuf> = gone.collect();
        if !free.is_empty() || !gone.is_empty() {
            ui.separator();
        }
        let mut picked = self.mount_buttons(ui, i, free);
        picked |= self.unmount_buttons(ui, gone);
        if picked {
            ui.close();
        }
        // the list is looked up in a thread: what it found shows up while the menu is open
        ui.ctx().request_repaint_after(Duration::from_secs(1));
    }

    /// Screen readers get the drives as the box's options; no size, so the mouse never hits them.
    fn drive_readers(&mut self, ui: &mut egui::Ui, at: egui::Pos2, box_id: egui::Id, i: usize) {
        let none = Rect::from_min_size(at, egui::Vec2::ZERO);
        let options =
            UiBuilder::new().max_rect(none).accessibility_parent(box_id).accessibility_role(egui::Role::ListBox);
        ui.scope_builder(options, |ui| {
            for (n, d) in self.drives.iter().enumerate() {
                let name = format!("[-{}-]", drive_name(d));
                if ctl(ui, none, ("driveopt", i, n), Sense::CLICK, egui::Role::ListBoxOption, &name).clicked() {
                    self.drive_to = Some((i, d.clone()));
                }
            }
        });
    }

    /// The volume name and the free space of the drive, right of the drive box.
    fn free_space(&self, ui: &egui::Ui, pass: &PanelPass, b: Rect, combo_right: f32) {
        let (i, o, p, de, black) = (pass.i, &pass.o, &pass.p, pass.de, pass.black);
        let pan = &self.panels[i];
        let label = if pan.vol.0.is_empty() { tr(de, "_ohne_", "_none_") } else { pan.vol.0.as_str() };
        let k = |bytes: u64| mech::thousands(bytes / 1024, &o.fmt);
        let of = format!("{} k {} {} k", k(pan.vol.1), tr(de, "frei von", "free of"), k(pan.vol.2));
        // estimated: the volume name switch is taken to mean the name in front of the free space
        let free = if o.vol_names { format!("[{label}]  {of}") } else { of.clone() };
        let free_rect = Rect::from_min_max(pos2(combo_right + 1.0, b.top()), pos2(b.right() - 48.0, b.bottom()));
        let resp = ctl(ui, free_rect, ("free", i), Sense::hover(), egui::Role::Label, &free);
        let (x, y) = (free_rect.left() + 2.0, b.center().y - 1.0);
        let fits = |s: &String| p.layout_job(list_text(s, black)).size().x <= free_rect.right() - x;
        if fits(&free) {
            return text(p, x, y, Align2::LEFT_CENTER, &free, black);
        }
        // half a number would be a wrong one: less is said instead
        let word = tr(de, "frei", "free");
        let less =
            [of, format!("{} k {word}", k(pan.vol.1)), format!("{} {word}", mech::size_text(pan.vol.1, 7, &o.fmt))];
        if let Some(s) = less.iter().find(|s| fits(s)) {
            text(p, x, y, Align2::LEFT_CENTER, s, black);
        }
        more::Tip::tip(resp, free);
    }

    /// The folder tabs: a click switches, a double or middle click closes; a tab's menu gives commands.
    fn tab_row(&self, ui: &mut egui::Ui, pass: &PanelPass, strip: &TabStrip, bands: &Bands) -> TabPick {
        let (mut tab_hit, mut tab_cmd) = (None, None);
        let Some(b) = bands.tab else {
            return (tab_hit, tab_cmd);
        };
        let (i, o, p, de) = (pass.i, &pass.o, &pass.p, pass.de);
        let tabs_n = self.tabs[i].len();
        let here = |k: usize| tabs_n == 0 || k == self.tab[i];
        for (k, name) in strip.titles.iter().enumerate() {
            let (x, row, w) = strip.spots[k];
            let t = Rect::from_min_size(pos2(b.left() + x, b.top() + bands.tab_h * row as f32), vec2(w, bands.tab_h));
            let resp = ctl(ui, t, ("tab", i, k), Sense::click(), egui::Role::Tab, name);
            dnd::zone(t, dnd::Zone::Tab(i, k));
            let (own, prio, pic) = strip.modes[k];
            p.rect(
                t,
                0.0,
                tab_fill(own, prio, here(k), resp.hovered()),
                Stroke::new(1.0, more::pal().edge),
                StrokeKind::Inside,
            );
            let lock = tab_pictures(p, t, strip.locks[k], strip.lock_w, o.m.tab_lock, pic);
            text(
                &p.with_clip_rect(t.shrink(2.0)),
                t.left() + 7.0 + lock,
                t.center().y - 1.0,
                Align2::LEFT_CENTER,
                name,
                pass.black,
            );
            let close = (o.tab_dbl && resp.double_clicked()) || resp.middle_clicked();
            if resp.clicked() || close {
                tab_hit = Some((k, close));
            }
            look::context_menu(&resp, |ui| {
                for item in cmds::TAB_MENU {
                    if ui.button(tr(de, item.0, item.1)).clicked() {
                        tab_cmd = Some((k, item.2));
                        ui.close();
                    }
                }
            });
        }
        (tab_hit, tab_cmd)
    }

    /// The path line: the folder as text, breadcrumbs for its parts, and the star and history buttons.
    fn path_bar(&mut self, ui: &mut egui::Ui, pass: &PanelPass, b: Rect, todo: &mut Vec<Cmd>) {
        let (i, o, p) = (pass.i, &pass.o, &pass.p);
        let bar = Rect::from_min_max(
            pos2(b.left() + 1.0, b.top() + 1.0),
            pos2(b.right() - if o.path_buttons { 40.0 } else { 0.0 }, b.bottom()),
        );
        p.rect_filled(bar, 0.0, more::pal().paper);
        p.rect_filled(Rect::from_min_max(bar.min, bar.max - vec2(1.0, 1.0)), 0.0, more::pal().edge);
        let (bar_fill, bar_ink) = more::pal().bar[usize::from(!pass.active)];
        p.rect_filled(bar.shrink(1.0), 0.0, bar_fill);
        triangle(p, pos2(bar.left() + 7.0, bar.center().y), 4.0, bar_ink);
        let pan = &self.panels[i];
        let shown = path_text(pan);
        let crumbs_on = o.crumbs && pan.zip.is_none() && pan.remote.is_none();
        let inner = p.with_clip_rect(bar.shrink(1.0));
        text_cut(p, bar.shrink(1.0), (bar.left() + 14.0, bar.center().y - 1.0), &shown, bar_ink);
        let resp = ctl(ui, bar, ("path", i), Sense::click(), egui::Role::Label, &shown);
        if pan.zip.is_none() && pan.remote.is_none() {
            dnd::path_zones(p, bar, &pan.dir);
        }
        // breadcrumbs: the folder whose name the mouse is on gets a line and opens with a click
        let part = if crumbs_on { self.crumbs(ui, pass, bar, &inner, &resp) } else { None };
        if resp.clicked() {
            match part {
                Some(d) => self.go = Some((i, d)),
                None => todo.push(Cmd::Cd),
            }
        }
        if o.path_buttons {
            self.path_buttons(ui, pass, b, bar, todo);
        }
    }

    /// The breadcrumb under the mouse; the mouse resting on a part opens the list of that folder's folders.
    fn crumbs(
        &mut self,
        ui: &egui::Ui,
        pass: &PanelPass,
        bar: Rect,
        inner: &egui::Painter,
        resp: &egui::Response,
    ) -> Option<PathBuf> {
        let (i, p) = (pass.i, &pass.p);
        let bar_ink = more::pal().bar[usize::from(!pass.active)].1;
        let mut part = None;
        let mut part_x = 0.0;
        if let Some(q) = resp.hover_pos() {
            let x0 = bar.left() + 14.0;
            let mut from = x0;
            let mut chain: Vec<&Path> = self.panels[i].dir.ancestors().collect();
            chain.reverse();
            for a in chain {
                let to = x0 + p.layout_no_wrap(a.display().to_string(), more::font(), pass.black).size().x;
                if q.x >= from && q.x < to {
                    inner.hline(from..=to, bar.bottom() - 2.5, Stroke::new(1.0, bar_ink));
                    (part, part_x) = (Some(a.to_path_buf()), from);
                    break;
                }
                from = to;
            }
        }
        if pass.o.m.crumb_pop && pass.idle {
            let on = part.as_deref().map(|d| (d, pos2(part_x, bar.bottom())));
            if let Some(d) = more::crumb_pop(ui, &mut self.x.crumb, i, on, pass.hidden) {
                self.go = Some((i, d));
            }
        }
        part
    }

    /// The star (hot list) and the history button at the right end of the path line.
    fn path_buttons(&mut self, ui: &mut egui::Ui, pass: &PanelPass, b: Rect, bar: Rect, todo: &mut Vec<Cmd>) {
        let (i, p, black, de) = (pass.i, &pass.p, pass.black, pass.de);
        let star = Rect::from_min_max(pos2(b.right() - 40.0, bar.top()), pos2(b.right() - 21.0, bar.bottom()));
        let resp = ctl(ui, star, ("hot", i), Sense::click(), egui::Role::Button, "*");
        if resp.hovered() {
            p.rect(star, 2.0, more::pal().hot, Stroke::new(1.0, more::pal().hot_edge), StrokeKind::Inside);
        }
        text(p, b.right() - 31.0, bar.center().y + 2.0, Align2::CENTER_CENTER, "*", black);
        if resp.clicked() {
            todo.push(Cmd::Hotlist);
        }
        let hist = Rect::from_min_max(pos2(b.right() - 21.0, bar.top()), pos2(b.right(), bar.bottom()));
        triangle(p, hist.center(), 4.0, black);
        let resp = ctl(ui, hist, ("hist", i), Sense::click(), egui::Role::Button, tr(de, "Verlauf", "History"));
        if resp.clicked() {
            self.x.hist_scroll = true;
        }
        egui::Popup::menu(&resp).show(|ui| {
            look::menu_rows(ui, Some(resp.rect), |ui| {
                let thin = self.set.on("verlauf.verzeichnisverlauf_ausduenne");
                let pan = &self.panels[i];
                let rows = history::hist_rows(&pan.hist, pan.hist_pos, &self.x.often, &self.set, thin);
                if let Some(d) = history::hist_menu(ui, &rows, &self.set, &mut self.x.hist_scroll) {
                    self.go = Some((i, d));
                }
                ui.separator();
                if ui.button(tr(de, "Suchen und aufräumen...", "Search and tidy up...")).clicked() {
                    self.active = i;
                    todo.push(Cmd::X(cmds::X::Go(9)));
                    ui.close();
                }
            })
        });
    }

    /// The list itself, in the view the panel is in; returns the row the mouse chose and where the cursor's name is written.
    fn list_body(
        &mut self,
        ui: &mut egui::Ui,
        pass: &PanelPass,
        geo: &ListGeo,
        todo: &mut Vec<Cmd>,
    ) -> (Option<(usize, bool, bool)>, Option<Rect>) {
        let i = pass.i;
        if pass.quick {
            self.quick_show(ui, i, geo.area, pass.idle);
            return (None, None);
        }
        if self.panels[i].tree.is_some() {
            self.tree_list(ui, pass, geo.area);
            return (None, None);
        }
        let cx = views::ListCx {
            ui,
            painter: &pass.p,
            i,
            head: geo.head,
            list: geo.list,
            active: pass.active,
            de: pass.de,
            idle: pass.idle,
            opts: &pass.o,
        };
        let pan = &mut self.panels[i];
        if pan.mode == 4 && pan.x.cols < pan.list.views.sets.len() {
            modes::cols_list(&cx, pan, todo)
        } else if !matches!(pan.mode, 0 | 4) {
            views::alt_list(&cx, pan, &mut self.pics, todo)
        } else {
            Self::full_list(&cx, pan, todo)
        }
    }

    /// The folder tree in place of the list: its cursor and folds, and the other panel following the folder.
    fn tree_list(&mut self, ui: &mut egui::Ui, pass: &PanelPass, area: Rect) {
        let (i, o) = (pass.i, &pass.o);
        let pan = &mut self.panels[i];
        let Some(tree) = &mut pan.tree else {
            return;
        };
        let before = tree.rows.get(tree.cur).map(|row| row.0.clone());
        let (click, toggle) = views::tree_ui(
            ui,
            &pass.p,
            ("tree", i),
            area,
            tree,
            views::TreeCx { active: pass.active, wheel_on: pass.idle, rh: o.m.row },
        );
        if let Some(n) = click {
            tree.cur = n;
        }
        if let Some(n) = toggle {
            tree.toggle(n, pass.hidden);
        }
        if click.is_some() || toggle.is_some() {
            self.active = i;
        }
        // the other panel follows the tree's cursor, or waits for Enter when the settings say so
        let now = tree.rows.get(tree.cur).map(|row| row.0.clone());
        if let Some(d) = now.filter(|d| Some(d) != before.as_ref()) {
            pan.dir = d.clone();
            if !o.tree_enter || click.is_some() {
                self.go = Some((1 - i, d));
            }
        }
    }

    /// A row the mouse picked: the cursor moves there, the row is marked or opened; a right button that does not mark opens a menu.
    fn list_pick(
        &mut self,
        pass: &PanelPass,
        hit: Option<(usize, bool, bool)>,
        list: Rect,
        plain: bool,
        mouse: (bool, Option<egui::Pos2>),
        todo: &mut Vec<Cmd>,
    ) {
        let (i, o) = (pass.i, &pass.o);
        let (right, at) = mouse;
        if let Some((row, mark, open)) = hit {
            let pan = &mut self.panels[i];
            pan.cursor = row;
            pan.find = None;
            if mark && pan.entries[row].name != ".." {
                pan.entries[row].selected ^= true;
            }
            if open {
                todo.push(Cmd::Open);
            }
            // a right button that does not mark opens the menu of the file
            if right && !o.rmb {
                todo.push(Cmd::X(cmds::X::Context(1)));
            }
        } else if right && !o.rmb && plain && at.is_some_and(|at| list.contains(at)) {
            // beside the files: the menu of the folder
            todo.push(Cmd::X(cmds::X::Context(2)));
        }
    }

    /// A right button held still on a file for a while marks it and opens its menu (when the settings say the button marks).
    fn list_hold(
        &mut self,
        ui: &mut egui::Ui,
        pass: &PanelPass,
        plain: bool,
        mouse: (bool, Option<egui::Pos2>),
        todo: &mut Vec<Cmd>,
    ) {
        let i = pass.i;
        let (right_down, at) = mouse;
        if !right_down {
            self.x.menu_held = false;
            return;
        }
        if !(pass.o.rmb && plain && !self.x.menu_held) {
            return;
        }
        ui.ctx().request_repaint();
        let long = ui.input(|inp| {
            !inp.pointer.is_decidedly_dragging()
                && inp.pointer.press_start_time().is_some_and(|t| inp.time - t >= menus::MENU_HOLD)
        });
        let top = self.panels[i].top;
        let row = at
            .and_then(|at| self.x.rows[i].1.iter().position(|r| r.0.contains(at)))
            .map(|k| top + k)
            .filter(|n| *n < self.panels[i].entries.len());
        if let (true, Some(row)) = (long, row) {
            self.x.menu_held = true;
            self.panels[i].cursor = row;
            todo.push(Cmd::X(cmds::X::Context(1)));
        }
    }

    /// The in-place rename of the cursor's name; returns Some(Enter pressed) once the name is left.
    fn rename_box(&mut self, ui: &mut egui::Ui, pass: &PanelPass, name_rect: Option<Rect>) -> Option<bool> {
        let (i, o) = (pass.i, &pass.o);
        let mut renamed = None;
        if pass.active && name_rect.is_none() {
            self.rename = None; // this view has no name to write into
        }
        if pass.active {
            if let (Some((buf, fresh)), Some(rr)) = (&mut self.rename, name_rect) {
                let te = ui.put(
                    rr,
                    egui::TextEdit::singleline(buf)
                        .id(egui::Id::unique("rename"))
                        // look: a name is changed in its row
                        .margin(egui::Margin::symmetric(2, 1))
                        .desired_width(f32::INFINITY),
                );
                if *fresh {
                    te.request_focus();
                    // the whole name is marked, or a file's name without its extension when the settings say so
                    let whole = !o.rename_no_ext || self.panels[i].cur().is_some_and(|e| e.is_dir);
                    let name = if whole { buf.as_str() } else { mech::split_name(buf).0 };
                    preselect(ui.ctx(), te.id, name.chars().count());
                    *fresh = false;
                } else if te.lost_focus() {
                    renamed = Some(ui.input(|inp| inp.key_pressed(Key::Enter)));
                }
            }
        }
        renamed
    }

    /// The status line under the list (when the settings show it) and the frame around the panel.
    fn status_frame(&self, ui: &egui::Ui, pass: &PanelPass, list: Rect, frame_top: f32) {
        let (i, o, p, r, black) = (pass.i, &pass.o, &pass.p, pass.r, pass.black);
        if o.status {
            let pan = &self.panels[i];
            let mut foot = mech::footer(&pan.entries, pass.de, o.size_foot, &o.fmt, o.count_dirs, pan.x.totals);
            if pan.branch && pan.x.part {
                foot = format!("{} – {foot}", tr(pass.de, "Liste unvollständig", "List incomplete"));
            }
            ctl(
                ui,
                Rect::from_min_max(pos2(list.left(), list.bottom()), pos2(list.right(), r.bottom() - 2.0)),
                ("foot", i),
                Sense::hover(),
                egui::Role::Label,
                &foot,
            );
            text(p, r.left() + 4.0, r.bottom() - 12.0 - (o.m.fat / 2.0).floor(), Align2::LEFT_CENTER, &foot, black);
        }
        p.rect_stroke(
            Rect::from_min_max(pos2(r.left() + 1.0, frame_top), pos2(r.right(), r.bottom())),
            0.0,
            Stroke::new(1.0, more::pal().edge),
            StrokeKind::Inside,
        );
    }

    /// The full list with its column header: name, extension, size, date, attributes.
    /// Returns the row the mouse chose (row, mark it, open it) and where the cursor's name is written.
    fn full_list(
        cx: &views::ListCx,
        pan: &mut Panel,
        todo: &mut Vec<Cmd>,
    ) -> (Option<(usize, bool, bool)>, Option<Rect>) {
        let (list, opts, i) = (cx.list, cx.opts, cx.i);
        let rh = opts.m.row;
        let rows = (list.height() / rh).floor().max(1.0) as usize;
        let len = pan.entries.len();
        pan.rows = rows;
        pan.top = pan.top.min(len.saturating_sub(rows));
        let cr = list.right() - if len > rows { 17.0 } else { 0.0 };
        // a longer date pushes the columns before it to the left
        let st = more::stops(opts, list.left(), cr);
        let name_x = list.left() + opts.m.name_dx;
        let g = FullGeo {
            list,
            cr,
            rh,
            y0: list.top(),
            ext_x: st.ext,
            size_x: st.size,
            date_x: st.date,
            attr_x: st.attr,
            size_end: st.size_end,
            name_x,
            name_clip: Rect::from_min_max(pos2(name_x - 1.0, list.top()), pos2(st.ext - 4.0, list.bottom())),
            place: more::place(pan),
            font: more::font(),
        };

        if let Some(head) = cx.head {
            full_header(cx, pan, head, &g, todo);
        }

        // rows
        cx.painter.rect_filled(list, 0.0, opts.look.back);
        cx.painter.hline(list.x_range(), list.bottom() + 0.5, Stroke::new(1.0, more::pal().soft));
        ctl(
            cx.ui,
            list,
            ("list", i),
            Sense::hover(),
            egui::Role::ListBox,
            if i == 0 { tr(cx.de, "LINKS ", "LEFT ") } else { tr(cx.de, "RECHTS ", "RIGHT ") },
        );
        // mouse: left click moves the cursor, right click marks (UseRightButton = 1), double click opens
        let mut hit = None;
        for (n, e) in pan.entries.iter().enumerate().skip(pan.top).take(rows) {
            let y = g.y0 + (n - pan.top) as f32 * rh;
            if let Some((mark, open)) = full_row(cx, pan, &g, n, e, y) {
                hit = Some((n, mark, open));
            }
        }

        // about 3 rows per wheel notch
        let n = views::wheel(cx.ui, cx.idle, list, &mut pan.scroll, rh);
        pan.top = (pan.top as isize + n).clamp(0, len.saturating_sub(rows) as isize) as usize;
        if len > rows {
            let track = Rect::from_min_max(pos2(cr, list.top()), list.max);
            views::scrollbar(
                cx.ui,
                cx.painter,
                track,
                ("scroll", i),
                &mut pan.top,
                views::Extent { total: len, vis: rows, horizontal: false },
            );
        }
        let y = g.y0 + pan.cursor.saturating_sub(pan.top) as f32 * rh;
        let name = Rect::from_min_max(pos2(name_x, y - 2.0), pos2(g.size_x.max(list.left() + 120.0), y + rh + 2.0));
        (hit, Some(name))
    }

    fn dialogs(&mut self, ctx: &egui::Context) {
        if self.job.is_some() {
            self.job_window(ctx);
            return;
        }
        if self.busy_ui(ctx) {
            return;
        }
        self.pop_back_window();
        let mut dlg = std::mem::replace(&mut self.dlg, Dlg::None);
        // the question whether to quit stands before all others
        let enter = self.x.had_dlg && !self.x.quit && dialogs::enter(ctx);
        let mut keep = true;
        match &mut dlg {
            Dlg::None => {}
            Dlg::Input { ask, title, label, text, fresh } => {
                keep = self.input_window(ctx, *ask, (title.as_str(), label.as_str()), text, fresh, enter);
            }
            Dlg::Info { title, text } => keep = self.info_window(ctx, title, text, enter),
            Dlg::View(v) => keep &= self.viewer_ui(ctx, v),
            Dlg::Tool(t) => {
                keep = t.show(self, ctx, enter);
                // the tool opened a window of the program: it waits behind that one
                if keep && !matches!(self.dlg, Dlg::None) {
                    self.x.back.push(dlg);
                    return;
                }
            }
            other => self.dialogs_more(ctx, other, &mut keep, enter),
        }
        if keep && matches!(self.dlg, Dlg::None) {
            self.dlg = dlg;
        } else if keep && matches!(dlg, Dlg::Bar(_) | Dlg::Options(_)) {
            // a command chooser opened from the bar editor or the settings waits behind them
            self.x.back.push(dlg);
        }
    }

    /// The window of a running job: its progress, the question it asks, and what can be done with it.
    fn job_window(&mut self, ctx: &egui::Context) {
        let de = self.de;
        // what comes after this job needs its end here: packing in several runs, the window that compares folders
        let bound = self.x.then.is_some() || !self.x.packq.is_empty();
        let limit = copydlg::limit(&self.set);
        let (mut now, mut act) = (limit, None);
        let queue = !self.bg.is_empty();
        let Some(job) = &mut self.job else {
            return;
        };
        let free = (!bound || self.x.free) && job.sync.is_none();
        more::modal(ctx, "job").show(ctx, |ui| {
            ui.set_width(640.0);
            more::head(ui, job.title.as_str());
            ui.add(egui::Label::new(job.current.as_str()).truncate());
            ui.add(egui::ProgressBar::new(job.progress()).show_percentage().corner_radius(3.0));
            if let Some(s) = work::job_scope(de, job) {
                ui.label(s);
            }
            overask::show(ui, de, job, &self.opts.th, &self.opts.fmt);
            ui.separator();
            // ids of their own: lines that come and go above must not take a click away from these
            ui.scope_builder(egui::UiBuilder::new().scope_id(egui::Id::unique("job.controls")), |ui| {
                copydlg::speed_row(ui, de, &mut now);
                more::buttons(ui, |ui| act = job_buttons(ui, de, job, free, queue));
            });
        });
        copydlg::set_limit(self, limit, now);
        match act {
            Some(JobAct::Cancel) => self.job_cancel(),
            Some(act) => {
                self.land = None;
                self.go_behind(act == JobAct::Beside, self.bg.len());
            }
            None => {}
        }
    }

    /// Gives up the job in front. What it has done stays done; what went wrong until then is told.
    fn job_cancel(&mut self) {
        let (errors, denied) = self.job.take().map(|j| (j.errors, j.denied)).unwrap_or_default();
        self.land = None;
        self.x.then = None;
        self.x.arc_gone = None;
        self.x.packq.clear();
        self.reload();
        if !errors.is_empty() {
            self.show_job_errors(&errors, denied);
        }
    }

    /// A window that was opened from another one gives that one back when it closes.
    fn pop_back_window(&mut self) {
        if matches!(self.dlg, Dlg::None) {
            // the window that was opened from another one is closed: that one is back
            if let Some(d) = self.x.back.pop() {
                self.dlg = d;
            }
        }
    }

    /// The input line of a dialog (rename, a name, a target). Enter or OK takes the text; Queue puts a copy in the background.
    fn input_window(
        &mut self,
        ctx: &egui::Context,
        ask: Ask,
        (title, label): (&str, &str),
        text: &mut String,
        fresh: &mut bool,
        enter: bool,
    ) -> bool {
        let de = self.de;
        let cancel_text = tr(de, "Abbrechen", "Cancel");
        let mut keep = true;
        let mut ok = false;
        let r = more::modal(ctx, "input").show(ctx, |ui| {
            ui.set_width(460.0);
            more::title(ui, title);
            ui.label(label);
            let te = ui.add(egui::TextEdit::singleline(text).desired_width(f32::INFINITY));
            if *fresh {
                te.request_focus();
                preselect(ui.ctx(), te.id, text.chars().count());
                *fresh = false;
            }
            ok = te.lost_focus() && enter;
            more::buttons(ui, |ui| {
                ok |= more::push(ui, "OK");
                // the copy runs in the background, the panels stay free
                if matches!(ask, Ask::Copy) && ui.button(tr(de, "Warteschlange", "Queue")).clicked() {
                    self.queue = true;
                    ok = true;
                }
                keep &= !more::push(ui, cancel_text);
            });
        });
        keep &= !r.should_close();
        if ok {
            keep = false;
            self.input_done(ask, text.clone());
        }
        keep
    }

    /// The information window with its OK button; Enter or Escape closes it too.
    fn info_window(&mut self, ctx: &egui::Context, title: &str, text: &str, enter: bool) -> bool {
        let mut keep = true;
        let r = more::modal(ctx, "info").show(ctx, |ui| {
            ui.set_max_width(if [KEYS_DE, KEYS_EN].contains(&text) { 700.0 } else { 560.0 });
            more::title(ui, title);
            egui::ScrollArea::vertical().max_height(420.0).show(ui, |ui| {
                if [KEYS_DE, KEYS_EN].contains(&text) {
                    menus::keys_table(ui, text);
                } else {
                    ui.label(text);
                }
            });
            more::buttons(ui, |ui| keep &= !more::push(ui, "OK"));
        });
        keep && !r.should_close() && !enter
    }
}

/// What a panel's pass over the frame reads once at its start.
struct PanelPass {
    i: usize,
    r: Rect,
    o: Opts,
    idle: bool,
    active: bool,
    de: bool,
    quick: bool,
    hidden: bool,
    black: Color32,
    p: egui::Painter,
}

/// The bands above the list and the list's top edge.
struct Bands {
    drive: Option<Rect>,
    list: Option<Rect>,
    tab: Option<Rect>,
    path: Option<Rect>,
    frame_top: f32,
    tab_h: f32,
}

/// What the folder tabs of a panel were asked: (tab, closes it) and (tab, command from its menu).
type TabPick = (Option<(usize, bool)>, Option<(usize, Cmd)>);

/// The folder tabs of one panel: titles, locks, view-mode looks and where each sits.
struct TabStrip {
    titles: Vec<String>,
    locks: Vec<bool>,
    modes: Vec<(Option<Color32>, bool, u8)>,
    /// offset from the left, row, width
    spots: Vec<(f32, usize, f32)>,
    rows: usize,
    lock_w: f32,
}

/// Where the list, its column header and the area they share sit.
struct ListGeo {
    list: Rect,
    area: Rect,
    head: Option<Rect>,
}

/// Stacks the bands above the list, top down: drive buttons, drive list, folder tabs, path.
fn stack_bands(r: Rect, o: &Opts, show_tabs: bool, tab_rows: usize) -> Bands {
    let mut y = r.top();
    let mut band = |on: bool, h: f32| {
        on.then(|| {
            y += h;
            Rect::from_min_max(pos2(r.left(), y - h), pos2(r.right(), y))
        })
    };
    let drive = band(o.drive_bar == 2, 24.0 + o.m.tall);
    let list = band(o.drive_list, 24.0 + o.m.tall);
    // a bigger font makes the bands with text higher
    let tab_h = 20.0 + o.m.fat;
    let tab = band(show_tabs, tab_h * tab_rows as f32);
    let path = band(o.path, 19.0 + o.m.fat);
    Bands { drive, list, tab, path, frame_top: y, tab_h }
}

/// The list's geometry inside the panel frame; `area` includes the band of the column header.
fn list_geometry(r: Rect, frame_top: f32, o: &Opts) -> ListGeo {
    let fat = o.m.fat;
    let list = Rect::from_min_max(
        pos2(r.left() + 2.0, frame_top + if o.header { 20.0 + fat } else { 0.0 }),
        pos2(r.right() - 1.0, r.bottom() - if o.status { 21.0 + fat } else { 1.0 }),
    );
    let area = Rect::from_min_max(pos2(list.left(), frame_top), list.max);
    let head = o.header.then(|| Rect::from_min_max(area.min, pos2(list.right(), list.top())));
    ListGeo { list, area, head }
}

/// A tab's fill. The open tab stays white unless the view mode's colour has priority.
fn tab_fill(own: Option<Color32>, prio: bool, open: bool, hovered: bool) -> Color32 {
    if open {
        own.filter(|_| prio).unwrap_or(more::pal().paper)
    } else if hovered {
        more::pal().hot
    } else {
        own.unwrap_or(more::pal().chrome)
    }
}

/// A tab's view-mode picture and padlock; returns how far the title moves right because of them.
fn tab_pictures(p: &egui::Painter, t: Rect, locked: bool, lock_w: f32, tab_lock: u8, pic: u8) -> f32 {
    let mut lock = if locked { lock_w } else { 0.0 };
    if pic > 0 {
        icon(p, Rect::from_min_size(pos2(t.left() + 3.0 + lock, t.top() + 2.0), vec2(16.0, 16.0)), pic - 1);
        lock += 18.0;
    }
    if locked && tab_lock > 0 {
        icon(p, Rect::from_min_size(pos2(t.left() + 2.0, t.top() + 2.0), vec2(16.0, 16.0)), tab_lock - 1);
    } else if locked {
        // a small padlock
        let c = pos2(t.left() + 9.0, t.center().y);
        p.circle_stroke(c - vec2(0.0, 2.0), 3.0, Stroke::new(1.2, rgb(110, 110, 110)));
        p.rect_filled(Rect::from_min_size(c - vec2(4.0, 1.0), vec2(8.0, 6.0)), 1.0, rgb(214, 150, 30));
    }
    lock
}

/// Columns and row metrics of the full list.
struct FullGeo {
    list: Rect,
    /// where the rows end on the right (a scroll bar, if any, is beyond)
    cr: f32,
    rh: f32,
    y0: f32,
    ext_x: f32,
    size_x: f32,
    date_x: f32,
    attr_x: f32,
    size_end: f32,
    name_x: f32,
    name_clip: Rect,
    place: u8,
    font: egui::FontId,
}

/// The column header with its sort arrows; a click on a title sorts by that column.
fn full_header(cx: &views::ListCx, pan: &Panel, head: Rect, g: &FullGeo, todo: &mut Vec<Cmd>) {
    let p = cx.painter;
    p.rect_filled(head, 0.0, more::pal().paper);
    let cols = [
        (0u8, head.left(), g.ext_x, "Name", "Name"),
        (1, g.ext_x, g.size_x, "Erw.", "Ext"),
        (2, g.size_x, g.date_x, "Größe", "Size"),
        (3, g.date_x, g.attr_x, "Datum", "Date"),
        (9, g.attr_x, head.right(), "Attr.", "Attr"),
    ];
    for col in cols {
        header_cell(cx, pan, head, col, todo);
    }
    for (col, x) in [(1, g.ext_x), (3, g.date_x), (9, g.attr_x)] {
        // the attributes stay at the right edge when the columns follow the window's width
        if col != 9 || !cx.opts.m.stops_fit {
            modes::edge((cx.ui, cx.i, cx.de), head, x, (col, more::TAB_UNIT), todo);
        }
    }
    p.hline(head.x_range(), head.bottom() - 0.5, Stroke::new(1.0, more::pal().edge));
}

/// One title of the column header: (column mode, left, right, German title, English title).
type HeaderCol<'a> = (u8, f32, f32, &'a str, &'a str);

/// One title of the column header: its highlight, its sort arrow, and the sort when it is clicked.
fn header_cell(cx: &views::ListCx, pan: &Panel, head: Rect, (mode, x0, x1, hd, he): HeaderCol, todo: &mut Vec<Cmd>) {
    let (p, opts) = (cx.painter, cx.opts);
    let b = Rect::from_min_max(pos2(x0, head.top()), pos2(x1, head.bottom() - 1.0));
    let resp = ctl(cx.ui, b, ("col", cx.i, mode), Sense::click(), egui::Role::ColumnHeader, tr(cx.de, hd, he));
    let sorted = pan.sort.0 == mode;
    if sorted || (resp.hovered() && mode != 9) {
        p.rect_filled(b, 0.0, if sorted { more::pal().sorted } else { more::pal().hot });
    }
    p.vline(x1.floor() - 0.5, (head.top() + 1.0)..=(head.bottom() - 2.0), Stroke::new(1.0, more::pal().soft));
    if opts.m.raised {
        more::raise(p, b);
    }
    let tx = x0 + 2.0 + modes::sort_mark(p, b.min, pan, mode);
    text(
        &p.with_clip_rect(b),
        tx,
        head.top() + 10.0 + (opts.m.fat / 2.0).floor(),
        Align2::LEFT_CENTER,
        tr(cx.de, hd, he),
        more::pal().ink,
    );
    if mode != 9 {
        modes::sort_clicks(cx.ui, &resp, cx.de, mode, pan, todo);
    }
}

/// One row of the full list: picture, name, size, date and attributes. Returns (mark, open) when the mouse chose it.
fn full_row(cx: &views::ListCx, pan: &Panel, g: &FullGeo, n: usize, e: &Entry, y: f32) -> Option<(bool, bool)> {
    let (p, opts) = (cx.painter, cx.opts);
    let look = &opts.look;
    let rh = g.rh;
    let row = Rect::from_min_max(pos2(g.list.left(), y), pos2(g.cr, y + rh));
    let resp = ctl(cx.ui, row, ("row", cx.i, n), Sense::click(), egui::Role::ListBoxOption, &e.name);
    let pic = Rect::from_min_size(
        pos2(g.list.left() + 3.0, y + ((rh - opts.m.icon) / 2.0).floor()),
        vec2(opts.m.icon, opts.m.icon),
    );
    let hit = views::clicked(cx.ui, &resp, opts, pic, &e.name);
    let cur = cx.active && n == pan.cursor;
    let (fill, color) = more::row_colors(opts, n, e, cur && look.inv_cursor);
    if fill != look.back {
        p.rect_filled(row, 0.0, fill);
    }
    views::row_icon(p, pic, e, opts, fill, g.place);
    let cy = y + rh / 2.0 - 1.0;
    // the size is drawn over a long name or extension
    let size = match (e.is_dir, e.sized) {
        (true, false) => String::new(),
        _ => mech::size_text(e.size, opts.size_fmt, &opts.fmt),
    };
    let sw = p.layout_no_wrap(size.clone(), g.font.clone(), color).size().x;
    let size_edge = (g.size_end - 4.0 - sw).max(g.ext_x - 3.0);
    let (label, clip) = row_name(g, opts, e, size_edge);
    text_cut(p, clip, (g.name_x, cy), &label, color);
    if resp.hovered() {
        let cut = p.layout_no_wrap(label.clone(), g.font.clone(), color).size().x > clip.right() - g.name_x;
        if let Some(t) = more::tip(e, pan, opts, cut) {
            more::hint(resp, &t);
        }
    }
    if e.is_dir && !e.sized {
        text(p, g.size_x - 2.0, cy, Align2::LEFT_CENTER, "<DIR>", color);
    } else {
        row_ext(p, g, opts, e, (y, cy), size_edge, color);
        text(p, g.size_end, cy, Align2::RIGHT_CENTER, &size, color);
    }
    // a date too long for its column ends there: it must not lie under the attributes
    let date = p.with_clip_rect(Rect::from_min_max(pos2(g.date_x - 2.0, y), pos2(g.attr_x - 1.0, y + rh)));
    text(&date, g.date_x - 1.5, cy, Align2::LEFT_CENTER, &mech::date_text(e.mtime, &e.date, &opts.fmt), color);
    text(p, g.attr_x - 0.5, cy, Align2::LEFT_CENTER, &e.attr, color);
    if cur && !look.inv_cursor {
        p.rect_stroke(row, 0.0, Stroke::new(1.0, look.cursor.unwrap_or(rgb(96, 96, 96))), StrokeKind::Inside);
    }
    hit
}

/// The name of a row and the part of the name column it may fill: folders in brackets, a file's extension
/// on its own (with the settings) or right after the name.
fn row_name(g: &FullGeo, opts: &Opts, e: &Entry, size_edge: f32) -> (String, Rect) {
    let bottom = g.list.bottom();
    // a link says where it leads
    let to = |name: String| if e.link.is_empty() { name } else { format!("{name}  → {}", e.link) };
    if e.is_dir {
        // DirBrackets = 1; a folder name may use the extension column too
        (to(views::dir_label(e.shown(), opts)), Rect::from_min_max(g.name_clip.min, pos2(g.size_x - 2.0, bottom)))
    } else if opts.ext_tab {
        (to(mech::split_name(e.shown()).0.to_string()), g.name_clip)
    } else {
        // the extension follows the name directly
        (to(e.shown().to_string()), Rect::from_min_max(g.name_clip.min, pos2(size_edge, bottom)))
    }
}

/// A file's extension in its own column, when the settings want that.
fn row_ext(
    p: &egui::Painter,
    g: &FullGeo,
    opts: &Opts,
    e: &Entry,
    (y, cy): (f32, f32),
    size_edge: f32,
    color: Color32,
) {
    if !e.is_dir && opts.ext_tab {
        let ext_clip = Rect::from_min_max(pos2(g.ext_x - 3.0, y), pos2(size_edge, y + g.rh));
        text(&p.with_clip_rect(ext_clip), g.ext_x - 3.0, cy, Align2::LEFT_CENTER, mech::split_name(e.shown()).1, color);
    }
}

/// The name of a folder tab: its own title, or the folder; a star marks a locked tab when the settings say so.
fn tab_title(t: &Panel, o: &Opts) -> String {
    let name = if t.x.title.is_empty() { mech::tab_title(&t.dir, o.tab_drive, o.tab_max) } else { t.x.title.clone() };
    if t.x.lock != 0 && o.tab_star {
        format!("*{name}")
    } else {
        name
    }
}

/// Where each tab sits: offset from the left, its row, its width, and how many rows the tabs take. A tab that does
/// not fit goes on a further row when the settings allow several; with the same width setting all tabs get the widest.
fn tab_spots(widths: &[f32], same: bool, rows_ok: bool, panel_w: f32) -> (Vec<(f32, usize, f32)>, usize) {
    let same = same.then(|| widths.iter().copied().fold(0.0, f32::max));
    let mut spots: Vec<(f32, usize, f32)> = Vec::new();
    let (mut x, mut row) = (1.0, 0);
    for &w in widths {
        let w = same.unwrap_or(w);
        if rows_ok && x > 1.0 && x + w > panel_w {
            (x, row) = (1.0, row + 1);
        }
        spots.push((x, row, w));
        x += w - 1.0;
    }
    let rows = spots.last().map_or(1, |s| s.1 + 1);
    (spots, rows)
}

/// The picture cell of a menu entry: a pressed cell or a tick for a ticked entry (flags: checked, cells, frame, hovered),
/// a raised edge under the mouse, and the picture itself.
fn paint_menu_cell(
    p: &egui::Painter,
    b: Rect,
    (checked, cells, frame, hovered): (bool, bool, bool, bool),
    pic: Option<u8>,
    size: f32,
) {
    if checked && cells {
        p.rect(b.expand(1.0), 2.0, more::pal().hot, Stroke::new(1.0, more::pal().hot_edge), StrokeKind::Inside);
        if pic.is_none() {
            let c = b.center();
            let tick = vec![c + vec2(-3.5, 0.0), c + vec2(-1.0, 2.5), c + vec2(3.5, -2.5)];
            p.add(Shape::line(tick, Stroke::new(1.4, more::pal().ink)));
        }
    } else if frame && pic.is_some() && hovered {
        // a raised edge: light above and left, dark below and right
        let e = b.expand(1.0);
        // look: light falls on a raised edge
        p.line_segment([e.left_bottom(), e.left_top()], Stroke::new(1.0, Color32::WHITE));
        // look: light falls on a raised edge
        p.line_segment([e.left_top(), e.right_top()], Stroke::new(1.0, Color32::WHITE));
        p.line_segment([e.right_top(), e.right_bottom()], Stroke::new(1.0, rgb(110, 110, 110)));
        p.line_segment([e.right_bottom(), e.left_bottom()], Stroke::new(1.0, rgb(110, 110, 110)));
    }
    if let Some(ic) = pic {
        icon_at(p, b, ic, size / 16.0);
    }
}

/// The commands that work on what is marked or under the cursor: the row [..] is neither.
fn needs_files(c: Cmd) -> bool {
    matches!(
        c,
        Cmd::Copy
            | Cmd::Move
            | Cmd::Delete
            | Cmd::DeleteHard
            | Cmd::Pack
            | Cmd::Attr
            | Cmd::MultiRename
            | Cmd::SumMake
            | Cmd::CalcSpace
            | Cmd::X(cmds::X::CopySame | cmds::X::PackMove | cmds::X::Shortcut | cmds::X::BranchSel)
    )
}

/// The commands the FTP server in the other panel refuses: only copying (F5) goes there.
fn refused_by_ftp(c: Cmd) -> bool {
    matches!(
        c,
        Cmd::Pack
            | Cmd::Unpack
            | Cmd::Split
            | Cmd::Combine
            | Cmd::Encode
            | Cmd::Decode
            | Cmd::CmpDirs
            | Cmd::CmpHide
            | Cmd::Match
    )
}

/// The list command a typed sign gives while the command line is empty: + - * (with Shift and without) and / on Windows.
fn text_cmd(s: &str, shift: bool) -> Option<Cmd> {
    match s {
        // with Shift: files and folders; files only; both
        "+" if shift => Some(Cmd::X(cmds::X::MarkAsk(true, 3))),
        "-" if shift => Some(Cmd::X(cmds::X::MarkAsk(false, 1))),
        "*" if shift => Some(Cmd::X(cmds::X::MarkAll(2, 3))),
        "+" => Some(Cmd::SelGroup),
        "-" => Some(Cmd::UnselGroup),
        "*" => Some(Cmd::Invert),
        // elsewhere a path starts with it
        "/" if cfg!(windows) => Some(Cmd::SelRestore),
        _ => None,
    }
}

/// The line without the word right of character `at` and the blanks after it.
fn cut_word_right(s: &str, at: usize) -> String {
    let c: Vec<char> = s.chars().collect();
    let at = at.min(c.len());
    let word = c[at..].iter().take_while(|c| **c != ' ').count();
    let blanks = c[at + word..].iter().take_while(|c| **c == ' ').count();
    c[..at].iter().chain(&c[at + word + blanks..]).collect()
}

/// Marks the first `n` characters of a text field, so that typing replaces them.
fn preselect(ctx: &egui::Context, id: egui::Id, n: usize) {
    if let Some(mut state) = egui::TextEdit::load_state(ctx, id) {
        let range = egui::text::CCursorRange::two(egui::text::CCursor::new(0), egui::text::CCursor::new(n));
        state.cursor.set_char_range(Some(range));
        state.store(ctx, id);
    }
}

/// A hand-drawn control: takes the mouse and tells screen readers what it is.
fn ctl(
    ui: &egui::Ui,
    rect: Rect,
    key: impl std::hash::Hash + std::fmt::Debug,
    sense: Sense,
    role: egui::Role,
    label: &str,
) -> egui::Response {
    let resp = ui.interact(rect, ui.scope_id().with(key), sense);
    resp.widget_info(|| egui::WidgetInfo::labeled(role, true, label));
    resp
}

/// List text at the left of `room`, its middle at `y`; what does not fit ends with "…".
fn text_cut(p: &egui::Painter, room: Rect, (x, y): (f32, f32), s: &str, c: Color32) {
    let mut job = list_text(s, c);
    job.wrap = egui::text::TextWrapping::truncate_at_width(room.right() - x);
    let g = p.layout_job(job);
    p.with_clip_rect(room).galley(Align2::LEFT_CENTER.anchor_size(pos2(x, y), g.size()).min, g, c);
}

/// The end of a path that is wider than `room`, behind "…" and from a whole folder name on.
fn path_end(p: &egui::Painter, path: &str, room: f32) -> String {
    let wide = |s: &str| p.layout_no_wrap(s.to_string(), more::font(), Color32::PLACEHOLDER);
    let whole = wide(path);
    let over = whole.size().x - room;
    if over <= 0.0 {
        return path.to_string();
    }
    // the place found is the nearest one between two letters, it can be the one before
    let at = whole.cursor_from_pos(vec2(over + wide("…").size().x, 0.0)).index.0 + 1;
    let end: String = path.chars().skip(at).collect();
    // the last name is shown even when only its end fits
    let name = end.find(['/', '\\']).filter(|n| end[n + 1..].len() > 1).unwrap_or(0);
    format!("…{}", &end[name..])
}

/// List text: the digits sit a little closer together.
fn text(p: &egui::Painter, x: f32, y: f32, a: Align2, s: &str, c: Color32) {
    let g = p.layout_job(list_text(s, c));
    p.galley(a.anchor_size(pos2(x, y), g.size()).min, g, c);
}

fn list_text(s: &str, c: Color32) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    let mut rest = s;
    while !rest.is_empty() {
        let digit = rest.starts_with(|ch: char| ch.is_ascii_digit());
        let n = rest.find(|ch: char| ch.is_ascii_digit() != digit).unwrap_or(rest.len());
        let format = egui::TextFormat {
            font_id: more::font(),
            color: c,
            extra_letter_spacing: if digit { DIGIT_GAP } else { 0.0 },
            ..Default::default()
        };
        job.append(&rest[..n], 0.0, format);
        rest = &rest[n..];
    }
    job
}

fn triangle(p: &egui::Painter, c: Pos2, s: f32, color: Color32) {
    p.add(Shape::convex_polygon(
        vec![c + vec2(-s, -s / 2.0), c + vec2(s, -s / 2.0), c + vec2(0.0, s / 2.0)],
        color,
        Stroke::NONE,
    ));
}

fn chevron(p: &egui::Painter, c: Pos2) {
    p.add(Shape::line(
        vec![c + vec2(-4.0, -2.0), c + vec2(0.0, 2.0), c + vec2(4.0, -2.0)],
        Stroke::new(1.0, more::pal().ink.gamma_multiply(0.75)),
    ));
}

/// Sort arrow in a column header.
fn arrow(p: &egui::Painter, c: Pos2, down: bool) {
    let d = if down { -1.0 } else { 1.0 };
    let k = more::pal().ink;
    p.line_segment([c + vec2(0.0, -4.0), c + vec2(0.0, 4.0)], Stroke::new(1.5, k));
    p.add(Shape::convex_polygon(vec![c + vec2(0.0, -5.0 * d), c + vec2(-3.5, -d), c + vec2(3.5, -d)], k, Stroke::NONE));
}

impl eframe::App for App {
    /// The folders, the order and the cursor as they are now; of several copies only the first one, so that a window
    /// left open for long does not undo what was changed in another.
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        #[cfg(all(unix, not(target_os = "macos")))]
        clip::real::hand_over();
        if self.x.first {
            self.save_conf();
        }
        // its thread reads from the connection of the window, which goes next
        self.x.osdrag = None;
    }

    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        let files = self.x.osdrag.as_ref().map(|s| s.input(ctx, raw)).unwrap_or_default();
        if !files.is_empty() {
            self.dropped(files);
        }
        if raw.viewport_id == egui::ViewportId::ROOT && self.x.typed.after_tab(&mut raw.events) {
            ctx.request_repaint();
        }
    }

    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if self.shot.is_some() && !cfg!(test) {
            // the window sits behind the others; keep drawing anyway
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaintWhileHidden);
            ctx.request_repaint();
            if self.started.elapsed() > Duration::from_secs(40) {
                eprintln!("screenshot was not taken in time");
                std::process::exit(2);
            }
        }
        // While the window is minimized or hidden only this runs, not `ui`: what goes on without being looked at belongs
        // here, and nothing here may draw.
        self.panels.iter_mut().for_each(Panel::own_rows);
        #[cfg(all(unix, not(target_os = "macos")))]
        self.bus_frame(ctx);
        self.work(ctx);
        self.ftp_frame(ctx);
        overask::hold(self, ctx);
        startargs::frame(self, ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.x.typed.before = 0;
        self.look(&ctx);
        self.place_window(&ctx);
        self.screenshot(&ctx);
        self.clip_frame(&ctx);
        self.drag_escape(&ctx);
        self.keys(&ctx);
        self.watch_frame(&ctx, ctx.input(|i| i.focused));
        self.looks_frame(&ctx);
        self.update_start(&ctx);
        self.import_frame();
        self.arc_frame(&ctx);
        self.layout(ui);
        self.drag_frame(ui.ctx());
        self.touch_frame(ui.ctx());
        self.sizes_frame(ui.ctx());
        self.branch_frame();
        // the dialogs have a font and a size of their own
        more::style(&ctx, &self.opts.m, true);
        self.dialogs(&ctx);
        self.transfers_ui(&ctx);
        self.update_window(&ctx);
        overask::leave(self, &ctx);
        self.sep_quick(&ctx);
        self.view_wins(&ctx);
        more::style(&ctx, &self.opts.m, false);
        // a command may queue further ones
        self.x.mods = ctx.input(|i| i.modifiers);
        for _ in 0..8 {
            self.chain_next(&ctx);
            for c in std::mem::take(&mut self.todo) {
                self.run(c, &ctx);
            }
        }
        // the quick view ends when its own panel is worked in
        if self.quick == Some(self.active) {
            self.quick = None;
        }
        self.drive_frame(&ctx);
        // a drive was chosen: the panel shows the folder it showed there last, or the root when the settings say so
        if let Some((i, d)) = self.drive_to.take() {
            self.go = Some((i, self.drive_dir(&d)));
        }
        if let Some(i) = self.pop_drives.take() {
            egui::Popup::open_id(&ctx, egui::Id::unique(("drives", i)));
        }
        if let Some((i, dir)) = self.go.take() {
            self.go_spot(i, &dir);
        }
        // only the command line may hold the keyboard while the panels are in front (Tab switches panels)
        // or the line that is typed into in the quick view
        let typing = (self.quick_active() || self.x.sepq) && self.qcache.as_ref().is_some_and(|q| q.v.typing());
        if self.idle(&ctx) && self.rename.is_none() && !typing {
            if let Some(f) = ctx.memory(|m| m.focused()).filter(|f| *f != cmd_id()) {
                ctx.memory_mut(|m| m.surrender_focus(f));
            }
        }
        // not in `logic`: what opens there may wait long to be drawn, and an Enter meanwhile is not meant for it
        self.x.had_dlg = !matches!(self.dlg, Dlg::None);
    }
}

fn setup(ctx: &egui::Context) {
    look::set_up(ctx, look::Density::Compact);
    more::keep_widgets(ctx);
    more::set_fonts(ctx, None);
    ctx.set_theme(egui::Theme::Light);
    // one wheel notch = 3 rows
    ctx.options_mut(|o| o.input_options.line_scroll_speed = 3.0 * ROW);
    ctx.all_styles_mut(|s| {
        for (ts, font) in s.text_styles.iter_mut() {
            if *ts != egui::TextStyle::Heading {
                font.size = 12.0;
            }
        }
        // look: the main window is as dense as the lists in it
        (s.spacing.button_padding, s.spacing.interact_size.y) = (vec2(6.0, 1.0), 17.0);
        // a path or an error in a dialog can be copied
        s.interaction.selectable_labels = true;
    });
}

/// The icon of the windows, decoded once: the viewer asks for it with every frame.
fn app_icon() -> Arc<egui::IconData> {
    static ICON: std::sync::LazyLock<Arc<egui::IconData>> = std::sync::LazyLock::new(|| {
        let png = image::load_from_memory(include_bytes!("../packaging/icon.png")).unwrap_or_default().to_rgba8();
        let (width, height) = png.dimensions();
        Arc::new(egui::IconData { rgba: png.into_raw(), width, height })
    });
    ICON.clone()
}

fn main() -> eframe::Result {
    if let Some(code) = admin::helper() {
        std::process::exit(code);
    }
    let args: Vec<String> = std::env::args_os().map(|a| a.text()).collect();
    // a window of its own that starts with the search in this folder
    let search = startargs::value(&args, "--search").map(|d| raw::path(d)).filter(|d| d.is_dir());
    let cwd = std::env::current_dir().unwrap_or_default();
    let start = startargs::parse(&args, &cwd);
    let _ = start.settings.clone().map(|p| startargs::SETTINGS.set(p));
    let _ = start.servers.clone().map(|p| startargs::SERVERS.set(p));
    if startargs::answered(&args) {
        return Ok(());
    }
    std::thread::sleep(Duration::from_secs(start.wait));
    let shot = startargs::value(&args, "--screenshot").map(PathBuf::from);
    // for pictures of the settings window: opens it on this page
    let page = startargs::value(&args, "--settings").cloned();
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("Twin Panel")
        .with_inner_size([1084.0, 761.0])
        .with_min_inner_size([640.0, 360.0])
        .with_icon(app_icon())
        // Wayland: the taskbar matches the window with twin-panel.desktop by this id
        .with_app_id("twin-panel");
    if shot.is_none() {
        folder::arrive();
    }
    // "save position": the window comes back where and as big as it was
    let conf = conf_path().filter(|_| shot.is_none()).map(|p| folder::peek(&p)).unwrap_or_default();
    // only one copy at a time, when the settings say so: the running one comes to the front
    let lock = (shot.is_none() && !start.new_copy && start.alone.is_none()).then(startargs::only_copy);
    let first = matches!(lock, Some(Ok(_)));
    let updated = args.iter().any(|a| a == update::FLAG);
    let other = matches!(lock, Some(Err(true))) && !updated && search.is_none();
    if startargs::left_to_other(&args, &cwd, &start, &conf, (first, other)) {
        return Ok(());
    }
    if shot.is_none() {
        ftptemp::sweep(&std::env::temp_dir(), ftptemp::DAY);
    }
    viewport = saved_position(viewport, &conf);
    if let Some(path) = &shot {
        make_shot_dir(path);
    }
    let picture = shot.is_some();
    let done = run_window(
        || window_options(viewport.clone(), picture),
        Box::new(move |cc| {
            setup(&cc.egui_ctx);
            let mut app = App::new(shot);
            if app.shot.is_none() {
                join_desktop(&mut app, cc);
            }
            apply_args(&mut app, &args, page, search);
            app.look(&cc.egui_ctx);
            startargs::apply(&mut app, &start);
            app.x.first = first || updated;
            if app.x.first {
                startargs::listen(cc.egui_ctx.clone(), first);
            }
            Ok(Box::new(app))
        }),
    );
    // all that came out of archives goes, but for what never got back into them
    ftptemp::arc_clear(Path::new(""));
    // without a console the error would stay unseen
    #[cfg(windows)]
    if let Err(e) = &done {
        sys::message("Twin Panel startet nicht", &e.to_string(), true);
    }
    done
}

/// What other programs can do with the window: call it, find it in the tray, drag files out of it and into it.
fn join_desktop(app: &mut App, cc: &eframe::CreationContext<'_>) {
    #[cfg(all(unix, not(target_os = "macos")))]
    bus::serve(app, &cc.egui_ctx);
    #[cfg(all(unix, not(target_os = "macos")))]
    tray::window(cc);
    app.x.osdrag = osdrag::Sys::new(cc);
}

fn window_options(mut viewport: egui::ViewportBuilder, picture: bool) -> eframe::NativeOptions {
    let mut options = eframe::NativeOptions::default();
    #[cfg(windows)]
    keys::watch_num_star(&mut options);
    if picture {
        (viewport, options) = picture_mode(viewport, options);
    }
    options.viewport = viewport;
    options
}

fn run_window(options: impl Fn() -> eframe::NativeOptions, app: eframe::AppCreator<'_>) -> eframe::Result {
    #[cfg(all(unix, not(target_os = "macos")))]
    if wldrag::must_be_first() {
        return wldrag::run_first("Twin Panel", options(), app);
    }
    rust_bausteine::window::run("Twin Panel", options, app)
}

/// The window comes back at the size and place it had when the settings were saved (a place is not known everywhere).
fn saved_position(viewport: egui::ViewportBuilder, conf: &str) -> egui::ViewportBuilder {
    let viewport = viewport.with_maximized(conf.lines().any(|l| l == "maxed=1"));
    let Some([x, y, w, h]) = conf.lines().find_map(|l| saved::parse_pos(l.strip_prefix("pos=")?)) else {
        return viewport;
    };
    // the screen it was on can be gone: `place_window` looks in the first frame, when the scale is known
    let viewport = viewport.with_inner_size([w, h]);
    if x.is_finite() && y.is_finite() {
        viewport.with_position([x, y])
    } else {
        viewport
    }
}

/// The folder of a picture file is made when it is missing.
fn make_shot_dir(path: &Path) {
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        let _ = std::fs::create_dir_all(dir);
    }
}

/// Picture mode: the window does not take the focus and stays behind other windows; on macOS the app keeps to itself too.
fn picture_mode(
    viewport: egui::ViewportBuilder,
    options: eframe::NativeOptions,
) -> (egui::ViewportBuilder, eframe::NativeOptions) {
    let viewport = viewport.with_active(false);
    #[cfg(windows)]
    let viewport = viewport.with_window_level(egui::WindowLevel::AlwaysOnBottom);
    #[cfg(target_os = "macos")]
    let options = {
        let mut options = options;
        options.event_loop_builder = Some(Box::new(|builder| {
            use winit::platform::macos::EventLoopBuilderExtMacOS;
            builder.with_activate_ignoring_other_apps(false);
        }));
        options
    };
    (viewport, options)
}

/// The settings of the command line for pictures: "--set key=value", the page of the settings window, and commands to run.
fn apply_args(app: &mut App, args: &[String], page: Option<String>, search: Option<PathBuf>) {
    // for pictures with other settings: "--set key=value", as often as needed
    for (k, v) in args.windows(2).filter(|w| w[0] == "--set").filter_map(|w| w[1].split_once('=')) {
        app.set.load(k, v);
    }
    if app.shot.is_some() {
        // the picture is of the main window: the viewer belongs into it
        app.set.set_free("view.window", "0");
    }
    app.opts_changed();
    if let Some(n) = page {
        // "packer?rar": the page, and what is searched for
        let (page, find) = n.split_once('?').unwrap_or((&n, ""));
        app.conf_open(page);
        if let Dlg::Options(w) = &mut app.dlg {
            w.find_set(find.into());
        }
    }
    // for pictures of the other windows: "--run cm_PackFiles" starts a command by its name, one after the other
    for w in args.windows(2).filter(|w| w[0] == "--run") {
        app.run_line(&w[1]);
    }
    if let Some(d) = search {
        let a = app.active;
        app.goto(a, d, None, None);
        app.todo.push(Cmd::Search);
    }
}

#[cfg(test)]
mod e2e;
#[cfg(test)]
mod e2e_archive;
#[cfg(test)]
mod e2e_dateien;
#[cfg(test)]
mod e2e_ftp;
#[cfg(all(test, unix, not(target_os = "macos")))]
mod e2e_linux;
#[cfg(test)]
mod e2e_netz;
#[cfg(test)]
mod e2e_panels;
#[cfg(test)]
mod e2e_tools;
#[cfg(test)]
mod e2e_viewer;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_speak_the_language_of_the_window() {
        let e = std::io::Error::from_raw_os_error(2);
        let text = format!("a.txt: {e}\nb.txt: {e}\nc.txt: strange (os error 99999)");
        let lost = "Die Datei oder der Ordner wurde nicht gefunden.";
        assert_eq!(own_words(&text, true), format!("a.txt: {lost}\nb.txt: {lost}\nc.txt: strange"));
        assert_eq!(own_words("cut off (os error 5", false), "cut off");
        assert_eq!(own_words("nothing to do", true), "nothing to do");
    }

    #[test]
    fn a_long_path_keeps_its_end_and_two_errors_stay_both() {
        let mut r = e2e::Rig::new("path-end", &[]);
        let p = r.ctx.layer_painter(egui::LayerId::background());
        let wide = |s: &str| p.layout_no_wrap(s.to_string(), more::font(), RED).size().x;
        let path = "f:\\Programme\\Zeug mit Äpfeln\\Quelle\\Letzter Ordner>";
        assert_eq!(path_end(&p, path, wide(path) + 1.0), path);
        for room in (20..wide(path) as usize).step_by(7) {
            let end = path_end(&p, path, room as f32);
            assert!(end.starts_with('…') && wide(&end) <= room as f32, "{room}: {end}");
            assert!(path.ends_with(end.trim_start_matches('…')), "{room}: {end}");
            // whole names, but for the last one
            assert!(
                end.starts_with("…\\") || "…Letzter Ordner>".ends_with(end.trim_start_matches('…')),
                "{room}: {end}"
            );
        }
        r.app.error("left");
        r.app.error("right (os error 5)");
        r.app.error("right (os error 5)");
        assert_eq!(r.info().1, "left\n\nright");
    }

    /// Runs the real window code without a window: keys go in, files on disk come out.
    #[test]
    fn keys_drive_file_actions() {
        let base = std::env::temp_dir().join(format!("twin-panel-ui-{}", std::process::id()));
        std::fs::create_dir_all(base.join("a")).unwrap();
        std::fs::create_dir_all(base.join("b")).unwrap();
        std::fs::write(base.join("a").join("one.txt"), b"hello").unwrap();
        // picture mode keeps the person's saved settings out of the test (fewer than 120 frames run here)
        let mut app = App::new(Some(base.join("unused.png")));
        app.goto(0, base.join("a"), None, None);
        app.goto(1, base.join("b"), None, None);

        let ctx = egui::Context::default();
        let mut frame = eframe::Frame::_new_kittest();
        let mut run = |app: &mut App, events: Vec<egui::Event>| {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1084.0, 761.0))),
                events,
                focused: true,
                ..Default::default()
            };
            ctx.run_ui(input, |ui| e2e::frame(app, ui, &mut frame)).textures_delta.clear();
        };
        let key = |key: Key, shift: bool| {
            let modifiers = egui::Modifiers { shift, ..Default::default() };
            vec![egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }]
        };
        let idle = |app: &mut App, run: &mut dyn FnMut(&mut App, Vec<egui::Event>)| {
            (0..8).for_each(|_| run(app, vec![]));
            // a job works in a thread
            let t = Instant::now();
            while app.job.as_ref().is_some_and(|j| j.ask.is_none()) && t.elapsed() < Duration::from_secs(20) {
                std::thread::sleep(Duration::from_millis(1));
                run(app, vec![]);
            }
        };

        idle(&mut app, &mut run);
        run(&mut app, key(Key::ArrowDown, false)); // from [..] to one.txt
        assert_eq!(app.panels[0].cur().unwrap().name, "one.txt");

        run(&mut app, key(Key::F5, false)); // copy to the other panel
        assert!(copydlg::copy_of(&app.dlg).is_some());
        idle(&mut app, &mut run);
        run(&mut app, key(Key::Enter, false));
        idle(&mut app, &mut run);
        assert_eq!(std::fs::read(base.join("b").join("one.txt")).unwrap(), b"hello");
        assert!(app.panels[1].entries.iter().any(|e| e.name == "one.txt"));

        run(&mut app, key(Key::F7, false)); // new folder
        idle(&mut app, &mut run);
        run(&mut app, vec![egui::Event::Text("new".into())]);
        run(&mut app, key(Key::Enter, false));
        idle(&mut app, &mut run);
        assert!(base.join("a").join("new").is_dir());
        assert_eq!(app.panels[0].cur().unwrap().name, "new");

        run(&mut app, key(Key::F8, true)); // Shift+F8: delete for good, Enter = yes
        assert!(copydlg::delete_of(&app.dlg).is_some_and(|d| !d.1));
        idle(&mut app, &mut run);
        run(&mut app, key(Key::Enter, false));
        idle(&mut app, &mut run);
        assert!(!base.join("a").join("new").exists());

        run(&mut app, vec![egui::Event::Text("+".into())]); // Num +: select group, default pattern
        idle(&mut app, &mut run);
        run(&mut app, key(Key::Enter, false));
        idle(&mut app, &mut run);
        assert!(app.panels[0].entries.iter().all(|e| e.selected == (e.name != "..")));

        run(&mut app, key(Key::Tab, false));
        assert_eq!(app.active, 1);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn most_specific_volume_wins() {
        let drives = ["/", "/mnt/data", "/home/person", "/mnt/data/sub"].map(PathBuf::from);
        for (dir, i) in [
            ("/mnt/data/a", 1),
            ("/mnt/data2", 0),
            ("/home/person/docs", 2),
            ("/mnt/data/sub", 3),
            ("/home/person2", 0),
        ] {
            assert_eq!(drive_index(Path::new(dir), &drives), Some(i));
        }
    }

    /// A screen reader choosing a drive entry of a drive box moves that panel to the drive.
    #[test]
    fn drive_entries_answer_screen_readers() {
        let here = std::env::temp_dir();
        let mut app = App::new(Some(here.join("unused.png")));
        let drive = app.drives.iter().find(|d| here.starts_with(d)).unwrap().clone();
        app.goto(0, here.clone(), None, None);
        app.goto(1, here, None, None);
        // without this switch the drive comes back with the folder last seen on it
        app.set.set("operation.beim_laufwerkswechsel_immer", "1");
        app.opts_changed();

        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut frame = eframe::Frame::_new_kittest();
        let mut run = |app: &mut App, events: Vec<egui::Event>| {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1084.0, 761.0))),
                events,
                focused: true,
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| e2e::frame(app, ui, &mut frame));
            out.textures_delta.clear();
            out.platform_output.accesskit_update.unwrap()
        };
        run(&mut app, vec![]);
        let tree = run(&mut app, vec![]);
        let label = format!("[-{}-]", drive_name(&drive));
        let (node, _) = tree
            .nodes
            .iter()
            .find(|(_, n)| n.role() == egui::Role::ListBoxOption && n.label() == Some(label.as_str()))
            .expect("the drive is offered as an entry");
        let click = egui::accesskit::ActionRequest {
            action: egui::accesskit::Action::Click,
            target_tree: egui::accesskit::TreeId::ROOT,
            target_node: *node,
            data: None,
        };
        run(&mut app, vec![egui::Event::AccessKitActionRequest(click)]);
        run(&mut app, vec![]);
        assert!(app.panels.iter().any(|p| p.dir == drive));

        let tree = run(&mut app, vec![]);
        for label in ["1", "2", "3", "Programm-Information"] {
            assert!(tree.nodes.iter().any(|(_, n)| n.role() == egui::Role::Button && n.label() == Some(label)));
        }
        assert!(matches!(app.dlg, Dlg::None));
    }
}
