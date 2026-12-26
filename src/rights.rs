//! Rights and owners of files as Linux has them: reading them for the list, and the part of the attributes window that
//! changes them.
#![cfg(all(unix, not(target_os = "macos")))]

use super::{egui, form, tr};
use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::{CStr, CString};
use std::io;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;

/// A question to the user database by number or by name; the answer goes through `take`.
fn passwd(id: Result<u32, &str>) -> Option<(u32, String)> {
    let mut buf = vec![0 as libc::c_char; 16 << 10];
    let mut found = std::ptr::null_mut();
    // SAFETY: a zeroed record is valid, the buffer has the length given, and the strings in the record lie in it
    unsafe {
        let mut rec: libc::passwd = std::mem::zeroed();
        let (r, p, n) = (&mut rec, buf.as_mut_ptr(), buf.len());
        match id {
            Ok(id) => libc::getpwuid_r(id, r, p, n, &mut found),
            Err(name) => libc::getpwnam_r(CString::new(name).ok()?.as_ptr(), r, p, n, &mut found),
        };
        (!found.is_null()).then(|| (rec.pw_uid, CStr::from_ptr(rec.pw_name).to_string_lossy().into_owned()))
    }
}

/// The same for groups.
fn group(id: Result<u32, &str>) -> Option<(u32, String)> {
    // a group brings all its members along
    let mut buf = vec![0 as libc::c_char; 256 << 10];
    let mut found = std::ptr::null_mut();
    // SAFETY: as above
    unsafe {
        let mut rec: libc::group = std::mem::zeroed();
        let (r, p, n) = (&mut rec, buf.as_mut_ptr(), buf.len());
        match id {
            Ok(id) => libc::getgrgid_r(id, r, p, n, &mut found),
            Err(name) => libc::getgrnam_r(CString::new(name).ok()?.as_ptr(), r, p, n, &mut found),
        };
        (!found.is_null()).then(|| (rec.gr_gid, CStr::from_ptr(rec.gr_name).to_string_lossy().into_owned()))
    }
}

/// The number of the user called `name`.
pub fn user(name: &str) -> Option<u32> {
    passwd(Err(name)).map(|u| u.0)
}

/// The name of a user (`grp` false) or a group; the number when nobody has it.
pub fn name_of(grp: bool, id: u32) -> String {
    thread_local!(static KNOWN: RefCell<HashMap<(bool, u32), String>> = RefCell::default());
    KNOWN.with(|k| {
        let ask = || if grp { group(Ok(id)) } else { passwd(Ok(id)) }.map_or_else(|| id.to_string(), |f| f.1);
        k.borrow_mut().entry((grp, id)).or_insert_with(ask).clone()
    })
}

/// What the properties say about a file besides its size and date: owner, kind, room on the disk, target of a link.
pub fn facts(path: &Path, link: &str, de: bool) -> String {
    let Ok(m) = std::fs::metadata(path) else { return String::new() };
    let mut s = format!("  {} : {}\n\n", name_of(false, m.uid()), name_of(true, m.gid()));
    if !link.is_empty() {
        s += &format!("{} {link}\n", tr(de, "Link auf:", "Link to:"));
    }
    s += &format!("{} {}\n", tr(de, "Typ:", "Type:"), super::sys::type_name(path));
    if m.is_file() {
        let room = super::mech::thousands(m.blocks() * 512, &super::locale::sys_fmt());
        s += &format!("{} {room} Bytes\n", tr(de, "Belegt auf dem Datenträger:", "Room on the disk:"));
    }
    if let Some(t) = m.created().ok().and_then(|t| jiff::ZonedDateTime::try_from(t).ok()) {
        s += &format!("{} {}", tr(de, "Angelegt:", "Created:"), t.strftime("%d.%m.%Y %H:%M"));
    }
    s.trim_end().to_string()
}

/// The number behind a typed name or number; None = nothing typed.
fn id_of(grp: bool, name: &str) -> io::Result<Option<u32>> {
    let name = name.trim();
    if name.is_empty() {
        return Ok(None);
    }
    let known = if grp { group(Err(name)) } else { passwd(Err(name)) }.map(|f| f.0).or_else(|| name.parse().ok());
    let bad = || format!("Nicht bekannt: / Not known: \"{name}\"");
    known.map(Some).ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, bad()))
}

