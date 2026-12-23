//! The drives on Linux: what is mounted, what could be, their names, and mounting, unmounting and ejecting.
#![cfg(all(unix, not(target_os = "macos")))]

use super::{egui, form, fsops, tr, App, Out};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

/// File systems of the kernel and of images, which no drive list shows.
const PSEUDO: [&str; 26] = [
    "proc",
    "sysfs",
    "devtmpfs",
    "devpts",
    "cgroup",
    "cgroup2",
    "pstore",
    "securityfs",
    "debugfs",
    "tracefs",
    "configfs",
    "fusectl",
    "mqueue",
    "hugetlbfs",
    "bpf",
    "autofs",
    "binfmt_misc",
    "nsfs",
    "rpc_pipefs",
    "efivarfs",
    "selinuxfs",
    "tmpfs",
    "ramfs",
    "overlay",
    "squashfs",
    "fuse.portal",
];

/// Folders whose mounts belong to the system.
const SYSTEM: [&str; 7] = ["/boot", "/efi", "/proc", "/sys", "/dev", "/snap", "/var/lib"];

/// File systems on another computer: asking them for anything can take long.
const NET: [&str; 6] = ["nfs", "nfs4", "cifs", "smb3", "fuse.sshfs", "fuse.rclone"];

/// A mounted file system: where it is, what it came from, and its type.
#[derive(Clone, Debug, PartialEq)]
pub struct Mount {
    pub dir: PathBuf,
    pub source: String,
    pub fs: String,
}

/// The kernel writes blanks, tabs, line ends and backslashes as `\040`.
fn unescape(s: &str) -> PathBuf {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let oct = b.get(i + 1..i + 4).filter(|d| b[i] == b'\\' && d.iter().all(|c| (b'0'..=b'7').contains(c)));
        match oct {
            Some(d) => {
                out.push(d.iter().fold(0u8, |v, c| v.wrapping_mul(8).wrapping_add(c - b'0')));
                i += 4;
            }
            None => {
                out.push(b[i]);
                i += 1;
            }
        }
    }
    PathBuf::from(<std::ffi::OsString as std::os::unix::ffi::OsStringExt>::from_vec(out))
}

/// The mounts of /proc/self/mountinfo, without those of the kernel. A later mount on the same folder hides the first.
fn parse_mountinfo(text: &str) -> Vec<Mount> {
    let mut out: Vec<Mount> = Vec::new();
    for line in text.lines() {
        // id parent major:minor root mountpoint options [optional fields] - fstype source superoptions
        let Some((head, tail)) = line.split_once(" - ") else { continue };
        let (Some(dir), mut t) = (head.split(' ').nth(4).map(unescape), tail.split(' ')) else { continue };
        let fs = t.next().unwrap_or_default().to_string();
        let source = unescape(t.next().unwrap_or_default()).to_string_lossy().into_owned();
        out.retain(|m| m.dir != dir);
        out.push(Mount { dir, source, fs });
    }
    out
}

fn all_mounts() -> Vec<Mount> {
    parse_mountinfo(&fs::read_to_string("/proc/self/mountinfo").unwrap_or_default())
}

/// Whether a mount is a drive for people.
fn shown(m: &Mount) -> bool {
    let system =
        SYSTEM.iter().any(|s| m.dir.starts_with(s)) || (m.dir.starts_with("/run") && !m.dir.starts_with("/run/media"));
    m.dir == Path::new("/") || !(PSEUDO.contains(&m.fs.as_str()) || system)
}

/// The folders of the drives, network shares of the desktop (gvfs) included.
pub fn drives() -> Vec<PathBuf> {
    let mut v = vec![PathBuf::from("/")];
    v.extend(fsops::home());
    for m in all_mounts() {
        if m.fs == "fuse.gvfsd-fuse" {
            v.extend(fs::read_dir(&m.dir).into_iter().flatten().flatten().map(|e| e.path()));
        } else if shown(&m) && !v.contains(&m.dir) && (NET.contains(&m.fs.as_str()) || m.dir.is_dir()) {
            // a mounted single file is no drive; a server that does not answer is not asked
            v.push(m.dir);
        }
    }
    v
}

