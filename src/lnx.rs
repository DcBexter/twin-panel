//! The Linux system layer: terminals, programs that start on their own, the text editor, mounts, drives
//! and the desktop folder. Windows and macOS keep their own versions in sys.rs and fsops.rs.
#![cfg(all(unix, not(target_os = "macos")))]

use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Terminal emulators we know, with the flag that comes before the command line ("" = the program takes it as it is).
const TERMINALS: [(&str, &str); 9] = [
    ("xdg-terminal-exec", ""),
    ("gnome-terminal", "--"),
    ("konsole", "-e"),
    ("xfce4-terminal", "-x"),
    ("kitty", ""),
    ("alacritty", "-e"),
    ("foot", ""),
    ("xterm", "-e"),
    ("x-terminal-emulator", "-e"),
];

/// Libraries a window program links against; a program without any of them is a console program.
const GUI_LIBS: [&[u8]; 9] =
    [b"libX11", b"libxcb", b"libwayland", b"libgtk", b"libQt", b"libGL", b"libSDL", b"libEGL", b"libvulkan"];

/// File systems of the kernel and of the system, which no drive list shows.
const PSEUDO: [&str; 22] = [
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
];

/// The first program on PATH called `name`.
pub fn on_path(name: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?).map(|d| d.join(name)).find(|f| f.is_file())
}

fn no_terminal() -> io::Error {
    io::Error::new(
        io::ErrorKind::NotFound,
        "Kein Terminal gefunden, bitte $TERMINAL setzen / No terminal found, please set $TERMINAL",
    )
}

/// The terminal for command lines: $TERMINAL first, then the known emulators; with the flag that introduces the command.
pub fn terminal() -> Option<(PathBuf, &'static str)> {
    let mut names: Vec<(String, &'static str)> = Vec::new();
    if let Some(t) = std::env::var("TERMINAL").ok().map(|t| t.trim().to_string()).filter(|t| !t.is_empty()) {
        // a program not in the known list gets the common "-e"
        let flag = TERMINALS.iter().find(|(n, _)| *n == t).map_or("-e", |(_, f)| *f);
        names.push((t, flag));
    }
    names.extend(TERMINALS.iter().map(|(n, f)| (n.to_string(), *f)));
    names.into_iter().find_map(|(n, flag)| on_path(&n).map(|p| (p, flag)))
}

/// A command that runs `line` (a shell command line, quoted already) in a terminal window in `dir`.
/// The window stays open afterwards, as the console does for the Windows `cmd /K`.
pub fn terminal_keep(dir: &Path, line: &str) -> io::Result<Command> {
    let (prog, flag) = terminal().ok_or_else(no_terminal)?;
    let mut c = Command::new(prog);
    if !flag.is_empty() {
        c.arg(flag);
    }
    c.args(["sh", "-c"]).arg(format!("{line}; exec sh")).current_dir(dir);
    Ok(c)
}

/// A terminal window that opens in `dir`.
pub fn terminal_in(dir: &Path) -> io::Result<()> {
    let (prog, _) = terminal().ok_or_else(no_terminal)?;
    Command::new(prog).current_dir(dir).spawn().map(|_| ())
}

/// Scripts and console programs run in a terminal, so their output stays visible; desktop programs start on their own.
/// ponytail: the GUI test looks for library names in the first 8 MiB of the file, not in the parsed ELF header.
fn in_terminal(path: &Path) -> io::Result<bool> {
    let mut head = Vec::new();
    fs::File::open(path)?.take(8 << 20).read_to_end(&mut head)?;
    if head.starts_with(b"#!") {
        return Ok(true);
    }
    Ok(!GUI_LIBS.iter().any(|lib| head.windows(lib.len()).any(|w| w == *lib)))
}

/// Starts a program of the file system from the cursor (Enter): in a terminal when it is a script or a console program.
pub fn run_program(dir: &Path, path: &Path) -> io::Result<()> {
    if !in_terminal(path)? {
        return Command::new(path).current_dir(dir).spawn().map(|_| ());
    }
    let name = path.to_str().ok_or_else(|| io::Error::other("file name is not UTF-8"))?;
    let line = format!("'{}'", name.replace('\'', "'\\''"));
    terminal_keep(dir, &line)?.spawn().map(|_| ())
}

/// The folders of the desktop entries: the user's first, then the system's (XDG base directory spec).
fn desktop_dirs() -> Vec<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    let data = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).filter(|p| p.is_absolute());
    let mut v = vec![data.unwrap_or_else(|| home.join(".local/share")).join("applications")];
    let system = std::env::var("XDG_DATA_DIRS").ok().filter(|s| !s.is_empty());
    let system = system.unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    v.extend(system.split(':').filter(|d| !d.is_empty()).map(|d| PathBuf::from(d).join("applications")));
    v
}

