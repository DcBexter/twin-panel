//! The settings: the store behind them, and the window that lays out the tables of conf_data.rs.
use super::conf_data::{Ctl, Kind, Page, Place, COLORS_DE, DEFAULTS, PAGES};
use super::{
    address, arch, chevron, confpages, ctl, egui, filter, icon, keys, locale, mech, modes, more, oplog, rgb, thumbs,
    tools, tr, vec2, Align2, App, Arc, Cmd, Color32, Dlg, FontId, HashMap, Key, ListOpts, Opts, Ordering, Panel, Rect,
    Sense, Stroke, StrokeKind, UiBuilder, RED,
};
use crate::more::Tip as _;
use crate::raw::{At, Raw};
use rust_bausteine::look::{self, step};

/// Every setting as text, by key; only what differs from the defaults is kept.
#[derive(Clone, Default, PartialEq)]
pub struct Settings(HashMap<&'static str, String>, std::collections::BTreeMap<String, String>);

/// The colour of the entry picked in the "other colours" list: "entry=colour,entry=colour".
const OTHER: &str = "farben.andere_farbe";
const LANG: &str = "sprache.liste";
const HIDDEN: &str = "ansicht.versteckte_dateien_anzeigen";

/// The 16 named colours of the colour lists, in their order.
const NAMED: [u32; 16] = [
    0x000000, 0x800000, 0x008000, 0x808000, 0x000080, 0x800080, 0x008080, 0x808080, 0xC0C0C0, 0xFF0000, 0x00FF00,
    0xFFFF00, 0x0000FF, 0xFF00FF, 0x00FFFF, 0xFFFFFF,
];

pub fn slot(k: &str) -> Option<usize> {
    DEFAULTS.binary_search_by(|d| d.0.cmp(k)).ok()
}

fn controls() -> impl Iterator<Item = &'static Ctl> {
    PAGES.iter().flat_map(|p| p.ctls)
}

/// The number of the page `id`; a page that does not exist is the first one.
pub fn page_of(id: &str) -> usize {
    PAGES.iter().position(|p| p.id == id).unwrap_or(0)
}

fn is_color(c: &Ctl) -> bool {
    c.kind == Kind::Drop && c.items_de == COLORS_DE
}

/// "#rrggbb" or the number of a named colour (1..=16); "0" is "default".
pub fn parse_color(v: &str) -> Option<Color32> {
    let hex = |n: u32| rgb((n >> 16) as u8, (n >> 8) as u8, n as u8);
    if let Some(h) = v.strip_prefix('#') {
        let ok = h.len() == 6 && h.bytes().all(|b| b.is_ascii_hexdigit());
        return u32::from_str_radix(h, 16).ok().filter(|_| ok).map(hex);
    }
    NAMED.get(v.parse::<usize>().ok()?.checked_sub(1)?).map(|n| hex(*n))
}

fn sub<'a>(list: &'a str, n: &str) -> Option<&'a str> {
    list.split(',').filter_map(|p| p.split_once('=')).find(|p| p.0 == n).map(|p| p.1)
}

impl Settings {
    pub fn get(&self, k: &str) -> &str {
        match (self.0.get(k), slot(k)) {
            (Some(v), _) => v,
            (None, Some(i)) => DEFAULTS[i].1,
            (None, None) => {
                debug_assert!(false, "unknown setting {k}");
                ""
            }
        }
    }

    /// Whether the user changed the setting `k`.
    pub fn own(&self, k: &str) -> bool {
        self.0.contains_key(k)
    }

    pub fn on(&self, k: &str) -> bool {
        self.get(k) == "1"
    }

    /// A number field; anything outside `lo..=hi` counts as the default.
    pub fn num(&self, k: &str, lo: usize, hi: usize) -> usize {
        let ok = |v: &str| v.trim().parse().ok().filter(|n| (lo..=hi).contains(n));
        ok(self.get(k)).or_else(|| slot(k).and_then(|i| ok(DEFAULTS[i].1))).unwrap_or(lo)
    }

    pub fn set(&mut self, k: &str, v: impl Into<String>) {
        let Some(i) = slot(k) else { return };
        let v = v.into();
        if v == DEFAULTS[i].1 {
            self.0.remove(k);
        } else {
            self.0.insert(DEFAULTS[i].0, v);
        }
    }

    /// One saved value; a key or value that does not fit its control is left out.
    pub fn load(&mut self, k: &str, v: &str) {
        let Some(c) = controls().find(|c| c.key == k) else {
            return;
        };
        let index = |v: &str, n: usize| v.parse::<usize>().is_ok_and(|i| i < n);
        let ok = match c.kind {
            Kind::Check => v == "0" || v == "1",
            Kind::Radio => controls().any(|r| r.key == k && r.val == v),
            Kind::Drop if k == OTHER => {
                v.len() <= 600
                    && v.split(',')
                        .all(|p| p.split_once('=').is_some_and(|(n, col)| index(n, 36) && parse_color(col).is_some()))
            }
            Kind::Drop if is_color(c) => v == "0" || parse_color(v).is_some(),
            Kind::Drop | Kind::List => index(v, c.items_de.split('|').count()),
            Kind::Memo => v.chars().count() <= 8000,
            _ => v.chars().count() <= 2000,
        };
        if ok {
            self.set(k, if c.kind == Kind::Memo { v.replace('\t', "\n") } else { v.to_string() });
        }
    }

    /// What goes into the settings file, in a fixed order.
    pub fn lines(&self) -> Vec<(&'static str, String)> {
        let mut v: Vec<_> = self.0.iter().map(|(k, v)| (*k, v.replace('\n', "\t"))).collect();
        v.sort();
        v
    }

    pub fn color(&self, k: &str) -> Option<Color32> {
        parse_color(self.get(k))
    }

    /// The colour set for entry `n` of the "other colours" list.
    pub fn other(&self, n: usize) -> Option<Color32> {
        sub(self.get(OTHER), &n.to_string()).and_then(parse_color)
    }

    /// A value no control of the pages holds: a font, one line of a list of the user's own.
    pub fn free(&self, k: &str) -> &str {
        self.1.get(k).map_or("", String::as_str)
    }

    /// Takes out all values whose key begins with `start`.
    pub fn drop_free(&mut self, start: &str) {
        self.1.retain(|k, _| !k.starts_with(start));
    }

    /// Empty takes the value out. A key or value that does not fit is left out, and so is one beyond 2000 values.
    pub fn set_free(&mut self, k: &str, v: &str) {
        let key_ok = (1..=64).contains(&k.len())
            && k.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'.');
        if v.is_empty() {
            self.1.remove(k);
        } else if key_ok && v.chars().count() <= 8000 && (self.1.len() < 2000 || self.1.contains_key(k)) {
            self.1.insert(k.into(), v.replace(['\r', '\n'], " "));
        }
    }

    pub fn free_lines(&self) -> impl Iterator<Item = (&String, &String)> {
        self.1.iter()
    }

    /// The list `name`: one record per value "name.0", "name.1" and so on, its fields between tabs.
    pub fn recs(&self, name: &str) -> Vec<Vec<String>> {
        (0..)
            .map_while(|n| self.1.get(&format!("{name}.{n}")))
            .map(|l| l.split('\t').map(String::from).collect())
            .collect()
    }

    /// Writes the whole list anew; at most 200 records, and the first field of each is never empty.
    pub fn set_recs(&mut self, name: &str, recs: &[Vec<String>]) {
        let pre = format!("{name}.");
        self.1.retain(|k, _| !k.strip_prefix(&pre).is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit())));
        for (n, r) in recs.iter().take(200).enumerate() {
            let mut fields: Vec<String> = r.iter().map(|f| f.replace(['\t', '\r', '\n'], " ")).collect();
            if fields.first().is_none_or(|f| f.trim().is_empty()) {
                fields.splice(0..fields.len().min(1), ["-".to_string()]);
            }
            self.set_free(&format!("{pre}{n}"), &fields.join("\t"));
        }
    }
}

/// Colours of a file list.
#[derive(Clone, Copy, PartialEq)]
pub struct Look {
    pub text: Color32,
    pub back: Color32,
    pub back2: Color32,
    pub mark: Color32,
    /// colour of the cursor frame; `None` = the standard look
    pub cursor: Option<Color32>,
    pub cursor_text: Color32,
    /// the cursor is a filled bar
    pub inv_cursor: bool,
    /// marked rows get the marking colour as background
    pub inv_mark: bool,
}

pub fn look(s: &Settings) -> Look {
    // without a colour of its own the list follows the window: white, or the dark mode's background
    let pal = more::pal();
    let back = s.color("farben.hinter").unwrap_or(pal.paper);
    Look {
        text: s.color("farben.text").unwrap_or(pal.ink),
        back,
        back2: s.color("farben.hinter2").unwrap_or(back),
        mark: s.color("farben.markierung").unwrap_or(if more::pal().dark { rgb(255, 110, 100) } else { RED }),
        cursor: s.color("farben.cursor"),
        // look: on the grey bar of the cursor
        cursor_text: s.color("farben.cursortext").unwrap_or(Color32::WHITE),
        inv_cursor: s.on("farben.benutze_invertierten_cursor"),
        inv_mark: s.on("farben.benutze_invertierte_markieru"),
    }
}