/// What is to change on each file.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Change {
    pub set: u32,
    pub clear: u32,
    /// "run" is set on folders only, where it means "enter"
    pub enter_only: bool,
    pub owner: Option<u32>,
    pub group: Option<u32>,
}

impl Change {
    pub fn is_none(&self) -> bool {
        *self == Change { enter_only: self.enter_only, ..Default::default() }
    }

    /// The change as one word for the administrator's helper.
    pub fn encode(&self) -> String {
        let id = |i: Option<u32>| i.map(|i| i.to_string()).unwrap_or_default();
        format!("{:o}:{:o}:{}:{}:{}", self.set, self.clear, self.enter_only as u8, id(self.owner), id(self.group))
    }

    pub fn decode(s: &str) -> Option<Change> {
        let p: Vec<&str> = s.split(':').collect();
        let [set, clear, enter, owner, group] = p[..] else { return None };
        let bits = |s: &str| u32::from_str_radix(s, 8).ok().filter(|b| *b <= 0o7777);
        let id = |s: &str| if s.is_empty() { Some(None) } else { s.parse().ok().map(Some) };
        let (set, clear) = (bits(set)?, bits(clear)?);
        Some(Change { set, clear, enter_only: enter == "1", owner: id(owner)?, group: id(group)? })
    }

    fn mode(&self, old: u32, dir: bool) -> u32 {
        let set = if self.enter_only && !dir { self.set & !0o111 } else { self.set };
        (old & 0o7777 & !self.clear) | set
    }

    /// Changes one file. The owner goes first: a new owner takes the special rights away.
    pub fn apply(&self, path: &Path) -> io::Result<()> {
        if self.owner.is_some() || self.group.is_some() {
            std::os::unix::fs::chown(path, self.owner, self.group)?;
        }
        if self.set | self.clear == 0 {
            return Ok(());
        }
        let md = std::fs::metadata(path)?;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(self.mode(md.mode(), md.is_dir())))
    }
}

/// The fields of the attributes window.
#[derive(Clone, Default)]
pub struct Fields {
    /// from the highest bit to the lowest: the three special rights, then read, write, run of owner, group, others
    bits: [Option<bool>; 12],
    octal: String,
    pub enter_only: bool,
    pub owner: String,
    pub group: String,
    /// what a single chosen file has now, to read
    now: String,
}

impl Fields {
    pub fn new(paths: &[std::path::PathBuf]) -> Fields {
        let [one] = paths else { return Fields::default() };
        let now = std::fs::metadata(one).map(|m| {
            let mode = m.mode();
            let text = super::fsops::mode_text(mode);
            format!("{text} ({:03o})  {} : {}", mode & 0o7777, name_of(false, m.uid()), name_of(true, m.gid()))
        });
        Fields { now: now.unwrap_or_default(), ..Default::default() }
    }

    /// Takes over what a file has.
    pub fn from(&mut self, path: &Path) {
        if let Ok(md) = std::fs::metadata(path) {
            self.put_mode(md.mode());
            (self.owner, self.group) = (name_of(false, md.uid()), name_of(true, md.gid()));
        }
    }

    fn put_mode(&mut self, mode: u32) {
        self.bits = std::array::from_fn(|i| Some(mode >> (11 - i) & 1 == 1));
        self.octal = format!("{:03o}", mode & 0o7777);
    }

    pub fn change(&self) -> io::Result<Change> {
        let mask = |want: bool| {
            self.bits.iter().enumerate().filter(|b| *b.1 == Some(want)).fold(0, |m, (i, _)| m | 1 << (11 - i))
        };
        let (set, clear) = (mask(true), mask(false));
        let (owner, group) = (id_of(false, &self.owner)?, id_of(true, &self.group)?);
        Ok(Change { set, clear, enter_only: self.enter_only, owner, group })
    }

    /// The fields as text, for the saved presets.
    pub fn encode(&self) -> String {
        let bit = |b: &Option<bool>| b.map_or('-', |on| if on { '1' } else { '0' });
        let bits: String = self.bits.iter().map(bit).collect();
        format!("{bits}|{}|{}|{}", self.enter_only as u8, self.owner, self.group)
    }