/// The mount a path lies on (the deepest one).
fn mount_of(path: &Path) -> Option<Mount> {
    all_mounts().into_iter().filter(|m| path.starts_with(&m.dir)).max_by_key(|m| m.dir.as_os_str().len())
}

/// The folder of the drive a path is on.
pub fn root_of(path: &Path) -> PathBuf {
    if share_of(path).is_some() {
        share_root(path)
    } else {
        mount_of(path).map_or_else(|| "/".into(), |m| m.dir)
    }
}

/// The share of the desktop a path lies on: "smb-share:server=nas,share=photos".
fn share_of(path: &Path) -> Option<String> {
    let mut parts = path.components().map(|c| c.as_os_str().to_string_lossy());
    parts.find(|p| p == "gvfs")?;
    parts.next().map(|p| p.into_owned()).filter(|p| p.contains(':'))
}

/// What a share is called for people: "photos (nas)".
fn share_name(share: &str) -> String {
    let get = |k: &str| {
        let v = share.split([',', ':']).find_map(|p| p.strip_prefix(k)?.strip_prefix('='))?;
        super::clip::from_uri(&format!("file:///{v}")).map(|p| p.to_string_lossy().trim_start_matches('/').to_string())
    };
    match (get("share"), get("host").or_else(|| get("server"))) {
        (Some(s), Some(h)) => format!("{s} ({h})"),
        (_, Some(h)) => h,
        _ => share.to_string(),
    }
}

/// The name of a network share for the drive buttons; None for all other folders.
pub fn share_label(dir: &Path) -> Option<String> {
    share_of(dir).map(|s| share_name(&s))
}

/// Whether a drive of the list lies on another computer.
pub fn is_share(dir: &Path) -> bool {
    share_of(dir).is_some() || mount_of(dir).is_some_and(|m| shown(&m) && NET.contains(&m.fs.as_str()))
}

/// The label of the file system on a device, from /dev/disk/by-label.
fn label_of(source: &str) -> String {
    let Ok(dev) = fs::canonicalize(source) else { return String::new() };
    let hit = fs::read_dir("/dev/disk/by-label").into_iter().flatten().flatten();
    let hit = hit.into_iter().find(|e| fs::canonicalize(e.path()).is_ok_and(|t| t == dev));
    hit.map(|e| unhex(&e.file_name().to_string_lossy())).unwrap_or_default()
}