/// The settings the program reads while it works, in typed form.
pub fn opts(s: &Settings) -> Opts {
    let editor = s.get("viewer.editor").trim();
    let viewer = s.get("viewer.extern").trim();
    let sys = locale::sys_fmt();
    // a separator field: its first character; empty or "<Standard>" = what the system uses
    let sep = |k: &str, d: char| s.get(k).trim().chars().next().filter(|c| *c != '<').unwrap_or(d);
    let num = |k: &str, lo: usize, hi: usize| s.num(k, lo, hi);
    Opts {
        trash: s.on("kopieren.f8_entf_loescht"),
        rmb: s.get("operation.markieren_mit_der") == "0",
        brackets: s.on("ansicht.zeige_eckige_klammern"),
        size_fmt: num("format.groesse_liste", 0, 9) as u8,
        // the default stands for "the system's text editor"
        editor: if editor.eq_ignore_ascii_case("notepad.exe") { String::new() } else { editor.into() },
        show_bar: s.on("layout.buttonbar"),
        show_cmd: s.on("layout.kommandozeile"),
        show_fkeys: s.on("layout.funktionstastenknoepfe"),
        side_bar: s.on("layout.buttonbar_2_vertikal"),
        drive_bar: match (s.on("layout.laufwerksbuttons"), s.on("layout.zwei_laufwerksbuttonbars_fes")) {
            (false, _) => 0,
            (true, false) => 1,
            (true, true) => 2,
        },
        flat: s.on("layout.flache_icons"),
        drive_list: s.on("layout.laufwerksliste_herunterklapp"),
        tabs: s.on("layout.ordner_tabs"),
        path: s.on("layout.aktuellen_pfad"),
        crumbs: s.on("layout.anklickbare_pfadteile_brotkr"),
        path_buttons: s.on("layout.buttons_fuer_verzeichnislist"),
        header: s.on("layout.tabulatorenzeile"),
        status: s.on("layout.statusinformationen"),
        cmd_focus: s.on("layout.starte_kommandozeile_nur"),
        slash: s.on("ansicht.backslash"),
        brief_max: s.on("ansicht.begrenze_spaltenbreite_der").then(|| num("ansicht.kurz_breite", 20, 2000) as f32),
        tips: s.on("ansicht.hilfstexte_zu_knoepfen"),
        vol_names: s.on("ansicht.datentraegernamen_zu_laufwer"),
        full_tip: s.on("ansicht.zeige_vollen_dateinamen"),
        tree_enter: s.on("ansicht.baum_eingabe_druecken"),
        icons: s.get("symbole.symbole_links_vom") != "3",
        dim_hidden: s.on("symbole.gedimmte_versteckte_dateien"),
        bang_hidden: s.on("symbole.zeige_auf_versteckt"),
        look: look(s),
        ext_tab: s.get("format.dateierweiterung") == "1",
        fmt: mech::Fmt {
            thousands: sep("format.trenn_tausender", sys.thousands),
            decimal: sep("format.trenn_dezimal", sys.decimal),
            date_sep: sep("format.trenn_datum", sys.date_sep),
            time_sep: sep("format.trenn_zeit", sys.time_sep),
            order: match s.get("format.datumsformat") {
                "1" => 1,
                "2" => 0,
                "3" => 2,
                _ => sys.order,
            },
            century: s.on("format.zeige_jahrhundert_an"),
            h12: s.on("format.benutze_12_stunden"),
            secs: s.get("format.zeitformat") == "1",
        },
        count_dirs: s.on("format.zeige_anzahl_verzeichnisse"),
        size_foot: num("format.groesse_fuss", 0, 9) as u8,
        tab_always: s.on("tabs.tab_zeile_auch"),
        tab_same: s.on("tabs.alle_tabs_haben"),
        tab_max: if s.on("tabs.tab_titellaenge_begrenzen") { num("tabs.titel_max", 1, 999) } else { 0 },
        tab_dbl: s.on("tabs.tab_mit_doppelklick"),
        tab_next: s.on("tabs.neue_tabs_neben"),
        tab_activate: s.on("tabs.aktiviere_zielfenster_beim"),
        tab_drive: s.on("tabs.immer_laufwerksbuchstaben_im"),
        tab_confirm: s.on("tabs.bestaetigen_von_alle"),
        tab_star: s.on("tabs.gesperrte_tabs_mit"),
        tab_icons: s.on("tabs.symbole_auf_tabs"),
        tab_rows: s.on("tabs.tabs_auf_mehreren"),
        root_on_drive: s.on("operation.beim_laufwerkswechsel_immer"),
        single_click: s.on("operation.dateien_und_verzeichnisse"),
        rename_no_ext: s.on("operation.beim_umbenennen_nur"),
        icon_marks: s.on("operation.durch_klick_auf"),
        touch_only: s.on("operation.nur_auf_einem"),
        num_dirs: s.get("operation.auswaehlen_mit_num") == "1",
        space_sizes: s.on("operation.beim_markieren_mit"),
        save_dirs: s.on("operation.verzeichnisse"),
        save_mode: s.on("operation.dateianzeige_kurz_lang"),
        save_cmds: s.on("operation.alte_kommandozeilen"),
        hour_diff: s.on("operation.ignoriere_1_stunde"),
        viewer: if viewer.eq_ignore_ascii_case("none") { String::new() } else { viewer.into() },
        viewer_key: num("viewer.taste_intern", 0, 2) as u8,
        verify: s.on("kopieren.verifizieren_nach_dem"),
        dir_dates: s.on("kopieren.kopiere_datum_zeit"),
        hist_max: num("verlauf.verlauf_max", 0, usize::MAX).clamp(1, mech::HISTORY_MAX),
        hist_save: s.on("verlauf.verlauf_beim_beenden"),
        zip_dirs: s.on("packer.gepackte_dateien_wie"),
        zip_level: match s.get("zip.kompressionsrate_0_9") {
            "1" => 9,
            "2" => 1,
            "3" => num("zip.rate_wert", 0, 9) as i64,
            _ => 6,
        },
        ask_nonempty: s.on("diverses.loeschen_von_nicht"),
        ask_overwrite: s.on("diverses.ueberschreiben_von_dateien"),
        ask_readonly: s.on("diverses.ueberschreiben_loeschen_von_2"),
        ask_hidden: s.on("diverses.ueberschreiben_loeschen_von"),
        thumb: (num("miniatur.breite", 16, 1024) as f32, num("miniatur.hoehe", 16, 1024) as f32),
        th: thumbs::conf(s),
        quick: num("schnellsuche.schnelle_suche_im", 0, 4) as u8,
        quick_begin: s.on("schnellsuche.am_anfang_name"),
        quick_end: s.on("schnellsuche.am_ende_letztes"),
        log: s.on("log.erzeuge_eine_logdatei").then(|| oplog::LogConf {
            file: address::expand(s.get("log.datei").trim()).into(),
            kinds: [
                s.on("log.kopieren_verschieben_verknue"),
                s.on("log.loeschen"),
                s.on("log.verzeichnisse_anlegen_loesch"),
                s.on("log.packen_entpacken_archive"),
                s.on("log.dateisystem_plugins"),
            ],
            results: [
                s.on("log.log_fuer_erfolgreiche"),
                s.on("log.log_fuer_fehler"),
                s.on("log.log_fuer_uebersprungene"),
            ],
            rotate: num("log.logdateirotation", 0, 2) as u8,
            max_kb: num("log.max_kb", 1, 1 << 30) as u64,
            keep: if s.on("log.ein_maximum_von") { num("log.kopien", 1, 9999) } else { 0 },
        }),
        m: more::more(s),
    }
}

/// The settings as the program works from them. `rig`: a test or a picture run, which keeps its
/// thumbnails out of the person's own store.
pub fn opts_of(s: &Settings, rig: bool) -> Opts {
    let mut o = opts(s);
    if rig
        && !std::path::Path::new(&address::expand(s.get("miniatur.datenbank").trim())).starts_with(std::env::temp_dir())
    {
        o.th.store = None;
    }
    o
}

/// What a panel needs while it reads and sorts its folder.
pub fn list_opts(s: &Settings) -> ListOpts {
    ListOpts {
        system: s.on("ansicht.systemdateien_anzeigen"),
        short: !s.on("ansicht.lange_dateinamen_verwenden"),
        low83: s.on("ansicht.alte_8_3"),
        root_parent: s.on("ansicht.zeige_vaterverzeichnis_auch"),
        method: s.num("ansicht.sortiermethode", 0, 3) as u8,
        dirs_like: s.get("ansicht.sortieren_von_verzeichnissen") == "1",
        ignore: if s.on("ignorier.folgende_dateien_und") { filter::ignore_lines(s) } else { vec![] },
        margin: if s.on("operation.extra_zeilen_unterhalb") { s.num("operation.extra_zeilen", 0, 99) } else { 0 },
        views: modes::parse(s),
        saved: super::find::saved(s),
        types: more::type_colors(s).into_iter().map(|t| t.0).collect(),
        looks: Default::default(),
    }
}