/// The command that opens `path` in the default program for text/plain (F4 without a set editor).
/// None when the system has no such program; the caller then uses the generic opener.
pub fn text_editor(path: &Path) -> Option<Command> {
    let out = Command::new("xdg-mime").args(["query", "default", "text/plain"]).output().ok()?;
    let id = String::from_utf8_lossy(&out.stdout).trim().to_string();
    // the id names a file in the folders below; a path or a dot-dot in it is no desktop entry
    if id.is_empty() || id.contains(['/', '\\']) || id.contains("..") {
        return None;
    }
    let entry = desktop_dirs().into_iter().map(|d| d.join(&id)).find(|f| f.is_file())?;
    on_path("gio")?;
    let mut c = Command::new("gio");
    c.arg("launch").arg(entry).arg(path);
    Some(c)
}

/// A mounted file system: where it is, what it came from, and its type.
#[derive(Debug, PartialEq)]
pub struct Mount {
    pub dir: PathBuf,
    pub source: String,
    pub fs: String,
}

/// Mountinfo writes spaces, tabs, newlines and backslashes as octal escapes such as `\040`.
fn unescape(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let oct = b.get(i + 1..i + 4).filter(|d| d.iter().all(|c| (b'0'..=b'7').contains(c)));
        match (b[i], oct) {
            (b'\\', Some(d)) => {
                out.push(d.iter().fold(0u8, |v, c| v * 8 + (c - b'0')));
                i += 4;
            }
            _ => {
                out.push(b[i]);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The mounts of /proc/self/mountinfo, without the pseudo file systems and the snap images.
pub fn parse_mountinfo(text: &str) -> Vec<Mount> {
    let mut out: Vec<Mount> = Vec::new();
    for line in text.lines() {
        // id parent major:minor root mountpoint options [optional fields] - fstype source superoptions
        let Some((head, tail)) = line.split_once(" - ") else { continue };
        let Some(mp) = head.split(' ').nth(4) else { continue };
        let mut t = tail.split(' ');
        let fs_type = t.next().unwrap_or_default();
        let source = unescape(t.next().unwrap_or_default());
        let dir = PathBuf::from(unescape(mp));
        let system = dir.starts_with("/snap") || dir.starts_with("/var/lib/snapd") || dir.starts_with("/proc");
        if PSEUDO.contains(&fs_type) || fs_type == "squashfs" || system || out.iter().any(|m| m.dir == dir) {
            continue;
        }
        out.push(Mount { dir, source, fs: fs_type.to_string() });
    }
    out
}

/// The mounts now, as the drive list shows them (gvfs mounts included, they are FUSE mounts).
pub fn mounts() -> Vec<Mount> {
    parse_mountinfo(&fs::read_to_string("/proc/self/mountinfo").unwrap_or_default())
}

/// The mount a path lies on (the deepest one).
fn mount_of(path: &Path) -> Option<Mount> {
    mounts().into_iter().filter(|m| path.starts_with(&m.dir)).max_by_key(|m| m.dir.as_os_str().len())
}

/// The label of the file system on a device, from /dev/disk/by-label.
fn label_of(source: &str) -> String {
    let Ok(dev) = fs::canonicalize(source) else { return String::new() };
    let Ok(rd) = fs::read_dir("/dev/disk/by-label") else { return String::new() };
    rd.flatten()
        .find(|e| fs::canonicalize(e.path()).is_ok_and(|t| t == dev))
        .map(|e| e.file_name().to_string_lossy().replace("\\x20", " "))
        .unwrap_or_default()
}

/// The volume label of the drive a path is on; empty when the file system has none.
pub fn volume_label(path: &Path) -> String {
    mount_of(path).map(|m| label_of(&m.source)).unwrap_or_default()
}

/// Whether the drive a path is on is removable, and whether it is an optical drive (sr*),
/// from the kernel's /sys/block tree.
pub fn device_kind(path: &Path) -> (bool, bool) {
    let Some(m) = mount_of(path) else { return (false, false) };
    let Some(name) = m.source.strip_prefix("/dev/").map(str::to_string) else { return (false, false) };
    let optical = name.starts_with("sr");
    // a partition's flag lives in its disk's folder
    let disk =
        fs::canonicalize(format!("/sys/class/block/{name}")).ok().and_then(|p| p.parent().map(Path::to_path_buf));
    let removable = disk.is_some_and(|d| fs::read_to_string(d.join("removable")).is_ok_and(|s| s.trim() == "1"));
    (removable, optical)
}

/// A block device that is not mounted, so the drive list can offer to mount it.
#[derive(Clone, Debug, PartialEq)]
pub struct Block {
    pub dev: String,
    pub label: String,
    pub size: u64,
    pub removable: bool,
}

fn flag(v: Option<&serde_json::Value>) -> bool {
    v.is_some_and(|v| v.as_bool() == Some(true) || v.as_str() == Some("1"))
}

fn size(v: Option<&serde_json::Value>) -> u64 {
    v.and_then(|v| v.as_u64().or_else(|| v.as_str()?.parse().ok())).unwrap_or(0)
}

/// Partitions and file systems of the `lsblk -J -b` output that have no mount point.
pub fn parse_lsblk(json: &str) -> Vec<Block> {
    fn walk(nodes: &[serde_json::Value], out: &mut Vec<Block>) {
        for n in nodes {
            let text = |k: &str| n.get(k).and_then(|v| v.as_str()).unwrap_or_default();
            let mounted = n.get("mountpoint").is_some_and(|m| !m.is_null())
                || n.get("mountpoints").and_then(|m| m.as_array()).is_some_and(|a| a.iter().any(|m| !m.is_null()));
            let kids = n.get("children").and_then(|c| c.as_array()).map(Vec::as_slice).unwrap_or_default();
            if let Some(kids) = n.get("children").and_then(|c| c.as_array()) {
                walk(kids, out);
            }
            // a disk with partitions is no drive itself; swap and LVM containers are not drives either
            let fs = text("fstype");
            if mounted || fs.is_empty() || fs == "swap" || !kids.is_empty() || text("type") == "lvm" {
                continue;
            }
            out.push(Block {
                dev: text("path").to_string(),
                label: text("label").to_string(),
                size: size(n.get("size")),
                removable: flag(n.get("rm")),
            });
        }
    }
    let mut out = Vec::new();
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(json) {
        if let Some(devs) = v.get("blockdevices").and_then(|d| d.as_array()) {
            walk(devs, &mut out);
        }
    }
    out
}

/// The unmounted partitions and file systems, from lsblk.
pub fn unmounted() -> Vec<Block> {
    let out = Command::new("lsblk").args(["-J", "-b", "-o", "PATH,LABEL,SIZE,RM,TYPE,FSTYPE,MOUNTPOINT"]).output();
    out.map(|o| parse_lsblk(&String::from_utf8_lossy(&o.stdout))).unwrap_or_default()
}

/// Runs udisksctl with a device node as the argument; its message is the result, its error text the failure.
fn udisks(args: &[&str], dev: &str) -> io::Result<String> {
    if !dev.starts_with("/dev/") {
        return Err(io::Error::other(format!("{dev}: not a device")));
    }
    let out = Command::new("udisksctl")
        .args(args)
        .args(["-b", dev])
        .output()
        .map_err(|e| io::Error::new(e.kind(), format!("udisksctl: {e} (install udisks2)")))?;
    let text = String::from_utf8_lossy(if out.status.success() { &out.stdout } else { &out.stderr });
    if out.status.success() {
        Ok(text.trim().to_string())
    } else {
        Err(io::Error::other(text.trim().trim_start_matches("Error: ").to_string()))
    }
}

/// Mounts a block device and returns the folder it is now in (udisksctl prints "Mounted /dev/x at /media/...").
pub fn mount_block(dev: &str) -> io::Result<PathBuf> {
    let msg = udisks(&["mount"], dev)?;
    let at = msg.rsplit_once(" at ").map(|(_, p)| p.trim_end_matches('.')).unwrap_or_default();
    Ok(PathBuf::from(at))
}

/// Unmounts the drive a path lies on and, when `eject` is set, powers it off.
pub fn unmount(path: &Path, eject: bool) -> io::Result<()> {
    let m = mount_of(path).ok_or_else(|| io::Error::other("not a mounted drive"))?;
    udisks(&["unmount"], &m.source)?;
    if eject {
        udisks(&["power-off"], &m.source)?;
    }
    Ok(())
}

/// The desktop folder of the user, under its localized name; None when xdg-user-dirs does not set one.
pub fn desktop_dir() -> Option<PathBuf> {
    let out = Command::new("xdg-user-dir").arg("DESKTOP").output().ok()?;
    let p = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    // without a setting xdg-user-dir answers with the home folder itself
    let home = PathBuf::from(std::env::var_os("HOME")?);
    (p.is_dir() && p != home).then_some(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mountinfo_skips_pseudo_systems_and_unescapes() {
        let text = "24 1 8:1 / / rw - ext4 /dev/sda1 rw\n\
                    25 24 0:6 / /proc rw - proc proc rw\n\
                    26 24 8:17 / /media/me/My\\040Stick rw,nosuid - vfat /dev/sdb1 rw\n\
                    27 24 0:40 / /run/user/1000/gvfs rw - fuse.gvfsd-fuse gvfsd-fuse rw\n\
                    28 24 7:1 / /snap/core/1 ro - squashfs /dev/loop1 ro\n";
        let m = parse_mountinfo(text);
        let dirs: Vec<String> = m.iter().map(|m| m.dir.display().to_string()).collect();
        assert_eq!(dirs, ["/", "/media/me/My Stick", "/run/user/1000/gvfs"]);
        assert_eq!(m[1].source, "/dev/sdb1");
    }

    #[test]
    fn lsblk_lists_only_unmounted_file_systems() {
        let json = r#"{"blockdevices":[
            {"path":"/dev/sdb","size":"8000","rm":true,"type":"disk","fstype":null,"mountpoint":null,
             "children":[{"path":"/dev/sdb1","label":"STICK","size":"7000","rm":"1","type":"part","fstype":"vfat","mountpoint":null}]},
            {"path":"/dev/sda1","size":4000,"rm":false,"type":"part","fstype":"ext4","mountpoint":"/"},
            {"path":"/dev/sdc2","size":2000,"rm":false,"type":"part","fstype":"swap","mountpoint":null}]}"#;
        let b = parse_lsblk(json);
        assert_eq!(b, [Block { dev: "/dev/sdb1".into(), label: "STICK".into(), size: 7000, removable: true }]);
    }
}
