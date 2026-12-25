//! The search program that keeps a list of all files: plocate on Linux, Everything on the others.
use super::{sys, Path, PathBuf};
#[cfg(all(unix, not(target_os = "macos")))]
use crate::raw::Raw;

/// What the box for the fast search is called.
pub const FAST: &str = if cfg!(all(unix, not(target_os = "macos"))) { "plocate" } else { "'Everything'" };

/// Everything below `root` in the list of `plocate`. An error sends the search the usual way: the list does not know
/// the folder, or its name means a pattern.
/// ponytail: files newer than the list (it is made once a day) are not in it
#[cfg(all(unix, not(target_os = "macos")))]
pub fn located(prog: &Path, root: &Path) -> std::io::Result<Vec<u8>> {
    let text = root.text();
    if text.contains(['*', '?', '[', '\\', '\n']) {
        return Err(std::io::ErrorKind::InvalidInput.into());
    }
    let mut c = std::process::Command::new(prog);
    c.arg("--").arg(crate::raw::path(&format!("{}/", text.trim_end_matches('/'))));
    sys::output(&mut c).map(String::into_bytes).and_then(|t| match t.is_empty() {
        true => Err(std::io::ErrorKind::NotFound.into()),
        false => Ok(t),
    })
}

/// The search program's command line tool, where it is installed.
#[cfg(all(unix, not(target_os = "macos")))]
pub fn es_exe() -> Option<PathBuf> {
    crate::lnx::on_path("plocate")
}

/// The search program's command line tool, where it is installed.
#[cfg(any(windows, target_os = "macos"))]
pub fn es_exe() -> Option<PathBuf> {
    let name = if cfg!(windows) { "es.exe" } else { "es" };
    let path = std::env::var_os("PATH").unwrap_or_default();
    let beside = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf));
    let fixed = ["C:\\Program Files\\Everything", "C:\\Program Files (x86)\\Everything"].map(PathBuf::from);
    std::env::split_paths(&path)
        .chain(beside)
        .chain(fixed.into_iter().filter(|_| cfg!(windows)))
        .map(|d| d.join(name))
        .find(|p| p.is_file())
}

/// A folder's size as the search program knows it: the sizes of all files below it.
pub fn es_size(es: &Path, dir: &Path) -> Option<u64> {
    // plocate knows names only
    if cfg!(all(unix, not(target_os = "macos"))) {
        return None;
    }
    let mut c = std::process::Command::new(es);
    c.arg("-path").arg(dir).args(["/a-d", "-get-total-size"]);
    sys::output(&mut c).ok()?.parse().ok()
}