/// (control, the control it hangs on, the value that one must have): "" = always usable, "!x" = any value but x.
const DEPS: &[(&str, &str, &str)] = &[
    ("layout.zwei_laufwerksbuttonbars_fes", "layout.laufwerksbuttons", "1"),
    ("layout.flache_icons", "layout.laufwerksbuttons", "1"),
    ("layout.anklickbare_pfadteile_brotkr", "layout.aktuellen_pfad", "1"),
    ("layout.buttons_fuer_verzeichnislist", "layout.aktuellen_pfad", "1"),
    ("layout.automatisch_oeffnen_wenn", "layout.anklickbare_pfadteile_brotkr", "1"),
    ("layout.starte_kommandozeile_nur", "layout.kommandozeile", "1"),
    ("ansicht.kurz_breite", "ansicht.begrenze_spaltenbreite_der", "1"),
    ("ansicht.win32_artige_tipps", "ansicht.zeige_vollen_dateinamen", "1"),
    ("ansicht.kommentare_aus_descript", "ansicht.win32_artige_tipps", "1"), // guess
    ("ansicht.kommentare_vom_explorer", "ansicht.win32_artige_tipps", "1"), // guess
    ("ansicht.kommentar_plus", "ansicht.win32_artige_tipps", "1"),          // guess
    ("schrift.dpi", "schrift.punkte_pro_zoll", "1"),
    ("farben.cursortext", "farben.benutze_invertierten_cursor", "1"), // guess
    ("farben.pick_cursortext", "farben.benutze_invertierten_cursor", "1"), // guess
    ("farben.nach_typ_definieren", "farben.nach_typ", "1"),
    ("kopieren.kopiermethode_nur_fuer", "kopieren.standard_kopiermethode_benut", "0"),
    ("kopieren.klein_selbes", "kopieren.standard_kopiermethode_benut", "0"),
    ("kopieren.klein_anderes", "kopieren.standard_kopiermethode_benut", "0"),
    ("kopieren.gross_selbes", "kopieren.standard_kopiermethode_benut", "0"),
    ("kopieren.gross_anderes", "kopieren.standard_kopiermethode_benut", "0"),
    ("kopieren.selbe_platte", "kopieren.standard_kopiermethode_benut", "0"),
    ("kopieren.kompatibilitaetsmodus_fuer_f", "kopieren.standard_kopiermethode_benut", "0"),
    ("kopieren.kompat_laufwerke", "kopieren.kompatibilitaetsmodus_fuer_f", "1"),
    ("kopieren.usb_speichersticks", "kopieren.kompatibilitaetsmodus_fuer_f", "1"),
    ("refresh.auch_bei_aenderungen", "refresh.refresh_beim_erzeugen", "1"),
    ("refresh.neue_dateien_am", "refresh.refresh_beim_erzeugen", "1"),
    ("refresh.im_hintergrund_nicht", "refresh.refresh_beim_erzeugen", "1"),
    ("refresh.fusszeile_anpassen_totale", "refresh.refresh_beim_erzeugen", "1"),
    ("refresh.kopfzeile_anpassen_freier", "refresh.refresh_beim_erzeugen", "1"),
    ("refresh.nicht_auto", "refresh.refresh_beim_erzeugen", "1"),
    ("ftp.extern_adresse", "ftp.port_modus_externe", "1"),
    ("ftp.port_von", "ftp.port_modus_nur", "1"),
    ("ftp.port_bis", "ftp.port_modus_nur", "1"),
    ("ftp.logdatei", "ftp.erzeuge_eine_logdatei", "1"),
    ("ftp.pick_logdatei", "ftp.erzeuge_eine_logdatei", "1"),
    ("ftp.wieder_sek", "ftp.autom_wiederaufnahme_des", "1"),
    ("ftp.nicht_im_lan", "ftp.komprimieren_waehrend_des", "1"),
    ("log.datei", "log.erzeuge_eine_logdatei", "1"),
    ("log.pick_datei", "log.erzeuge_eine_logdatei", "1"),
    ("log.kopieren_verschieben_verknue", "log.erzeuge_eine_logdatei", "1"),
    ("log.loeschen", "log.erzeuge_eine_logdatei", "1"),
    ("log.verzeichnisse_anlegen_loesch", "log.erzeuge_eine_logdatei", "1"),
    ("log.packen_entpacken_archive", "log.erzeuge_eine_logdatei", "1"),
    ("log.dateisystem_plugins", "log.erzeuge_eine_logdatei", "1"),
    ("log.log_fuer_erfolgreiche", "log.erzeuge_eine_logdatei", "1"),
    ("log.log_fuer_fehler", "log.erzeuge_eine_logdatei", "1"),
    ("log.log_fuer_uebersprungene", "log.erzeuge_eine_logdatei", "1"),
    ("log.logdateirotation", "log.erzeuge_eine_logdatei", "1"),
    ("log.max_kb", "log.logdateirotation", "2"),           // guess
    ("log.ein_maximum_von", "log.logdateirotation", "!0"), // guess
    ("log.kopien", "log.ein_maximum_von", "1"),
    ("ignorier.mit_pfad", "", ""),
    ("ignorier.ohne_pfad", "", ""),
    ("diverses.klang_sek", "diverses.nur_bei_langen", "1"),
    ("diverses.alias", "diverses.tastenkombinationen_umdefini", "1"),
    ("diverses.befehl", "diverses.taste", "!"),
    ("diverses.befehl_suchen", "diverses.taste", "!"),
    ("diverses.befehl_setzen", "diverses.taste", "!"),
    ("diverses.parameter", "diverses.taste", "!"),
    ("tabs.titel_max", "tabs.tab_titellaenge_begrenzen", "1"),
    ("operation.extra_zeilen", "operation.extra_zeilen_unterhalb", "1"),
    ("operation.gummiband_markierung", "operation.markieren_mit_der", "1"),
    ("miniatur.felder", "miniatur.zeige_benutzerdefinierte_fel", "1"), // guess, as the five below
    ("miniatur.felder_anfuegen", "miniatur.zeige_benutzerdefinierte_fel", "1"),
    ("miniatur.intern_fuer", "miniatur.interne_vorschaubilder_aus", "1"),
    ("miniatur.plugins_fuer", "miniatur.laden_via_lister", "1"),
    ("miniatur.explorer_fuer", "miniatur.benutze_explorer_methode", "1"),
    ("miniatur.irfan_fuer", "miniatur.laden_via_irfan", "1"),
    ("miniatur.text_fuer", "miniatur.textvorschau_fuer", "1"),
];

/// The entry picked in the "other colours" list, when it is a colour and not a heading.
fn other_item(set: &Settings) -> Option<usize> {
    let n = set.num("farben.andere", 0, 35);
    let c = controls().find(|c| c.key == "farben.andere")?;
    c.items_de.split('|').nth(n).filter(|i| i.starts_with(' ')).map(|_| n)
}

fn usable(set: &Settings, key: &str, fallback: bool) -> bool {
    if key == OTHER || key == "farben.pick_andere_farbe" {
        return other_item(set).is_some();
    }
    match DEPS.iter().find(|d| d.0 == key) {
        Some(&(_, "", _)) => true,
        Some(&(_, parent, want)) => {
            let v = set.get(parent);
            let hit = match want.strip_prefix('!') {
                Some(not) => v != not,
                None => v == want,
            };
            hit && usable(set, parent, true)
        }
        None => fallback,
    }
}

/// The window's text, in the font of the dialogs.
fn small() -> FontId {
    FontId::new(12.5 * more::conf_scale().1, more::dialog_family())
}

/// A combo's text in the other language when it is one of its entries.
fn swap<'a>(v: &'a str, from: &'static str, to: &'static str) -> &'a str {
    from.split('|').position(|i| i == v).and_then(|n| to.split('|').nth(n)).unwrap_or(v)
}

/// A place for one ready-made control inside `r`.
pub fn cell(ui: &mut egui::Ui, r: Rect, id: (usize, usize), on: bool) -> egui::Ui {
    // the id keeps a text field's cursor and focus from moving to the next page's field
    let mut b = UiBuilder::new().id_salt(id).max_rect(r).layout(egui::Layout::left_to_right(egui::Align::Center));
    if !on {
        b = b.disabled();
    }
    let mut c = ui.new_child(b);
    c.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
    // look: the parts of one control
    c.spacing_mut().item_spacing.x = 1.0;
    c
}

