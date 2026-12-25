//! What a person may type as a place: folders with variables, "~" or a file pattern, archives and folders in them,
//! network and server addresses.
use super::{fsops, ftpdlg, App, Panel, Path, PathBuf};
use crate::raw::{self, At, Raw};

/// A typed folder: variables and a leading ~ (the home folder) are expanded; a relative one is taken from `dir`.
pub fn typed_path(dir: &Path, text: &str) -> PathBuf {
    let t = expand(text.trim().trim_matches('"'));
    // a share as other programs write it
    let t = match t.strip_prefix("smb://").filter(|_| cfg!(windows)) {
        Some(share) => format!("\\\\{}", share.replace('/', "\\")),
        None => t,
    };
    let p = match t.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with(['/', '\\']) => {
            fsops::home().unwrap_or_default().join(rest.trim_start_matches(['/', '\\']))
        }
        _ => raw::path(&t),
    };
    dir.join(p)
}

/// An address of a server this program connects to.
pub fn is_address(t: &str) -> bool {
    let t = t.trim().trim_matches('"').to_ascii_lowercase();
    t.starts_with("ftp://") || t.starts_with("ftps://")
}

impl Panel {
    /// The place as the history keeps it: the folder, the archive with the folder in it, or the server's address.
    pub fn spot(&self) -> PathBuf {
        match (self.far(), &self.zip) {
            (Some(far), _) => far.into(),
            (None, Some((zip, inner))) => zip.at(inner),
            (None, None) => self.dir.clone(),
        }
    }

    /// The address of the server folder it shows, or stands for since the last start; never with a password.
    pub fn far(&self) -> Option<String> {
        let Some((end, path)) = &self.remote else { return self.x.far.clone() };
        let (scheme, host) = end.split_once("://").unwrap_or(("ftp", end));
        let user = self.link.as_ref().map_or(String::new(), |l| l.user());
        // a "%" in a name is not the start of an escape
        Some(format!("{scheme}://{user}{host}{}", path.replace('%', "%25")))
    }
}

impl App {
    /// Side `i` goes to a place of the history.
    pub fn go_spot(&mut self, i: usize, spot: &Path) {
        let text = spot.text();
        let again = spot.to_path_buf();
        if self.waits_for(spot, move |app| app.go_spot(i, &again)) {
            return;
        }
        if is_address(&text) {
            ftpdlg::open_address(self, &text, Some(i));
        } else if spot.is_dir() {
            self.goto(i, spot.to_path_buf(), None, None);
        } else {
            self.open_place(i, &text);
        }
    }

    /// A tab that stands for a server's folder since the last start connects to it now.
    pub fn open_far(&mut self, i: usize) {
        if let Some(far) = self.panels[i].x.far.clone().filter(|_| self.busy.is_none()) {
            ftpdlg::open_address(self, &far, Some(i));
        }
    }

    /// Side `i` shows what was typed: a folder, an archive or a folder in it, the folder of a file with the cursor on
    /// it, only the files of a pattern (`d:\x\*.jpg`), or a server.
    pub fn open_place(&mut self, i: usize, text: &str) {
        if is_address(text) {
            return self.on_side(i, |app| ftpdlg::open_address(app, text.trim().trim_matches('"'), None));
        }
        // in an archive a relative path goes on from its folder
        let base = match &self.panels[i].zip {
            Some((z, inner)) => z.at(inner),
            None => self.panels[i].dir.clone(),
        };
        let p = plain(&typed_path(&base, text));
        let again = text.to_string();
        if self.waits_for(&p, move |app| app.open_place(i, &again)) {
            return;
        }
        if p.is_dir() {
            return self.goto(i, p, None, None);
        }
        let name = p.file_name().map(|n| n.text()).unwrap_or_default();
        if name.contains(['*', '?']) {
            if let Some(up) = p.parent().filter(|u| u.is_dir()) {
                return self.open_pattern(i, up.to_path_buf(), name);
            }
        }
        // the first part of the path that is a file: an archive with the rest as a folder in it, or just a file
        let Some(file) = p.ancestors().find(|a| a.is_file()).map(Path::to_path_buf) else {
            return self.goto(i, p, None, None); // says what is wrong with it
        };
        let dir = file.parent().map(Path::to_path_buf).unwrap_or_default();
        if self.pack_conf().kind(&file.to_string_lossy()).is_none() {
            let name = file.file_name().unwrap_or_default().text();
            return self.goto(i, dir, None, Some(&name));
        }
        let rest = p.strip_prefix(&file).unwrap_or(Path::new("")).text().replace('\\', "/");
        let inner = if rest.is_empty() { rest } else { format!("{}/", rest.trim_end_matches('/')) };
        self.arc_then(file.clone(), move |app: &mut App| app.goto(i, dir, Some((file, inner)), None));
    }

    /// Side `i` shows the files of the folder `up` that fit the pattern `name`.
    fn open_pattern(&mut self, i: usize, up: PathBuf, name: String) {
        let again = (up.clone(), name.clone());
        if self.waits_for(&up, move |app| app.open_pattern(i, again.0, again.1)) {
            return;
        }
        self.goto(i, up.clone(), None, None);
        if self.panels[i].dir == up {
            self.panels[i].x.filter = if matches!(name.as_str(), "*" | "*.*") { String::new() } else { name };
            self.reread(i, false);
        }
    }
}

/// `..` and `.` taken out of a path without looking at the disk, as shells do: in an archive there is nothing to look at.
fn plain(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            std::path::Component::ParentDir => {
                out.pop();
            }
            std::path::Component::CurDir => {}
            c => out.push(c),
        }
    }
    out
}

/// "%NAME%" becomes the environment variable of that name; unknown names stay as they are.
pub fn expand(s: &str) -> String {
    let (mut out, mut rest) = (String::new(), s);
    while let Some((head, tail)) = rest.split_once('%') {
        out += head;
        let var = tail.split_once('%').and_then(|(name, after)| {
            let temp = name.eq_ignore_ascii_case("TEMP") || name.eq_ignore_ascii_case("TMP");
            std::env::var(name)
                .ok()
                .or_else(|| {
                    temp.then(|| std::env::temp_dir().to_string_lossy().trim_end_matches(['\\', '/']).to_string())
                })
                .map(|v| (v, after))
        });
        match var {
            Some((v, after)) => {
                out += &v;
                rest = after;
            }
            None => {
                out.push('%');
                rest = tail;
            }
        }
    }
    out + rest
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_places() {
        let dir = std::env::temp_dir();
        assert_eq!(typed_path(&dir, " \"a b\" "), dir.join("a b"));
        assert_eq!(typed_path(&dir, "~"), fsops::home().unwrap());
        assert_eq!(typed_path(&dir, "~x"), dir.join("~x"), "a name that begins with ~ is a name");
        assert!(is_address("FTP://host/x") && !is_address("c:\\ftp"));
        assert_eq!(plain(Path::new("/a/z.zip/x/../y")), Path::new("/a/z.zip/y"));
    }

    #[test]
    fn variables_in_paths() {
        std::env::set_var("TWIN_PANEL_T", "v");
        assert_eq!(expand("a%TWIN_PANEL_T%b%"), "avb%");
        assert_eq!(expand("100% %NO_SUCH_VAR_HERE%"), "100% %NO_SUCH_VAR_HERE%");
        assert!(!expand("%TEMP%").contains('%'));
    }
}
