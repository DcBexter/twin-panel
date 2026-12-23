//! Passwords in the keyring of the desktop, through `secret-tool` (libsecret). A password goes through a pipe, never into
//! a command line; the settings hold only the number it is kept under. Every call may wait for the person to unlock the
//! keyring, so all of them belong into the background.
#![cfg(all(unix, not(target_os = "macos")))]

use super::lnx;
use std::io::{self, Write};
use std::process::{Command, Stdio};

/// What stands in front of the number in the settings.
pub const PREFIX: &str = "ring:";

/// Whether this desktop has the program for it.
pub fn here() -> bool {
    program().is_some()
}

#[cfg(test)]
thread_local!(pub static FAKE: std::cell::RefCell<Option<std::path::PathBuf>> = const { std::cell::RefCell::new(None) });

fn program() -> Option<std::path::PathBuf> {
    // the tests never touch the person's keyring
    #[cfg(test)]
    return FAKE.with(|f| f.borrow().clone());
    #[cfg(not(test))]
    lnx::on_path("secret-tool")
}

/// A new number for a password.
pub fn number() -> String {
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    format!("{PREFIX}{:x}", t.as_nanos())
}

/// One entry of the keyring: the program to ask, the number, and what the password is for. A password comes back only
/// for the same target, so that nobody sends it elsewhere by changing the address in the settings.
pub struct Slot(std::path::PathBuf, [String; 6]);

/// None = this desktop has no keyring.
pub fn slot(number: &str, target: &str) -> Option<Slot> {
    let words = ["application", "twin-panel", "number", number, "target", target].map(String::from);
    program().map(|p| Slot(p, words))
}

impl Slot {
    pub fn store(&self, label: &str, secret: &str) -> io::Result<()> {
        let mut c = Command::new(&self.0);
        c.args(["store", &format!("--label={label}")]).args(&self.1);
        let mut child = c.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn()?;
        let _ = child.stdin.take().map(|mut i| i.write_all(secret.as_bytes()));
        let out = child.wait_with_output()?;
        if out.status.success() {
            return Ok(());
        }
        Err(io::Error::other(String::from_utf8_lossy(&out.stderr).trim().to_string()))
    }

    pub fn load(&self) -> Option<String> {
        let out = Command::new(&self.0).arg("lookup").args(&self.1).stdin(Stdio::null()).output().ok()?;
        let s = String::from_utf8(out.stdout).ok()?;
        Some(s.strip_suffix('\n').unwrap_or(&s).to_string()).filter(|s| out.status.success() && !s.is_empty())
    }
}

/// Takes a password out of the keyring; nobody waits for it.
pub fn forget(number: &str) {
    if let Some(p) = program() {
        let _ = lnx::start(Command::new(p).args(["clear", "application", "twin-panel", "number", number]));
    }
}

/// A made-up keyring in the folder `dir`: a script with the calls of the real program.
#[cfg(test)]
pub fn fake(dir: &std::path::Path) {
    use std::os::unix::fs::PermissionsExt;
    let script = "#!/bin/sh\nd=$(dirname \"$0\")/ring; mkdir -p \"$d\"; act=$1; shift\n\
                  [ $act = store ] && shift\nf=\"$d/$(echo \"$*\" | tr '/ ' '__')\"\n\
                  if [ $act = store ]; then cat > \"$f\"; else cat \"$f\"; fi\n";
    std::fs::create_dir_all(dir).unwrap();
    let p = dir.join("secret-tool");
    std::fs::write(&p, script).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    FAKE.with(|f| *f.borrow_mut() = Some(p));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_password_comes_back_for_its_target_only() {
        let t = tempfile::tempdir().unwrap();
        assert!(!here() && slot("ring:1", "x").is_none());
        fake(t.path());
        let s = slot("ring:1", "ftp://me@a.example:21").unwrap();
        s.store("a", "pass-ä \"$x\"").unwrap();
        assert_eq!(s.load().as_deref(), Some("pass-ä \"$x\""));
        assert_eq!(slot("ring:1", "ftp://me@b.example:21").unwrap().load(), None);
        FAKE.with(|f| *f.borrow_mut() = None);
    }
}
