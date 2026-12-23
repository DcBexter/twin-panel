//! Arguments the program takes when it starts: folders for the panels, a second copy, another settings file.
//! The switches are those of Total Commander (`/L=`, `/R=`, `/N`, `/I=`), with `--` in front as well; a
//! plain folder name opens in the left panel.
use std::path::PathBuf;
use std::sync::OnceLock;

/// The settings file named by `/I=`; set once at the start, before the settings are read.
pub static SETTINGS: OnceLock<PathBuf> = OnceLock::new();

#[derive(Debug, Default, PartialEq)]
pub struct Start {
    pub left: Option<PathBuf>,
    pub right: Option<PathBuf>,
    /// `/N`: a new window even when one is open and the settings want only one
    pub new_copy: bool,
    /// `/I=`: the settings file to use instead of the usual one
    pub settings: Option<PathBuf>,
}

/// The program's own switches with a value in the next argument: their value is not a folder.
const OWN: [&str; 5] = ["--search", "--screenshot", "--settings", "--set", "--run"];

/// What the arguments ask for. Arguments the program does not know are skipped.
pub fn parse(args: &[String]) -> Start {
    let mut s = Start::default();
    let mut skip = false;
    for a in args.iter().skip(1) {
        if std::mem::take(&mut skip) {
            continue;
        }
        if OWN.contains(&a.as_str()) {
            skip = true;
            continue;
        }
        // "/x" is a switch only when it is one: "/home/me" is a folder
        let switch = a.strip_prefix("--").or_else(|| a.strip_prefix('/')).filter(|x| is_switch(x));
        match switch {
            Some(x) => {
                let (k, v) = (x.to_ascii_uppercase(), value(&x[x.len().min(2)..]));
                match k.as_str() {
                    "N" => s.new_copy = true,
                    _ if k.starts_with("L=") => s.left = Some(v),
                    _ if k.starts_with("R=") => s.right = Some(v),
                    _ => s.settings = Some(v),
                }
            }
            None if PathBuf::from(a).is_dir() => s.left = Some(PathBuf::from(a)),
            None => {}
        }
    }
    s
}

/// The switches this program takes: N, L=, R= and I=, in any letter case.
fn is_switch(x: &str) -> bool {
    let k = x.to_ascii_uppercase();
    k == "N" || ["L=", "R=", "I="].iter().any(|p| k.starts_with(p))
}

/// Folders for the panels as the arguments ask; a folder that does not exist stays as it is.
pub fn apply(app: &mut super::App, s: &Start) {
    if let Some(d) = s.left.clone().filter(|d| d.is_dir()) {
        app.goto(0, d, None, None);
    }
    if let Some(d) = s.right.clone().filter(|d| d.is_dir()) {
        app.goto(1, d, None, None);
    }
}

/// A value after a switch: quotes do not belong to the name.
fn value(v: &str) -> PathBuf {
    PathBuf::from(v.trim().trim_matches('"'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(v: &[&str]) -> Vec<String> {
        std::iter::once("twin-panel").chain(v.iter().copied()).map(String::from).collect()
    }

    #[test]
    fn switches_and_folders_are_read_and_the_programs_own_values_are_not_folders() {
        let s = parse(&args(&["/L=C:\\a b", "--R=\"C:\\x\"", "/N", "/I=other.conf", "--search", "."]));
        assert_eq!(s.left, Some(PathBuf::from("C:\\a b")));
        assert_eq!(s.right, Some(PathBuf::from("C:\\x")));
        assert!(s.new_copy);
        assert_eq!(s.settings, Some(PathBuf::from("other.conf")));
        // "." is the value of --search, not a folder for the left panel
        assert_eq!(parse(&args(&["--search", "."])).left, None);
        assert_eq!(parse(&args(&["."])).left, Some(PathBuf::from(".")));
    }
}