/// The names in /dev/disk have "\x20" for a blank and the like.
fn unhex(s: &str) -> String {
    let mut out = Vec::new();
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        let hex = b.get(i..i + 4).filter(|h| h.starts_with(b"\\x")).and_then(|h| std::str::from_utf8(&h[2..]).ok());
        match hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
            Some(v) => {
                out.push(v);
                i += 4;
            }
            None => {
                out.push(b[i]);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The name of the drive a path is on; empty when it has none.
pub fn volume_label(path: &Path) -> String {
    share_label(path).or_else(|| Some(label_of(&mount_of(path)?.source))).unwrap_or_default()
}

/// What the drive list says behind a folder: its name, unless the folder is called like that.
pub fn note(dir: &Path) -> String {
    let label = volume_label(dir);
    let same = dir.file_name().is_some_and(|n| n.to_string_lossy() == label);
    if label.is_empty() || same || Some(dir) == fsops::home().as_deref() {
        String::new()
    } else {
        format!("  {label}")
    }
}

/// The disk a device belongs to, as its folder below /sys.
fn disk_of(source: &str) -> Option<PathBuf> {
    let dev = fs::canonicalize(source).ok()?;
    let sys = fs::canonicalize(Path::new("/sys/class/block").join(dev.file_name()?)).ok()?;
    // a partition lies in the folder of its disk
    if sys.join("partition").exists() {
        sys.parent().map(Path::to_path_buf)
    } else {
        Some(sys)
    }
}

/// Whether a drive can be taken out: the kernel says so, or it hangs on USB (a hard disk in a case).
fn hot(disk: &Path) -> bool {
    let flag = fs::read_to_string(disk.join("removable")).is_ok_and(|s| s.trim() == "1");
    flag || disk.to_string_lossy().contains("/usb")
}

/// Whether the drive a path is on is removable, and whether it is one for discs.
pub fn device_kind(path: &Path) -> (bool, bool) {
    let Some(m) = mount_of(path) else { return (false, false) };
    let optical = m.source.starts_with("/dev/sr");
    (!optical && disk_of(&m.source).is_some_and(|d| hot(&d)), optical)
}

/// A drive that is there but not mounted.
#[derive(Clone, Debug, PartialEq)]
pub struct Block {
    pub dev: String,
    pub label: String,
    pub size: u64,
    /// encrypted: it asks for a password first
    pub locked: bool,
}

/// The drives without a mount in what `lsblk -J -b` prints.
fn parse_lsblk(json: &str) -> Vec<Block> {
    fn walk(n: &serde_json::Value, out: &mut Vec<Block>) {
        let text = |k: &str| n[k].as_str().unwrap_or_default().to_string();
        let kids = n["children"].as_array().map(Vec::as_slice).unwrap_or_default();
        kids.iter().for_each(|k| walk(k, out));
        let fs = text("fstype");
        let part_of_more = ["", "swap", "LVM2_member", "linux_raid_member", "zfs_member"].contains(&fs.as_str());
        // the start partition of the system is none of people's drives
        let system = text("parttypename") == "EFI System";
        if kids.is_empty() && n["mountpoint"].is_null() && !part_of_more && !system && text("path").starts_with("/dev/")
        {
            // old versions print numbers as text
            let size = n["size"].as_u64().or_else(|| n["size"].as_str()?.parse().ok()).unwrap_or(0);
            out.push(Block { dev: text("path"), label: text("label"), size, locked: fs == "crypto_LUKS" });
        }
    }
    let mut out = Vec::new();
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(json) {
        v["blockdevices"].as_array().into_iter().flatten().for_each(|n| walk(n, &mut out));
    }
    out
}

/// The drives without a mount as last seen. They are looked up in a thread, at most every 3 seconds.
pub fn unmounted() -> Vec<Block> {
    static SEEN: Mutex<(Option<Instant>, Vec<Block>)> = Mutex::new((None, Vec::new()));
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    // the tests do not look at the drives of the computer
    if !cfg!(test) && seen.0.is_none_or(|t| t.elapsed() > Duration::from_secs(3)) {
        seen.0 = Some(Instant::now());
        std::thread::spawn(|| {
            let cols = "PATH,LABEL,SIZE,FSTYPE,MOUNTPOINT,PARTTYPENAME";
            let run = |cols: &str| Command::new("lsblk").args(["-J", "-b", "-o", cols]).output();
            // versions before 2.35 do not know the last column
            let ok = |c: &str| run(c).ok().filter(|o| o.status.success());
            if let Some(o) = ok(cols).or_else(|| ok("PATH,LABEL,SIZE,FSTYPE,MOUNTPOINT")) {
                let list = parse_lsblk(&String::from_utf8_lossy(&o.stdout));
                SEEN.lock().unwrap_or_else(|e| e.into_inner()).1 = list;
            }
        });
    }
    seen.1.clone()
}

/// Runs a helper program; what it printed is the result, its error text the failure.
fn run(prog: &str, args: &[&str]) -> io::Result<String> {
    run_with(prog, args, None)
}

/// The same, with a text on the standard input.
fn run_with(prog: &str, args: &[&str], input: Option<&str>) -> io::Result<String> {
    use std::process::Stdio;
    let mut c = Command::new(prog);
    // English answers: they are read below
    c.args(args).env("LC_ALL", "C.UTF-8").env("LANGUAGE", "C").stdout(Stdio::piped()).stderr(Stdio::piped());
    let child = c.stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() }).spawn();
    let out = child.and_then(|mut child| {
        if let (Some(text), Some(mut pipe)) = (input, child.stdin.take()) {
            // a program that ended early says why below
            let _ = io::Write::write_all(&mut pipe, text.as_bytes());
        }
        child.wait_with_output()
    });
    let out = out.map_err(|e| match e.kind() {
        io::ErrorKind::NotFound => {
            io::Error::new(e.kind(), format!("\"{prog}\" ist nicht installiert. / \"{prog}\" is not installed."))
        }
        _ => e,
    })?;
    let text = |b: &[u8]| String::from_utf8_lossy(b).trim().to_string();
    if out.status.success() {
        Ok(text(&out.stdout))
    } else {
        // "Error mounting /dev/sdb1: GDBus.Error:org.freedesktop...: what went wrong"
        let e = text(&out.stderr);
        Err(io::Error::other(e.rsplit_once("GDBus.Error:").map_or(e.as_str(), |(_, s)| s).to_string()))
    }
}