    pub fn decode(&mut self, s: &str) {
        let mut p = s.split('|');
        for (b, c) in self.bits.iter_mut().zip(p.next().unwrap_or_default().chars()) {
            *b = [('1', true), ('0', false)].iter().find(|x| x.0 == c).map(|x| x.1);
        }
        self.enter_only = p.next() == Some("1");
        self.owner = p.next().unwrap_or_default().into();
        self.group = p.next().unwrap_or_default().into();
        self.boxes_changed();
    }

    /// The number follows the boxes; it is empty while one of them is grey.
    fn boxes_changed(&mut self) {
        let all: Option<u32> = self.bits.iter().try_fold(0, |m, b| b.map(|on| m << 1 | on as u32));
        self.octal = all.map(|m| format!("{m:03o}")).unwrap_or_default();
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, de: bool, sub: bool) {
        ui.strong(tr(de, "Rechte und Besitzer", "Rights and owner"));
        if !self.now.is_empty() {
            ui.label(format!("{} {}", tr(de, "Jetzt:", "Now:"), self.now));
        }
        if self.boxes(ui, de) {
            self.boxes_changed();
        }
        ui.horizontal(|ui| {
            ui.label(tr(de, "Als Zahl:", "As a number:"));
            let field = egui::TextEdit::singleline(&mut self.octal).char_limit(4).desired_width(50.0);
            if ui.add(field).changed() {
                if let Ok(m) = u32::from_str_radix(&self.octal, 8) {
                    let typed = self.octal.clone();
                    self.put_mode(m);
                    self.octal = typed;
                }
            }
            if sub {
                let text = tr(de, "„ausführen“ nur bei Ordnern setzen", "Set \"run\" on folders only");
                ui.checkbox(&mut self.enter_only, text);
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr(de, "Besitzer:", "Owner:"));
            ui.add(egui::TextEdit::singleline(&mut self.owner).desired_width(110.0));
            ui.label(tr(de, "Gruppe:", "Group:"));
            ui.add(egui::TextEdit::singleline(&mut self.group).desired_width(110.0));
        });
    }

    /// The tick boxes of the rights; true when one was clicked.
    fn boxes(&mut self, ui: &mut egui::Ui, de: bool) -> bool {
        let mut hit = false;
        egui::Grid::new("rights").num_columns(4).show(ui, |ui| {
            let who = [("Besitzer", "Owner"), ("Gruppe", "Group"), ("Andere", "Others")];
            for (row, (d, e)) in who.into_iter().enumerate() {
                ui.label(tr(de, d, e));
                let what = [("lesen", "read"), ("schreiben", "write"), ("ausführen", "run")];
                for (col, (d, e)) in what.into_iter().enumerate() {
                    hit |= form::tri(ui, &mut self.bits[3 + row * 3 + col], tr(de, d, e)).clicked();
                }
                ui.end_row();
            }
            ui.label(tr(de, "Besonderes", "Special"));
            for (i, name) in ["setuid", "setgid", "sticky"].into_iter().enumerate() {
                hit |= form::tri(ui, &mut self.bits[i], name).clicked();
            }
            ui.end_row();
        });
        hit
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boxes_number_and_names() {
        let mut f = Fields::default();
        assert!(f.change().unwrap().is_none());
        f.put_mode(0o100644);
        assert_eq!((f.octal.as_str(), f.change().unwrap().set, f.change().unwrap().clear), ("644", 0o644, 0o7133));
        f.bits[3 + 2] = Some(true);
        f.boxes_changed();
        assert_eq!(f.octal, "744");
        f.bits[11] = None;
        f.boxes_changed();
        (f.owner, f.group, f.enter_only) = ("root".into(), "0".into(), true);
        assert_eq!(f.octal, "");
        let c = f.change().unwrap();
        assert_eq!((c.owner, c.group), (Some(0), Some(0)));
        assert_eq!((Change::decode(&c.encode()), Change::decode("1:2:3")), (Some(c), None));
        // grey stays, "run" goes to folders only
        assert_eq!((c.mode(0o100001, false), c.mode(0o40000, true)), (0o645, 0o744));
        let mut g = Fields::default();
        g.decode(&f.encode());
        assert_eq!((g.bits, g.owner.as_str(), g.enter_only), (f.bits, "root", true));
        f.owner = "nobody-of-that-name".into();
        assert!(f.change().is_err());
        assert_eq!((name_of(false, 0).as_str(), name_of(true, 4_000_000_000).as_str()), ("root", "4000000000"));
    }
}