pub enum Act {
    Ok,
    Apply,
    Cancel,
    /// a button of a page, by its key
    Push(&'static str),
}

/// The open settings window: works on a copy until OK or Apply.
pub struct Win {
    pub set: Settings,
    base: Settings,
    pub page: usize,
    /// one line next to the buttons: what a button did, or that it does nothing here
    pub note: String,
    /// colour being mixed: its setting and the colour so far
    mix: Option<(&'static str, Color32)>,
    /// the picked row in the lists of column sets, view modes and rules
    pub sel: [usize; 3],
    /// a small window in front of this one
    pub front: Option<confpages::Front>,
    /// what is searched for; empty = the list shows the pages
    find: String,
    /// the hit shown: its place among the hits, and the control its row on the page begins with
    hit: Option<(usize, usize)>,
    /// the page goes to that row in this frame
    jump: bool,
    /// what the archive pages say below the field of a program: for which name, and the text
    progs: HashMap<&'static str, (String, Option<String>)>,
}

/// One hit of the search: the page, the control its row begins with (None = the page itself), and what the list shows.
struct Hit {
    page: usize,
    row: Option<usize>,
    text: String,
}

/// The rows of a page: the number of the first control, and the controls. Those that mean nothing on this system are
/// left out.
fn rows(pg: &'static Page) -> impl Iterator<Item = (usize, &'static [Ctl])> {
    let mut j = 0;
    pg.ctls.chunk_by(|_, c| c.place == Place::Next).filter_map(move |row| {
        let first = j;
        j += row.len();
        (!row.iter().any(|c| confpages::elsewhere(c.key))).then_some((first, row))
    })
}

/// Everything in the settings with all the words of `find`. At least one of them stands in the row itself, the others
/// may stand in its heading or in the name of its page.
fn hits(find: &str, de: bool) -> Vec<Hit> {
    let find = find.to_lowercase();
    let words: Vec<&str> = find.split_whitespace().collect();
    let has = |text: &str| !words.is_empty() && words.iter().all(|w| text.contains(w));
    let (mut out, mut heads) = (Vec::<Hit>::new(), Vec::new());
    for (page, pg) in PAGES.iter().enumerate() {
        let name = tr(de, pg.de, pg.en);
        if has(&name.to_lowercase()) {
            heads.push("");
            out.push(Hit { page, row: None, text: name.into() });
        }
        let mut head = "";
        for (j, row) in rows(pg) {
            // "Browse..." stands behind every file and folder
            let own = || row.iter().filter(|c| !c.key.contains("pick_"));
            let texts: Vec<&str> = own().map(|c| tr(de, c.de, c.en)).filter(|t| !t.is_empty()).collect();
            if row[0].kind == Kind::Head {
                head = texts[0];
            }
            let lists: Vec<&str> = own().filter(|c| !is_color(c)).map(|c| tr(de, c.items_de, c.items_en)).collect();
            let inside = format!("{}\n{}", texts.join("\n"), lists.join("\n")).to_lowercase();
            let around = format!("{inside}\n{head}\n{name}").to_lowercase();
            if words.iter().any(|w| inside.contains(w)) && has(&around) {
                let text = texts.first().map_or(head, |t| t.trim_end_matches(':')).to_string();
                heads.push(head);
                out.push(Hit { page, row: Some(j), text });
            }
        }
    }
    // the same words twice on a page: the heading tells them apart
    let twin = |h: &Hit| out.iter().filter(|o| (o.page, &o.text) == (h.page, &h.text)).count() > 1;
    let twins: Vec<bool> = out.iter().map(|h| h.row.is_some() && twin(h)).collect();
    for ((h, head), _) in out.iter_mut().zip(heads).zip(twins).filter(|t| t.1) {
        h.text = format!("{} – {head}", h.text);
    }
    out
}

/// The hit the arrow keys and Enter lead to while the search field, or nothing, has the keyboard.
fn hit_step(ui: &egui::Ui, now: Option<usize>, len: usize) -> Option<usize> {
    if ui.memory(|m| m.focused().is_some_and(|f| f != find_id())) {
        return None;
    }
    let (down, up) =
        ui.input(|i| (i.key_pressed(Key::ArrowDown) || i.key_pressed(Key::Enter), i.key_pressed(Key::ArrowUp)));
    match (down, up) {
        (true, _) => Some(now.map_or(0, |n| (n + 1).min(len - 1))),
        (_, true) => Some(now.map_or(0, |n| n.saturating_sub(1))),
        _ => None,
    }
}

pub fn find_id() -> egui::Id {
    egui::Id::unique("settings.find")
}

/// The heading above page `n`, where a section of the list begins.
fn section_head(ui: &mut egui::Ui, n: usize, section: (&str, &str), de: bool) {
    if !section.0.is_empty() {
        ui.add_space(if n == 0 { 0.0 } else { step::XS });
        ui.weak(tr(de, section.0, section.1));
    }
}

/// A row that is the heading of a group of controls, with less room above the first one.
fn head_row(ui: &mut egui::Ui, c: &Ctl, first: bool, de: bool) {
    ui.add_space(if first { 0.0 } else { step::M });
    let ink = ui.visuals().hyperlink_color;
    ui.colored_label(ink, tr(de, c.de, c.en));
}

/// One page of the list, `here` when it is the one shown. True = clicked.
fn page_row(ui: &mut egui::Ui, n: usize, name: &str, here: bool) -> bool {
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 18.0), Sense::hover());
    let resp = ctl(ui, row, ("page", n), Sense::click(), egui::Role::TreeItem, name);
    let look = look::pal(ui);
    let ink = if here { look.on_accent } else { more::pal().ink };
    if here || resp.hovered() {
        let fill = if here { look.accent } else { more::pal().hot };
        ui.painter().rect_filled(row, 4.0, fill);
    }
    let text = egui::WidgetText::from(egui::RichText::new(name).font(small()).color(ink));
    let cut = Some(egui::TextWrapMode::Truncate);
    let text = text.into_galley(ui, cut, row.width() - 16.0, egui::FontSelection::Default);
    let elided = text.elided;
    ui.painter().galley(row.left_center() + vec2(10.0, -text.size().y / 2.0), text, ink);
    let clicked = resp.clicked();
    if elided {
        more::hint(resp, name);
    }
    clicked
}

impl Win {
    pub fn new(set: Settings, page: usize) -> Win {
        Win {
            base: set.clone(),
            set,
            page,
            note: String::new(),
            mix: None,
            sel: [0; 3],
            front: None,
            find: String::new(),
            hit: None,
            jump: false,
            progs: HashMap::new(),
        }
    }

    /// The copy went into the program.
    pub fn applied(&mut self) {
        self.base = self.set.clone();
    }

    fn val(&self, key: &str) -> String {
        if let Some(v) = self.own_val(key).or_else(|| self.form_val(key)) {
            v
        } else if key == OTHER {
            let n = self.set.get("farben.andere");
            sub(self.set.get(OTHER), n).unwrap_or("0").to_string()
        } else {
            self.set.get(key).to_string()
        }
    }

    pub fn put(&mut self, key: &str, v: String) {
        // the sound files are settings without a control
        if key.starts_with("sound.") {
            return self.set.set_free(key, &v);
        }
        self.put_raw(key, v.clone());
        self.value_changed(key, &v);
    }

    fn put_raw(&mut self, key: &str, v: String) {
        if self.own_put(key, &v) {
            return;
        }
        if slot(key).is_none() {
            // a value no control holds: the file a chooser was opened for
            return self.set.set_free(key, &v);
        }
        if key != OTHER {
            return self.set.set(key, v);
        }
        let n = self.set.get("farben.andere").to_string();
        let mut parts: Vec<String> = self
            .set
            .get(OTHER)
            .split(',')
            .filter(|p| p.split_once('=').is_some_and(|(k, _)| k != n))
            .map(String::from)
            .collect();
        if v != "0" {
            parts.push(format!("{n}={v}"));
        }
        parts.sort();
        self.set.set(OTHER, parts.join(","));
    }

    pub fn show(&mut self, ctx: &egui::Context, de: bool) -> Option<Act> {
        let mut act = None;
        let esc = ctx.input(|i| i.key_pressed(Key::Escape));
        let k = more::conf_scale().0;
        let screen = ctx.content_rect().size() / k - vec2(24.0, 24.0);
        let size = vec2(860.0, 660.0).min(screen).max(vec2(480.0, 320.0));
        let modal = egui::Modal::new(egui::Id::unique("options"))
            .frame(more::paper(ctx))
            // look: a light shade, the panels stay readable
            .backdrop_color(Color32::from_black_alpha(40))
            .show(ctx, |ui| {
                more::grow(ui.style_mut(), 1.0 / k);
                more::title(ui, tr(de, "Einstellungen", "Options"));
                let (win, _) = ui.allocate_exact_size(size - vec2(24.0, 55.0), Sense::hover());
                self.draw(ui, win, de, &mut act);
            });
        // bigger dialogs: the whole window grows around its middle
        let mid = modal.response.rect.center().to_vec2();
        ctx.set_transform_layer(modal.response.layer_id, egui::emath::TSTransform::new(mid * (1.0 - k), k));
        let close = modal.should_close() && self.mix.is_none() && self.front.is_none();
        if close && esc && !self.find.is_empty() {
            // the first Escape ends the search, the next one closes the window
            self.find_set(String::new());
        } else if close {
            act = Some(Act::Cancel);
        }
        self.mixer(ctx, de);
        self.front_ui(ctx, de);
        act
    }

    fn mixer(&mut self, ctx: &egui::Context, de: bool) {
        let Some((key, mut col)) = self.mix else { return };
        let (mut ok, mut cancel) = (false, false);
        let r = more::modal(ctx, "mix").show(ctx, |ui| {
            more::title(ui, tr(de, "Farbe", "Colour"));
            egui::color_picker::color_picker_color32(ui, &mut col, egui::color_picker::Alpha::Opaque);
            more::buttons(ui, |ui| {
                ok = more::push(ui, "OK");
                cancel = more::push(ui, tr(de, "Abbrechen", "Cancel"));
            });
        });
        self.mix = Some((key, col));
        if ok {
            let [r, g, b, _] = col.to_array();
            self.put(key, format!("#{r:02x}{g:02x}{b:02x}"));
        }
        if ok || cancel || r.should_close() {
            self.mix = None;
        }
    }

    /// The pages at the left, the controls of one beside them, the buttons below both.
    fn draw(&mut self, ui: &mut egui::Ui, win: Rect, de: bool, act: &mut Option<Act>) {
        let p = ui.painter().clone();
        let dark = more::pal().dark;
        let cv = Canvas {
            p: &p,
            white: more::pal().paper,
            line: Stroke::new(1.0, if dark { more::pal().soft } else { rgb(220, 220, 220) }),
        };
        toolkit_look(ui, cv.white);
        let (top, foot) = win.split_top_bottom_at_y(win.bottom() - 38.0);
        let (left, right) = top.split_left_right_at_x(top.left() + 190.0);
        let (find, list) = left.split_top_bottom_at_y(left.top() + 34.0);
        self.draw_find(&mut area(ui, find, "find"), de);
        let mut side = area(ui, list, "left");
        match self.find.trim() {
            "" => self.draw_pages(&mut side, de),
            find => self.draw_hits(&mut side, &hits(find, de), de),
        }
        self.draw_controls(&mut area(ui, right.with_min_x(right.left() + 18.0), "right"), &cv, de, act);
        self.draw_buttons(&mut area(ui, foot.with_min_y(foot.top() + 10.0), "foot"), de, act);
    }

    pub fn find_set(&mut self, find: String) {
        (self.find, self.hit, self.jump) = (find, None, false);
    }

