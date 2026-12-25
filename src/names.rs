//! Names and paths as text: the last part of one, names a server sent, and paths inside a command line.

/// A name from an FTP server that is safe to use as a file name here and as one path step there.
pub fn ok_name(n: &str) -> bool {
    let stem = n.split('.').next().unwrap_or("").to_uppercase();
    let device = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4 && (stem.starts_with("COM") || stem.starts_with("LPT")));
    !n.is_empty()
        && n != "."
        && n != ".."
        && !n.contains('/')
        && !n.chars().any(char::is_control)
        && (!cfg!(windows)
            || (!n.contains(['\\', ':', '*', '?', '"', '<', '>', '|']) && !n.ends_with(['.', ' ']) && !device))
}

pub fn rjoin(dir: &str, name: &str) -> String {
    format!("{}/{name}", dir.trim_end_matches('/'))
}

/// The file name of a list entry (the branch view lists files with their sub-folder).
pub fn leaf(n: &str) -> &str {
    n.rsplit(std::path::is_separator).next().unwrap_or(n)
}

/// Text that may stand between double quotes on a command line without changing the command.
pub fn shell_safe(s: &str) -> bool {
    !s.chars().any(|c| c.is_control() || "\"%$`!^".contains(c) || (!cfg!(windows) && c == '\\'))
}

/// Puts a `shell_safe` path where one of `marks` stands in a command line, or at the end when none does. It gets
/// quotes unless the mark stands between some already: a second pair would end those, and what follows a "&" in the
/// name would run as a command.
pub fn put_path(line: &str, marks: &[&str], path: &str) -> String {
    let (mut out, mut rest) = (String::new(), line);
    let (mut open, mut hit) = (None, false);
    while let Some(c) = rest.chars().next() {
        if let Some(mark) = marks.iter().find(|m| rest.starts_with(**m)) {
            hit = true;
            match open {
                None => out += &format!("\"{path}\""),
                Some('"') => out += path,
                Some(_) => out += &path.replace('\'', r"'\''"),
            }
            rest = &rest[mark.len()..];
            continue;
        }
        // only the shells outside Windows know single quotes
        if c == '"' || (c == '\'' && !cfg!(windows)) {
            open = match open {
                None => Some(c),
                Some(q) if q == c => None,
                other => other,
            };
        }
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
    if !hit {
        out += &format!(" \"{path}\"");
    }
    out.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::raw::Raw;
    use std::path::Path;

    #[test]
    fn names_from_a_server_stay_inside_the_folder() {
        for bad in ["", ".", "..", "a/b", "a\nb"] {
            assert!(!ok_name(bad), "{bad:?}");
        }
        assert!(ok_name("a.txt") && ok_name(".profile"));
        if cfg!(windows) {
            for bad in ["..\\x", "c:x", "a*", "nul", "COM1.txt", "end.", "end "] {
                assert!(!ok_name(bad), "{bad:?}");
            }
        }
        assert_eq!(rjoin("/", "a"), "/a");
        assert_eq!(rjoin("/pub/", "a"), "/pub/a");
    }

    /// A `\` is a character like any other in a name on Linux.
    #[test]
    fn the_name_behind_the_folders() {
        assert_eq!(leaf(&Path::new("sub").join("a.txt").text()), "a.txt");
        assert_eq!(leaf("plain"), "plain");
        assert_eq!(leaf("a\\b.txt"), if cfg!(windows) { "b.txt" } else { "a\\b.txt" });
    }

    #[test]
    fn command_lines_refuse_active_characters() {
        assert!(shell_safe("C:\\Users\\me\\My Files") || !cfg!(windows));
        assert!(shell_safe("/home/me/my files"));
        for bad in ["a\"b", "%PATH%", "$HOME", "`id`", "a!b", "a^b", "a\nb"] {
            assert!(!shell_safe(bad), "{bad:?}");
        }
    }
}