/// Mounts a device; the folder is where the system says it is now.
fn mount(dev: &str) -> io::Result<PathBuf> {
    let said = run("udisksctl", &["mount", "-b", dev])?;
    place_in(&said).ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, said))
}

/// The folder in "Mounted /dev/sdb1 at /run/media/me/Stick"; older versions end the line with a full stop.
fn place_in(said: &str) -> Option<PathBuf> {
    let at = said.split_once(" at ")?.1;
    let short = at.strip_suffix('.').filter(|_| !Path::new(at).is_dir());
    Some(PathBuf::from(short.unwrap_or(at)))
}

/// Opens an encrypted drive and mounts what is in it. The passphrase goes through a pipe.
fn unlock(dev: &str, phrase: &str) -> io::Result<PathBuf> {
    let said = run_with("udisksctl", &["unlock", "-b", dev, "--key-file", "/dev/stdin"], Some(phrase))?;
    // "Unlocked /dev/sdb3 as /dev/dm-0."
    let inner = said.rsplit_once(" as ").map(|x| x.1.trim_end_matches('.'));
    mount(inner.ok_or_else(|| io::Error::other(said.clone()))?)
}

/// Unmounts the drive `dir` lies on. With `eject` all of its disk goes and can be taken out.
fn unmount(dir: &Path, eject: bool) -> io::Result<()> {
    let m = mount_of(dir).ok_or(io::ErrorKind::NotFound)?;
    if share_of(dir).is_some() || !m.source.starts_with("/dev/") {
        return run("gio", &["mount", "-u", &root_of(dir).to_string_lossy()]).map(|_| ());
    }
    if !eject {
        return run("udisksctl", &["unmount", "-b", &m.source]).map(|_| ());
    }
    let disk = disk_of(&m.source);
    for o in all_mounts().iter().filter(|o| o.source.starts_with("/dev/") && disk_of(&o.source) == disk) {
        run("udisksctl", &["unmount", "-b", &o.source])?;
    }
    if m.source.starts_with("/dev/sr") {
        run("eject", &[&m.source]).map(|_| ())
    } else {
        run("udisksctl", &["power-off", "-b", &m.source]).map(|_| ())
    }
}

/// The folder of the share a path below gvfs lies on.
fn share_root(path: &Path) -> PathBuf {
    let up = path.ancestors().find(|a| a.parent().and_then(Path::file_name).is_some_and(|n| n == "gvfs"));
    up.unwrap_or(path).to_path_buf()
}

/// Gives the drive a path is on another name.
pub fn set_label(path: &Path, name: &str) -> io::Result<()> {
    let m = mount_of(path).ok_or(io::ErrorKind::NotFound)?;
    let dev = fs::canonicalize(&m.source)?;
    let Some(dev) = dev.strip_prefix("/dev").ok().and_then(Path::to_str) else {
        return Err(io::ErrorKind::Unsupported.into());
    };
    let object = format!("/org/freedesktop/UDisks2/block_devices/{}", bus_name(dev));
    let to =
        ["org.freedesktop.UDisks2", &object, "org.freedesktop.UDisks2.Filesystem", "SetLabel", "sa{sv}", name, "0"];
    // "--": a name may begin with a minus
    run("busctl", &[&["--", "call"], &to[..]].concat()).map(|_| ())
}