    /// The field above the list of pages; Ctrl+F goes there.
    fn draw_find(&mut self, ui: &mut egui::Ui, de: bool) {
        let mut find = self.find.clone();
        let hint = tr(de, "Einstellung suchen", "Find a setting");
        let field = egui::TextEdit::singleline(&mut find)
            .id(find_id())
            .char_limit(100)
            .hint_text(hint)
            .align(egui::Align2::LEFT_CENTER);
        let te = ui.add_sized(vec2(ui.available_width(), 24.0), field);
        if self.mix.is_none() && self.front.is_none() && ui.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, Key::F))
        {
            te.request_focus();
        }
        if find != self.find {
            self.find_set(find);
        }
    }

    /// What was found, below the names of the pages. Enter and the arrow keys go from hit to hit.
    fn draw_hits(&mut self, ui: &mut egui::Ui, hits: &[Hit], de: bool) {
        if hits.is_empty() {
            ui.weak(tr(de, "Nichts gefunden.", "Nothing found."));
            return;
        }
        let now = self.hit.map(|h| h.0);
        let free = self.mix.is_none() && self.front.is_none() && !egui::Popup::is_any_open(ui.ctx());
        let mut go = free.then(|| hit_step(ui, now, hits.len())).flatten();
        let by_key = go.is_some();
        egui::ScrollArea::vertical().id_salt("hits").auto_shrink(false).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for (n, h) in hits.iter().enumerate() {
                if n == 0 || hits[n - 1].page != h.page {
                    let pg = &PAGES[h.page];
                    section_head(ui, n, (pg.de, pg.en), de);
                }
                let here = go.or(now) == Some(n);
                let top = ui.cursor().top();
                let text = h.row.map_or(tr(de, "Ganze Seite", "Whole page"), |_| h.text.as_str());
                if page_row(ui, n, text, here) {
                    go = Some(n);
                } else if by_key && here {
                    let row = Rect::from_min_max(egui::pos2(ui.min_rect().left(), top), ui.min_rect().right_bottom());
                    ui.scroll_to_rect(row, None);
                }
            }
        });
        go.into_iter().for_each(|n| self.hit_open(n, &hits[n]));
    }

    fn hit_open(&mut self, n: usize, h: &Hit) {
        (self.hit, self.jump) = (Some((n, h.row.unwrap_or(usize::MAX))), true);
        if self.page != h.page {
            self.page = h.page;
            self.note.clear();
        }
    }

    /// The list of pages, in sections; the arrow keys move through it.
    fn draw_pages(&mut self, ui: &mut egui::Ui, de: bool) {
        let mut page = self.page.saturating_add_signed(self.key_step(ui)).min(PAGES.len() - 1);
        egui::ScrollArea::vertical().id_salt("pages").auto_shrink(false).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for (n, pg) in PAGES.iter().enumerate() {
                section_head(ui, n, pg.section, de);
                if page_row(ui, n, tr(de, pg.de, pg.en), n == self.page) {
                    page = n;
                }
            }
        });
        if page != self.page {
            self.page = page;
            self.note.clear();
        }
    }

    /// The pages the arrow keys move by, while nothing else takes them.
    fn key_step(&self, ui: &egui::Ui) -> isize {
        let free = ui.memory(|m| m.focused().is_none()) && !egui::Popup::is_any_open(ui.ctx());
        let step = ui.input(|i| i.key_pressed(Key::ArrowDown) as isize - i.key_pressed(Key::ArrowUp) as isize);
        if free && self.mix.is_none() && self.front.is_none() {
            step
        } else {
            0
        }
    }

    /// The controls of the page shown, row by row.
    fn draw_controls(&mut self, ui: &mut egui::Ui, cv: &Canvas, de: bool, act: &mut Option<Act>) {
        let pg = &PAGES[self.page];
        ui.label(egui::RichText::new(tr(de, pg.de, pg.en)).size(small().size * 1.5));
        ui.add_space(step::XS);
        egui::ScrollArea::vertical().id_salt(pg.id).auto_shrink(false).show(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(step::S, step::XS);
            // what is scrolled out of sight must not lie over the buttons
            let p = ui.painter().clone();
            let cv = &Canvas { p: &p, ..*cv };
            for (j, row) in rows(pg) {
                let back = ui.painter().add(egui::Shape::Noop);
                let from = ui.cursor().min;
                if row[0].kind == Kind::Head {
                    head_row(ui, &row[0], j == 0, de);
                } else {
                    ui.horizontal(|ui| self.draw_row(ui, cv, row, j, de, act));
                    self.draw_lack(ui, row, de);
                }
                if self.hit.is_some_and(|h| h.1 == j) {
                    let r = Rect::from_min_max(from, egui::pos2(ui.max_rect().right(), ui.min_rect().bottom()));
                    let fill = look::pal(ui).accent.gamma_multiply(0.25);
                    ui.painter().set(back, egui::Shape::rect_filled(r, 4.0, fill));
                    if std::mem::take(&mut self.jump) {
                        ui.scroll_to_rect(r, Some(egui::Align::Center));
                    }
                }
            }
            self.jump = false;
        });
    }

    /// Below the field of a packing program that is not installed: what that means.
    fn draw_lack(&mut self, ui: &mut egui::Ui, row: &[Ctl], de: bool) {
        let Some(c) = row.iter().find(|c| c.kind == Kind::Field) else { return };
        // looked for on the disk only when something the answer hangs on has changed
        let Some(asked) = arch::prog_asked(&self.set, c.key).map(|a| format!("{de}{a}")) else { return };
        let known = self.progs.get(c.key).filter(|p| p.0 == asked);
        let text = match known {
            Some(p) => p.1.clone(),
            None => {
                let t = arch::prog_hint(&self.set, c.key, de);
                self.progs.insert(c.key, (asked, t.clone()));
                t
            }
        };
        if let Some(t) = text {
            ui.horizontal(|ui| {
                ui.add_space(COLUMN + ui.spacing().item_spacing.x);
                ui.add(egui::Label::new(egui::RichText::new(t).font(small()).weak()).wrap());
            });
            ui.add_space(step::XS);
        }
    }

    /// One row, each control greyed and explained when it cannot work here; `j` is the number of its first control.
    fn draw_row(&mut self, ui: &mut egui::Ui, cv: &Canvas, row: &[Ctl], j: usize, de: bool, act: &mut Option<Act>) {
        let indent = if row[0].place == Place::Sub { 30.0 } else { 10.0 };
        ui.add_space(indent);
        // look: counts the gaps, sets none
        let gaps = ui.spacing().item_spacing.x * (row.len() - 1) as f32;
        let room = ui.available_width() - gaps - 14.0;
        let wide = widths(ui, row, COLUMN - indent, room, de);
        // the fields without a width of their own share what is left
        let open = wide.iter().filter(|w| w.is_none()).count().max(1) as f32;
        let share = (room - wide.iter().flatten().sum::<f32>()) / open;
        // what does not fit beside the others goes on in the next line: a row that ran out of the window
        // would make the page wider for all rows below it
        let least: f32 = wide.iter().map(|w| w.unwrap_or(SHARE).min(room)).sum();
        let flow = egui::Layout::left_to_right(egui::Align::Center).with_main_wrap(least > room);
        ui.with_layout(flow, |ui| {
            for (n, c) in row.iter().enumerate() {
                let w = wide[n].unwrap_or(share.clamp(SHARE, if tall(c) { 2000.0 } else { 420.0 })).min(room);
                let (r, _) = ui.allocate_exact_size(vec2(w, self.height(ui, c, w, de)), Sense::hover());
                // a setting that cannot work here is greyed and says why under the mouse
                let why = confpages::limit(c.key, de);
                let on = why.is_none() && self.usable_in(row, n);
                let name = row[..n].iter().rev().map(|k| tr(de, k.de, k.en)).find(|t| !t.is_empty()).unwrap_or("");
                self.draw_kind(ui, cv, c, &Slot { r, id: (self.page, j + n), on, de, name }, act);
                if let Some(t) = why {
                    more::hint(ctl(ui, r, ("limit", j + n), Sense::hover(), egui::Role::Label, t), t);
                }
            }
        });
    }

    /// Texts without a setting of their own follow the control behind them in the row, or else the one before.
    fn usable_in(&self, row: &[Ctl], n: usize) -> bool {
        let lead = row[n..].iter().chain(row[..n].iter().rev()).find(|k| !k.key.is_empty());
        lead.is_none_or(|k| self.live(k).unwrap_or_else(|| usable(&self.set, k.key, k.on)))
    }

    fn height(&self, ui: &egui::Ui, c: &Ctl, w: f32, de: bool) -> f32 {
        match c.kind {
            Kind::Label => {
                let (s, font) = self.label_text(c, de);
                ui.painter().layout(s, font, Color32::PLACEHOLDER, w).size().y.max(22.0)
            }
            Kind::Frame if c.key == "automodus.rahmen" => self.rules_height(),
            _ if tall(c) => c.size as f32,
            _ => 24.0,
        }
    }

    /// One control, drawn as its kind says.
    fn draw_kind(&mut self, ui: &mut egui::Ui, cv: &Canvas, c: &Ctl, sl: &Slot, act: &mut Option<Act>) {
        match c.kind {
            Kind::Head => {}
            Kind::Check => self.ctl_check(ui, c, sl),
            Kind::Radio => self.ctl_radio(ui, c, sl),
            Kind::Push => self.ctl_button(ui, cv, c, sl, act),
            Kind::Combo => self.ctl_text_list(ui, c, sl),
            Kind::Drop => self.ctl_combo(ui, cv, c, sl),
            Kind::List => self.ctl_list(ui, cv, c, sl),
            Kind::Field => self.ctl_field(ui, c, sl),
            Kind::Label => self.ctl_label(ui, c, sl),
            Kind::Frame => self.ctl_frame(ui, cv, c, sl),
            Kind::Memo => self.ctl_memo(ui, cv, c, sl),
        }
    }

    fn ctl_check(&mut self, ui: &mut egui::Ui, c: &Ctl, sl: &Slot) {
        let mut v = self.val(c.key) == "1";
        if cell(ui, sl.r, sl.id, sl.on).checkbox(&mut v, tr(sl.de, c.de, c.en)).changed() {
            self.put(c.key, if v { "1" } else { "0" }.into());
        }
    }

    fn ctl_radio(&mut self, ui: &mut egui::Ui, c: &Ctl, sl: &Slot) {
        let picked = self.set.get(c.key) == c.val;
        if cell(ui, sl.r, sl.id, sl.on).radio(picked, tr(sl.de, c.de, c.en)).clicked() {
            self.set.set(c.key, c.val);
        }
    }

    fn ctl_button(&mut self, ui: &mut egui::Ui, cv: &Canvas, c: &Ctl, sl: &Slot, act: &mut Option<Act>) {
        let label = tr(sl.de, c.de, c.en);
        let mut ui = cell(ui, sl.r, sl.id, sl.on);
        if ui.add_sized(sl.r.size(), egui::Button::new(label)).clicked() && !self.push(c.key, sl.de) {
            let target = c.key.replacen("pick_", "", 1);
            match controls().find(|k| k.key == target && is_color(k)) {
                Some(k) => {
                    let now = parse_color(&self.val(k.key)).unwrap_or(cv.white);
                    self.mix = Some((k.key, now));
                }
                None => *act = Some(Act::Push(c.key)),
            }
        }
    }

    fn ctl_text_list(&mut self, ui: &mut egui::Ui, c: &Ctl, sl: &Slot) {
        // text field with a list of ready-made values; kept as the German entry, shown in the window's language
        let (from, to) = if sl.de { (c.items_de, c.items_de) } else { (c.items_de, c.items_en) };
        let mut s = swap(&self.val(c.key), from, to).to_string();
        let own = self.form_items(c.key);
        let list: Vec<&str> = own.as_ref().map_or(to.split('|').collect(), |o| o.iter().map(String::as_str).collect());
        let mut ui = cell(ui, sl.r, sl.id, sl.on);
        let field = egui::TextEdit::singleline(&mut s).char_limit(2000).align(egui::Align2::LEFT_CENTER);
        let field = ui.add_sized(vec2(sl.r.width() - 18.0, sl.r.height()), field);
        more::describe(&field, sl.name);
        let changed = field.changed();
        let b = ui.add_sized(vec2(17.0, sl.r.height()), egui::Button::new(""));
        b.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, sl.on, tr(sl.de, "Liste öffnen", "Open list")));
        chevron(ui.painter(), b.rect.center());
        let mut pick = None;
        egui::Popup::menu(&b).show(|ui| {
            look::menu_rows(ui, Some(b.rect), |ui| {
                for it in list.iter().filter(|it| !it.is_empty()) {
                    if ui.selectable_label(*it == s, *it).clicked() {
                        pick = Some(it.to_string());
                    }
                }
            })
        });
        if let Some(it) = pick {
            self.put(c.key, swap(&it, to, from).to_string());
        } else if changed {
            self.put(c.key, swap(&s, to, from).to_string());
        }
    }

    fn ctl_combo(&mut self, ui: &mut egui::Ui, cv: &Canvas, c: &Ctl, sl: &Slot) {
        let items = self.items(c, sl.de);
        let (color, v) = (is_color(c), self.val(c.key));
        let cur = if color && v.starts_with('#') { 17 } else { v.parse().unwrap_or(0) };
        let cur = cur.min(items.len() - 1);
        // nothing picked yet (the key to redefine)
        let shown = if v.is_empty() { "" } else { items[cur].trim() };
        let mut ui = cell(ui, sl.r, sl.id, sl.on);
        // look: the box fills its cell
        ui.spacing_mut().interact_size.y = sl.r.height() - 2.0;
        let mut pick = None;
        let combo = egui::ComboBox::from_id_salt(c.key)
            .width(sl.r.width())
            .height(320.0)
            .selected_text(shown)
            .wrap_mode(egui::TextWrapMode::Truncate)
            .icon(|ui, rect, _, _| chevron(ui.painter(), rect.center()))
            .show_ui(&mut ui, |ui| {
                for (n, it) in items.iter().enumerate() {
                    if ui.selectable_label(n == cur, it.as_str()).clicked() {
                        pick = Some(n);
                    }
                }
            });
        combo.response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::ComboBox, sl.on, shown));
        more::describe(&combo.response, sl.name);
        match pick {
            Some(17) if color => self.mix = Some((c.key, parse_color(&v).unwrap_or(cv.white))),
            Some(n) => self.put(c.key, n.to_string()),
            None => {}
        }
    }

    fn ctl_list(&mut self, ui: &mut egui::Ui, cv: &Canvas, c: &Ctl, sl: &Slot) {
        let r = sl.r;
        cv.p.rect(r, 0.0, cv.white, Stroke::new(1.0, more::pal().edge), StrokeKind::Inside);
        let cur = self.val(c.key).parse::<usize>().ok();
        let mut b = UiBuilder::new()
            .id_salt(sl.id)
            .max_rect(r.shrink(2.0))
            .layout(egui::Layout::top_down_justified(egui::Align::Min));
        if !sl.on {
            b = b.disabled();
        }
        let mut ui = ui.new_child(b);
        // look: the rows of a list touch each other
        (ui.spacing_mut().item_spacing.y, ui.spacing_mut().interact_size.y) = (0.0, 13.0);
        // look: the rows of a list touch each other
        ui.spacing_mut().button_padding = vec2(2.0, 0.0);
        let mut pick = None;
        let items = self.items(c, sl.de);
        if items.iter().all(String::is_empty) {
            ui.weak(tr(sl.de, "Noch keine Einträge.", "No entries yet."));
        }
        egui::ScrollArea::vertical().show(&mut ui, |ui| {
            for (n, it) in items.into_iter().enumerate().filter(|(_, it)| !it.is_empty()) {
                if ui.selectable_label(cur == Some(n), it).clicked() {
                    pick = Some(n);
                }
            }
        });
        if let Some(n) = pick {
            self.put(c.key, n.to_string());
        }
    }

    fn ctl_field(&mut self, ui: &mut egui::Ui, c: &Ctl, sl: &Slot) {
        let mut s = self.val(c.key);
        let field = egui::TextEdit::singleline(&mut s)
            .char_limit(2000)
            .align(egui::Align2::LEFT_CENTER)
            .hint_text(Win::form_hint(c.key, sl.de));
        let field = cell(ui, sl.r, sl.id, sl.on).add_sized(sl.r.size(), field);
        more::describe(&field, sl.name);
        if field.changed() {
            self.put(c.key, s);
        }
    }

    /// A text of the page, or what the program has to say in its place, with its font.
    fn label_text(&self, c: &Ctl, de: bool) -> (String, FontId) {
        let own =
            more::font_label(&self.set, c.key, de).or_else(|| arch::mem_label(&self.set, c.key).map(|s| (s, None)));
        match own {
            Some((s, font)) => (s, font.unwrap_or_else(small)),
            None => (tr(de, c.de, c.en).to_string(), small()),
        }
    }

    fn ctl_label(&mut self, ui: &mut egui::Ui, c: &Ctl, sl: &Slot) {
        let (s, font) = self.label_text(c, sl.de);
        let mut ui = cell(ui, sl.r, sl.id, sl.on);
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
        ui.label(egui::RichText::new(s).font(font));
    }

    /// The frames of the page: a sample, a symbol preview, or a plain frame.
    fn ctl_frame(&mut self, ui: &mut egui::Ui, cv: &Canvas, c: &Ctl, sl: &Slot) {
        let r = sl.r;
        match c.key {
            "farben.beispiel" => self.sample(cv.p, r, sl.de),
            "symbole.vorschau" => {
                cv.p.rect(r, 0.0, cv.white, cv.line, StrokeKind::Inside);
                icon(cv.p, Rect::from_center_size(r.center(), vec2(16.0, 16.0)), 24);
            }
            "modus.tabsymbol" => {
                cv.p.rect_stroke(r, 0.0, cv.line, StrokeKind::Inside);
                if let Some(n) = self.tab_icon().checked_sub(1) {
                    icon(cv.p, Rect::from_center_size(r.center(), vec2(16.0, 16.0)), n);
                }
            }
            _ => {
                cv.p.rect_stroke(r, 0.0, cv.line, StrokeKind::Inside);
                if c.key == "automodus.rahmen" {
                    self.rule_rows(ui, r, sl.de);
                }
            }
        }
    }

    fn ctl_memo(&mut self, ui: &mut egui::Ui, cv: &Canvas, c: &Ctl, sl: &Slot) {
        let r = sl.r;
        cv.p.rect(r, 0.0, cv.white, Stroke::new(1.0, more::pal().edge), StrokeKind::Inside);
        let mut s = self.set.get(c.key).to_string();
        let mut b = UiBuilder::new().id_salt(sl.id).max_rect(r.shrink(1.0));
        if !sl.on {
            b = b.disabled();
        }
        let mut ui = ui.new_child(b);
        let (mut changed, mut focus) = (false, false);
        egui::ScrollArea::vertical().show(&mut ui, |ui| {
            let field = egui::TextEdit::multiline(&mut s)
                .char_limit(8000)
                .frame(egui::Frame::NONE)
                .desired_width(r.width() - 20.0)
                .desired_rows(21);
            let te = ui.add(field);
            (changed, focus) = (te.changed(), te.has_focus());
        });
        if focus {
            // the frame is drawn here, not by the field
            cv.p.rect_stroke(r, 0.0, ui.visuals().selection.stroke, StrokeKind::Inside);
        }
        if changed {
            self.set.set(c.key, s);
        }
    }

    /// Help and the note at the left; OK, Cancel and Apply at the right.
    fn draw_buttons(&mut self, ui: &mut egui::Ui, de: bool, act: &mut Option<Act>) {
        let size = vec2(92.0, 26.0);
        ui.horizontal(|ui| {
            if ui.add(egui::Button::new(tr(de, "Hilfe", "Help")).min_size(size)).clicked() {
                self.note = tr(
                    de,
                    "Links die Seite wählen. OK übernimmt und schließt, Anwenden übernimmt sofort.",
                    "Pick a page at the left. OK applies and closes, Apply applies at once.",
                )
                .into();
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let apply = egui::Button::new(tr(de, "Anwenden", "Apply")).min_size(size);
                if ui.add_enabled(self.set != self.base, apply).clicked() {
                    *act = Some(Act::Apply);
                }
                if ui.add(egui::Button::new(tr(de, "Abbrechen", "Cancel")).min_size(size)).clicked() {
                    *act = Some(Act::Cancel);
                }
                // this button is drawn with the style of the context, not with that of the window
                let (ctx, theme) = (ui.ctx().clone(), ui.theme());
                let whole = ctx.style_of(theme);
                ctx.style_mut_of(theme, |s| more::grow(s, 1.0 / more::conf_scale().0));
                if look::main_button(ui, "OK").clicked() {
                    *act = Some(Act::Ok);
                }
                ctx.set_style_of(theme, whole);
                if !self.note.is_empty() {
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.add(egui::Label::new(&self.note).truncate()).tip(&self.note);
                    });
                }
            });
        });
    }

    /// The small list on the colours page, in the colours picked so far.
    fn sample(&self, p: &egui::Painter, r: Rect, de: bool) {
        let l = look(&self.set);
        let theme = self.set.on("farben.benutze_windows_thema") && l.cursor.is_none() && !l.inv_cursor;
        let (mark, plain) = (tr(de, "Markiert", "Selected"), "Text");
        let rows = [
            (mark, true, false),
            (mark, true, false),
            (plain, false, false),
            (plain, false, false),
            ("Cursor", false, true),
            (tr(de, "Markiert+Cursor", "Selected+cursor"), true, true),
        ];
        p.rect_filled(r, 0.0, l.back);
        let p = p.with_clip_rect(r);
        for (n, (name, marked, cursor)) in rows.into_iter().enumerate() {
            let h = (r.height() - 4.0) / 6.0;
            let row =
                Rect::from_min_size(r.min + vec2(0.0, 2.0 + n as f32 * h), vec2(r.width(), h)).shrink2(vec2(0.0, 1.0));
            let (fill, color) = row_colors(&l, n, marked, cursor && l.inv_cursor);
            p.rect_filled(row, 0.0, fill);
            if cursor && theme {
                p.rect(
                    row.shrink2(vec2(2.0, 0.0)),
                    0.0,
                    more::pal().hot,
                    Stroke::new(1.0, more::pal().hot_edge),
                    StrokeKind::Inside,
                );
            } else if cursor && !l.inv_cursor {
                let edge = Stroke::new(1.0, l.cursor.unwrap_or(rgb(96, 96, 96)));
                p.rect_stroke(row.shrink2(vec2(2.0, 0.0)), 0.0, edge, StrokeKind::Inside);
            }
            p.text(row.center() - vec2(0.0, 1.0), Align2::CENTER_CENTER, name, small(), color);
        }
    }
}

/// Where the second control of a row begins, seen from the left edge of the page.
const COLUMN: f32 = 250.0;
/// The least width of a field that shares what is left of its row.
const SHARE: f32 = 80.0;

/// Lists and fields of many lines: `size` is their height, and they take the width of the page.
fn tall(c: &Ctl) -> bool {
    matches!(c.kind, Kind::List | Kind::Memo) || matches!(c.key, "farben.beispiel" | "automodus.rahmen")
}

/// The width a control needs; `None` = what the row has left.
fn width(ui: &egui::Ui, c: &Ctl, de: bool) -> Option<f32> {
    let s = tr(de, c.de, c.en);
    let sp = ui.spacing();
    let extra = match c.kind {
        Kind::Label if s.is_empty() => return None,
        Kind::Label => 1.0,
        Kind::Check | Kind::Radio => sp.icon_width + sp.icon_spacing + 4.0,
        // look: measures a button
        Kind::Push => 2.0 * sp.button_padding.x + 12.0,
        Kind::Frame if !tall(c) => return Some(24.0),
        _ => return Some(c.size as f32).filter(|w| *w > 0.0 && !tall(c)),
    };
    Some((ui.painter().layout_no_wrap(s.into(), small(), Color32::PLACEHOLDER).size().x + extra).ceil())
}