/// A device name as udisks writes it: all but letters and digits as "_2d".
fn bus_name(dev: &str) -> String {
    dev.bytes().map(|b| if b.is_ascii_alphanumeric() { (b as char).to_string() } else { format!("_{b:02x}") }).collect()
}

/// Asks for the passphrase of an encrypted drive.
struct Unlock {
    i: usize,
    dev: String,
    phrase: Zeroizing<String>,
}

impl form::Tool for Unlock {
    fn show(&mut self, app: &mut App, ctx: &egui::Context, enter: bool) -> bool {
        let de = app.de;
        let (mut ok, mut cancel) = (enter, false);
        let title = tr(de, "Verschlüsseltes Laufwerk", "Encrypted drive");
        let closed = form::window(ctx, "unlock", title, 340.0, |ui| {
            ui.label(format!("{} {}", tr(de, "Passwort für", "Passphrase for"), self.dev));
            let field = egui::TextEdit::singleline(&mut *self.phrase).password(true).desired_width(320.0);
            ui.add(field).request_focus();
            ui.horizontal(|ui| {
                ok |= ui.button("   OK   ").clicked();
                cancel = ui.button(tr(de, "Abbrechen", "Cancel")).clicked();
            });
        });
        if ok && !self.phrase.is_empty() {
            let (dev, phrase) = (self.dev.clone(), std::mem::take(&mut self.phrase));
            app.disk_open(self.i, move || unlock(&dev, &phrase));
            return false;
        }
        !closed && !cancel
    }
}

impl App {
    /// Mounts a drive of the list and shows it in panel `i`.
    pub fn disk_mount(&mut self, i: usize, b: Block) {
        if b.locked {
            return self.tool(Unlock { i, dev: b.dev, phrase: Zeroizing::default() });
        }
        self.disk_open(i, move || mount(&b.dev));
    }

    fn disk_open(&mut self, i: usize, how: impl FnOnce() -> io::Result<PathBuf> + Send + 'static) {
        let title = tr(self.de, "Laufwerk einbinden", "Mount drive");
        self.spawn(title, move |_, _| match how() {
            Ok(dir) => Out::Then(Box::new(move |app: &mut App| {
                app.reload_keep();
                app.go = Some((i, dir));
            })),
            Err(e) => Out::Err(e.to_string()),
        });
    }

    /// Unmounts or ejects the drive of a folder. Panels and tabs on it leave first: an open folder would hold it.
    pub fn disk_unmount(&mut self, dir: &Path, eject: bool) {
        let (de, home) = (self.de, fsops::home().unwrap_or_else(|| "/".into()));
        let root = root_of(dir);
        for i in 0..2 {
            if self.panels[i].dir.starts_with(&root) {
                self.goto(i, home.clone(), None, None);
            }
        }
        let dir = dir.to_path_buf();
        let title = if eject { tr(de, "Auswerfen", "Eject") } else { tr(de, "Aushängen", "Unmount") };
        self.spawn(title, move |_, _| match unmount(&dir, eject) {
            Ok(()) => {
                let text = tr(de, "Das Laufwerk ist ausgehängt:", "The drive is unmounted:");
                let safe = tr(de, "Das Laufwerk kann jetzt entfernt werden:", "The drive can be removed now:");
                Out::Msg(title.into(), format!("{}\n{}", if eject { safe } else { text }, root.display()), true)
            }
            Err(e) => Out::Err(e.to_string()),
        });
    }