/// The widths the controls of a row need; the first reaches at least to `column` where the second has to begin there.
fn widths(ui: &egui::Ui, row: &[Ctl], column: f32, room: f32, de: bool) -> Vec<Option<f32>> {
    let mut wide: Vec<Option<f32>> = row.iter().map(|c| width(ui, c, de)).collect();
    // what stands behind a text or a tick box begins at the same place in all rows
    let texts = |c: &Ctl| matches!(c.kind, Kind::Check | Kind::Radio);
    if row.len() > 1 && (row[0].kind == Kind::Label || !(texts(&row[1]) || row[0].kind == Kind::Push)) {
        // in a narrow window the text gives up the free room behind it, before the row runs out of the window
        let rest: f32 = wide[1..].iter().map(|w| w.unwrap_or(SHARE)).sum();
        wide[0] = wide[0].map(|w| w.max(column.min(room - rest)));
    }
    wide
}

/// A part of the window with a flow of its own.
fn area(ui: &mut egui::Ui, r: Rect, name: &str) -> egui::Ui {
    ui.new_child(UiBuilder::new().id_salt(name).max_rect(r).layout(egui::Layout::top_down(egui::Align::Min)))
}

/// What the window is drawn with: the painter and its colours.
struct Canvas<'a> {
    p: &'a egui::Painter,
    white: Color32,
    line: Stroke,
}

/// Where a control sits, its place in the page and whether it can be used.
struct Slot {
    r: Rect,
    id: (usize, usize),
    on: bool,
    de: bool,
    /// the text in front of it, for screen readers
    name: &'static str,
}

/// The toolkit's look for the window: white fields with a thin edge.
fn toolkit_look(ui: &mut egui::Ui, white: Color32) {
    for f in ui.style_mut().text_styles.values_mut() {
        *f = small();
    }
    ui.visuals_mut().text_edit_bg_color = Some(white);
}

/// Background and text colour of list row `n`.
pub fn row_colors(l: &Look, n: usize, marked: bool, bar: bool) -> (Color32, Color32) {
    let back = if n % 2 == 1 { l.back2 } else { l.back };
    match (bar, marked, l.inv_mark) {
        (true, false, _) => (l.cursor.unwrap_or(rgb(96, 96, 96)), l.cursor_text),
        (true, true, _) => (l.cursor.unwrap_or(rgb(96, 96, 96)), l.mark),
        (false, true, true) => (l.mark, back),
        (false, true, false) => (back, l.mark),
        (false, false, _) => (back, l.text),
    }
}

impl App {
    pub fn conf_open(&mut self, page: &str) {
        // language and hidden files have their own lines in the settings file; the window gets them as two more settings
        let mut s = self.set.clone();
        s.set(LANG, if self.de { "1" } else { "0" });
        s.set(HIDDEN, if self.hidden { "1" } else { "0" });
        keys::form_clear(&mut s);
        let mut win = Win::new(s, page_of(page));
        // the ignore list shows what its file holds
        let file = win.set.get("ignorier.datei").to_string();
        win.value_changed("ignorier.datei", &file);
        win.applied();
        let px = &self.panels[self.active].x;
        (win.sel[0], win.sel[1]) = (px.cols, px.vmode);
        self.dlg = Dlg::Options(Box::new(win));
    }

    /// OK or Apply: the window's copy becomes what the program works with.
    pub fn conf_apply(&mut self, set: &Settings) {
        let mut s = set.clone();
        self.settings_apply(&mut s);
        self.de = s.get(LANG) == "1";
        super::update::set_german(self.de);
        self.hidden = s.on(HIDDEN);
        s.set(LANG, "1");
        s.set(HIDDEN, "0");
        self.set = s;
        // what the window showed is what is kept from now on
        self.x.unsaved.clear();
        self.opts_changed();
        self.reload_keep();
        self.save_conf();
    }

    /// The settings were read or changed: everything that works from them gets the new values.
    pub fn opts_changed(&mut self) {
        self.opts = opts_of(&self.set, self.shot.is_some());
        oplog::log_set(self.opts.log.clone());
        #[cfg(all(unix, not(target_os = "macos")))]
        super::lnx::set_terminal(self.set.get("viewer.terminal"));
        tools::HOUR_OFF.store(self.opts.hour_diff, Ordering::Relaxed);
        self.settings_changed();
        let mut list = list_opts(&self.set);
        // what was found in files stays known
        list.looks = self.panels[0].list.looks.clone();
        let list = Arc::new(list);
        for p in self.panels.iter_mut().chain(self.tabs.iter_mut().flatten()) {
            p.list = list.clone();
            let limit = self.opts.hist_max;
            if p.hist.len() > limit {
                // Keep the current position when a smaller limit is applied mid-history.
                let start = (p.hist.len() - limit).min(p.hist_pos);
                p.hist.drain(..start);
                p.hist.truncate(limit);
                p.hist_pos -= start;
            }
        }
    }