    /// Whether the drive of a folder can be let go from the drive list.
    pub fn disk_can_go(dir: &Path) -> bool {
        // never the disk the system runs from
        is_share(dir)
            || mount_of(dir).is_some_and(|m| shown(&m) && m.dir != Path::new("/") && device_kind(dir) != (false, false))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mounts_of_people_only() {
        let text = "24 1 8:1 / / rw - ext4 /dev/sda1 rw\n\
                    25 24 0:6 / /proc rw - proc proc rw\n\
                    26 24 8:17 / /media/me/My\\040Stick rw,nosuid - vfat /dev/sdb1 rw\n\
                    27 24 0:40 / /run/user/1000/gvfs rw - fuse.gvfsd-fuse gvfsd-fuse rw\n\
                    28 24 7:1 / /snap/core/1 ro - squashfs /dev/loop1 ro\n\
                    29 24 8:2 / /boot/efi rw - vfat /dev/sda2 rw\n\
                    30 24 8:33 / /run/media/me/Disk rw shared:1 - ext4 /dev/sdc1 rw\n\
                    31 24 0:50 / /mnt/nas rw - nfs4 nas:/x rw\n";
        let all = parse_mountinfo(text);
        assert_eq!(all.len(), 8);
        let dirs: Vec<String> = all.iter().filter(|m| shown(m)).map(|m| m.dir.display().to_string()).collect();
        assert_eq!(dirs, ["/", "/media/me/My Stick", "/run/media/me/Disk", "/mnt/nas"]);
        assert_eq!(all[2].source, "/dev/sdb1");
    }

    #[test]
    fn drives_that_could_be_mounted() {
        let json = r#"{"blockdevices":[
            {"path":"/dev/sdb","size":"8000","fstype":null,"mountpoint":null,"children":[
             {"path":"/dev/sdb1","label":"STICK","size":"7000","fstype":"vfat","mountpoint":null},
             {"path":"/dev/sdb2","label":null,"size":10,"fstype":"vfat","mountpoint":null,"parttypename":"EFI System"},
             {"path":"/dev/sdb3","label":null,"size":20,"fstype":"crypto_LUKS","mountpoint":null}]},
            {"path":"/dev/sda1","size":4000,"fstype":"ext4","mountpoint":"/"},
            {"path":"/dev/sda3","size":4000,"fstype":"LVM2_member","mountpoint":null},
            {"path":"/dev/sdc2","size":2000,"fstype":"swap","mountpoint":null}]}"#;
        let b = |dev: &str, label: &str, size, locked| Block { dev: dev.into(), label: label.into(), size, locked };
        assert_eq!(parse_lsblk(json), [b("/dev/sdb1", "STICK", 7000, false), b("/dev/sdb3", "", 20, true)]);
        assert!(parse_lsblk("lsblk: error").is_empty());
    }

    #[test]
    fn answers_of_udisks() {
        let at = |s: &str| place_in(s).unwrap();
        assert_eq!(at("Mounted /dev/sdb1 at /run/media/me/My Stick"), Path::new("/run/media/me/My Stick"));
        assert_eq!(at("Mounted /dev/sdb1 at /no/such/place."), Path::new("/no/such/place"));
        assert_eq!(run_with("cat", &[], Some("a b")).unwrap(), "a b");
        assert!(run("no-such-program", &[]).is_err());
    }

    #[test]
    fn names_for_people() {
        let share = |p: &str| share_of(Path::new(p)).map(|s| share_name(&s));
        let nas = "/run/user/1000/gvfs/smb-share:server=nas,share=my%20photos/2024";
        assert_eq!(share(nas).as_deref(), Some("my photos (nas)"));
        assert_eq!(share("/run/user/1000/gvfs/sftp:host=box,user=me").as_deref(), Some("box"));
        assert_eq!(share("/home/me/gvfs/x"), None);
        assert_eq!(share_root(Path::new(nas)), Path::new("/run/user/1000/gvfs/smb-share:server=nas,share=my%20photos"));
        assert_eq!((unhex("My\\x20Stick"), bus_name("mapper/a-1")), ("My Stick".into(), "mapper_2fa_2d1".into()));
    }
}