    /// A button on one of the pages. Returns true when the window closes for it.
    pub fn conf_push(&mut self, win: &mut Win, key: &'static str) -> bool {
        let de = self.de;
        let (group, name) = key.split_once('.').unwrap_or((key, ""));
        let field = name.strip_prefix("pick_").map(|f| format!("{group}.{f}"));
        win.note.clear();
        if let Some(close) = self.push_in_program(win, key) {
            return close;
        }
        let pan = &self.panels[self.active];
        match key {
            "format.default" => {
                for d in DEFAULTS.iter().filter(|d| d.0.starts_with("format.")) {
                    win.set.set(d.0, d.1);
                }
            }
            "operation.verlauf" => win.page = page_of("verlauf"),
            "miniatur.datenbank_vorgabe" => {
                let i = slot("miniatur.datenbank").unwrap();
                win.set.set(DEFAULTS[i].0, DEFAULTS[i].1);
            }
            "verlauf.verlauf_loeschen" => {
                for p in self.panels.iter_mut().chain(self.tabs.iter_mut().flatten()) {
                    p.hist = vec![p.spot()];
                    p.hist_pos = 0;
                }
                self.cmd_hist.clear();
                // what was typed into the fields: searches, targets, addresses (the window has a copy of its own)
                self.set.drop_free("hist.");
                win.set.drop_free("hist.");
                self.clear_often(win, de);
                self.save_conf();
                win.note = tr(de, "Der Verlauf ist geleert.", "The history is cleared.").into();
            }
            "verlauf.verlauf_speichern" => {
                self.save_conf();
                win.note = tr(de, "Gespeichert.", "Saved.").into();
            }
            "ignorier.mit_pfad" | "ignorier.ohne_pfad" => add_ignored(win, pan, key.ends_with("mit_pfad")),
            "viewer.verknuepfungen" => {
                self.conf_apply(&win.set);
                self.todo.push(Cmd::Assoc);
                return true;
            }
            _ => match field.filter(|f| slot(f).is_some()) {
                // the file chooser starts where the field points, or in the folder of the active panel
                Some(f) => win.front = Some(confpages::Front::file(&f, win.set.get(&f), &pan.dir)),
                None => {
                    win.note = tr(
                        de,
                        "Dieser Knopf hat in Twin Panel noch keine Funktion.",
                        "This button does nothing in Twin Panel yet.",
                    )
                    .into()
                }
            },
        }
        false
    }
}

/// Adds the targets of the active panel to the list of ignored names, with their folder or without it.
fn add_ignored(win: &mut Win, pan: &Panel, with_path: bool) {
    let mut list = win.set.get("ignorier.liste").trim_end().to_string();
    for n in pan.targets() {
        if !list.is_empty() {
            list.push('\n');
        }
        list += &if with_path { pan.dir.at(&n).text() } else { n };
    }
    win.set.set("ignorier.liste", list);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::e2e::Rig;
    use egui::Role;

    #[test]
    fn tables_fit_together() {
        assert!(DEFAULTS.windows(2).all(|w| w[0].0 < w[1].0), "DEFAULTS must be sorted for the lookup");
        for (child, parent, _) in DEPS {
            assert!(controls().any(|c| c.key == *child), "{child}");
            assert!(parent.is_empty() || slot(parent).is_some(), "{parent}");
        }
        // every control that holds a value has a default, and the other way round
        for c in controls().filter(|c| !c.key.is_empty() && !matches!(c.kind, Kind::Push | Kind::Frame | Kind::Label)) {
            assert!(slot(c.key).is_some(), "{}", c.key);
        }
        for d in DEFAULTS {
            assert!(controls().any(|c| c.key == d.0), "{}", d.0);
        }
        assert!(opts(&Settings::default()) == Opts::default());
    }

    #[test]
    fn saved_values_are_checked() {
        let mut s = Settings::default();
        for (k, v) in [
            ("layout.buttonbar", "2"),
            ("ansicht.sortieren_von_verzeichnissen", "2"),
            ("format.groesse_liste", "10"),
            ("farben.text", "18"),
            ("farben.text", "#12345"),
            ("farben.andere_farbe", "40=3"),
            ("no.such.key", "1"),
            ("layout.buttonbar", "1"),
        ] {
            s.load(k, v);
            assert!(s.lines().is_empty(), "{k}={v}");
        }
        s.load("layout.buttonbar", "0");
        s.load("format.groesse_liste", "9");
        s.load("farben.text", "#102030");
        s.load("farben.hinter", "10");
        s.load("farben.andere_farbe", "21=#00ff00,1=3");
        s.load("ignorier.liste", "*.bak\tthumbs.db");
        assert!(!s.on("layout.buttonbar"));
        assert_eq!(s.num("format.groesse_liste", 0, 9), 9);
        assert_eq!(s.color("farben.text"), Some(rgb(16, 32, 48)));
        assert_eq!(s.color("farben.hinter"), Some(rgb(255, 0, 0)));
        assert_eq!(s.other(21), Some(rgb(0, 255, 0)));
        assert_eq!(s.other(1), Some(rgb(0, 128, 0)));
        assert_eq!(s.other(2), None);
        assert_eq!(s.get("ignorier.liste"), "*.bak\nthumbs.db");
        assert!(s.lines().contains(&("ignorier.liste", "*.bak\tthumbs.db".to_string())));
        // a number that is not one falls back to the default
        s.set("ansicht.kurz_breite", "wide");
        assert_eq!(s.num("ansicht.kurz_breite", 20, 2000), 200);
        // back at the default nothing is kept
        s.set("layout.buttonbar", "1");
        assert!(!s.lines().iter().any(|l| l.0 == "layout.buttonbar"));
    }

    #[test]
    fn greyed_controls_follow_their_switch() {
        let mut s = Settings::default();
        assert!(!usable(&s, "kopieren.kompat_laufwerke", false));
        s.set("kopieren.standard_kopiermethode_benut", "0");
        assert!(usable(&s, "kopieren.klein_selbes", false));
        assert!(!usable(&s, "kopieren.kompat_laufwerke", false));
        s.set("kopieren.kompatibilitaetsmodus_fuer_f", "1");
        assert!(usable(&s, "kopieren.kompat_laufwerke", false));
        assert!(!usable(&s, OTHER, false));
        s.set("farben.andere", "1");
        assert!(usable(&s, OTHER, false));
        // with nothing changed the table says what can be used
        let d = Settings::default();
        for c in controls().filter(|c| !c.key.is_empty() && !DEPS.iter().any(|d| d.0 == c.key && d.1.is_empty())) {
            assert_eq!(usable(&d, c.key, c.on), c.on, "{}", c.key);
        }
    }

    fn open(r: &mut Rig, page: &str) {
        r.app.conf_open(page);
        r.settle();
    }

    /// The window is drawn bigger as a whole: inside of it everything keeps the size it has with a normal font.
    #[test]
    fn a_big_font_makes_the_controls_bigger_once() {
        let mut r = Rig::plain("conf-font", &[]);
        let mut high = vec![];
        for dpi in ["96", "154"] {
            r.dpi(dpi);
            open(&mut r, "layout");
            let button = |name| r.find(Role::Button, name, 0).unwrap().1.height().round();
            high.push((button("OK"), button("Abbrechen")));
        }
        assert_eq!(high[0], high[1]);
    }

    #[test]
    fn the_rows_end_within_a_narrow_window() {
        let mut r = Rig::plain("conf-narrow", &[]);
        r.size = vec2(700.0, 500.0);
        for (page, last) in [("farben", "Mischen..."), ("diverses", "Vorhandene...")] {
            open(&mut r, page);
            let all = r.all(Role::Button, last);
            assert!(!all.is_empty(), "{page}");
            let edge = r.ctx.memory(|m| m.area_rect(egui::Id::unique("options"))).unwrap().right();
            assert!(all.iter().all(|b| b.1.right() < edge), "{page}: {all:?}, the window ends at {edge}");
        }
    }

    #[test]
    fn a_long_list_does_not_lie_over_the_buttons() {
        let mut r = Rig::plain("conf-over", &[]);
        r.size = vec2(700.0, 500.0);
        open(&mut r, "ignorier");
        let ok = r.find(Role::Button, "OK", 0).unwrap().1;
        let screen = Rect::from_min_size(egui::Pos2::ZERO, r.size);
        let input = egui::RawInput { screen_rect: Some(screen), ..Default::default() };
        let (app, frame) = (&mut r.app, &mut r.frame);
        let mut out = r.ctx.run_ui(input, |ui| eframe::App::ui(app, ui, frame));
        out.textures_delta.clear();
        let rects = out.shapes.iter().filter_map(|s| match &s.shape {
            egui::Shape::Rect(q) => Some((q.rect, s.clip_rect)),
            _ => None,
        });
        let rects: Vec<_> = rects.collect();
        // the settings come after the shade over the main window; the list is higher than it has room for
        let shade = rects.iter().rposition(|q| q.0 == screen).unwrap();
        let high = rects[shade + 1..].iter().filter(|q| q.0.height() > 200.0 && q.0.bottom() > ok.top());
        let seen: Vec<Rect> = high.map(|q| q.0.intersect(q.1)).collect();
        assert!(!seen.is_empty() && seen.iter().all(|r| r.bottom() < ok.top()), "{ok:?}: {seen:?}");
    }

    #[test]
    fn a_row_too_wide_for_the_window_goes_on_in_the_next_line() {
        let mut r = Rig::plain("conf-wrap", &[]);
        r.dpi("192");
        for (page, last) in [("spalten", "Löschen"), ("modus", "Ansicht löschen..."), ("log", "Suchen...")] {
            open(&mut r, page);
            let edge = r.ctx.memory(|m| m.area_rect(egui::Id::unique("options"))).unwrap().right();
            // greyed buttons count as well
            let mut all = r.nodes.iter().filter(|n| n.1.role() == Role::Button && crate::e2e::words(&n.1) == last);
            let right = all.next_back().unwrap().1.bounds().unwrap().x1 as f32;
            assert!(right < edge, "{page}: {last} ends at {right}, the window at {edge}");
        }
    }
}
