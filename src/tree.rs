//! The folder tree in a panel: its rows, and the keys that move in it.
use super::{fsops, more, App, Key, Path, Tree};
use crate::raw::At;

impl Tree {
    /// The tree opened down to `dir`, with the cursor on it.
    pub fn new(dir: &Path, hidden: bool) -> Tree {
        let chain: Vec<&Path> = dir.ancestors().collect(); // dir first, the root last
        let root = chain.last().copied().unwrap_or(dir).to_path_buf();
        let mut t = Tree { rows: vec![(root, 0, false)], cur: 0, top: 0, vis: 0, scroll: 0.0 };
        for want in chain.iter().rev().skip(1) {
            t.toggle(t.cur, hidden);
            let depth = t.rows[t.cur].1 + 1;
            let same = |a: &Path| match (a.file_name(), want.file_name()) {
                (Some(a), Some(b)) if cfg!(windows) => a.eq_ignore_ascii_case(b),
                (a, b) => a == b,
            };
            let found = t
                .rows
                .iter()
                .enumerate()
                .skip(t.cur + 1)
                .take_while(|(_, r)| r.1 >= depth)
                .find(|(_, r)| r.1 == depth && same(&r.0))
                .map(|(n, _)| n);
            match found {
                Some(n) => t.cur = n,
                None => break, // hidden or gone: the cursor stays on the last folder found
            }
        }
        if t.rows.len() == 1 {
            t.toggle(0, hidden);
        }
        if more::tree_all() {
            more::tree_full(&mut t, hidden);
        }
        t
    }

    /// Opens or closes the branch of row `n`.
    pub fn toggle(&mut self, n: usize, hidden: bool) {
        let Some((path, depth, open)) = self.rows.get(n).cloned() else {
            return;
        };
        if open {
            let end = self.rows[n + 1..].iter().position(|r| r.1 <= depth).map_or(self.rows.len(), |k| n + 1 + k);
            if self.cur > n {
                self.cur = if self.cur < end { n } else { self.cur - (end - n - 1) };
            }
            self.rows.drain(n + 1..end);
        } else {
            let mut kids: Vec<String> = fsops::list_dir(&path, hidden)
                .unwrap_or_default()
                .into_iter()
                .filter(|e| e.is_dir)
                .map(|e| e.name)
                .collect();
            kids.sort_by_key(|k| k.to_lowercase());
            if self.cur > n {
                self.cur += kids.len();
            }
            self.rows.splice(n + 1..n + 1, kids.into_iter().map(|k| (path.at(k), depth + 1, false)));
        }
        self.rows[n].2 = !open;
    }

    pub fn reveal(&mut self) {
        if self.cur < self.top {
            self.top = self.cur;
        } else if self.vis > 0 && self.cur >= self.top + self.vis {
            self.top = self.cur + 1 - self.vis;
        }
    }

    /// Cursor keys in the tree; false = not a key of the tree.
    pub fn key(&mut self, key: Key, hidden: bool) -> bool {
        let last = self.rows.len().saturating_sub(1);
        let page = self.vis.max(2) - 1;
        let (depth, open) = self.rows.get(self.cur).map_or((0, false), |r| (r.1, r.2));
        match key {
            Key::ArrowUp => self.cur = self.cur.saturating_sub(1),
            Key::ArrowDown => self.cur = (self.cur + 1).min(last),
            Key::PageUp => self.cur = self.cur.saturating_sub(page),
            Key::PageDown => self.cur = (self.cur + page).min(last),
            Key::Home => self.cur = 0,
            Key::End => self.cur = last,
            Key::ArrowRight if !open => self.toggle(self.cur, hidden),
            Key::ArrowRight => self.cur = (self.cur + 1).min(last),
            Key::ArrowLeft if open => self.toggle(self.cur, hidden),
            // a closed folder: up to the one it lies in
            Key::ArrowLeft => {
                if let Some(up) = self.rows[..self.cur].iter().rposition(|r| r.1 < depth) {
                    self.cur = up;
                }
            }
            _ => return false,
        }
        self.reveal();
        true
    }
}

impl App {
    /// Keys while the active panel shows the tree; true = the key is used up.
    pub fn tree_key(&mut self, key: Key) -> bool {
        let a = self.active;
        let hidden = self.hidden;
        let Some(tree) = &mut self.panels[a].tree else {
            return false;
        };
        if key == Key::Enter && self.cmdline.is_empty() {
            if self.opts.tree_enter {
                // Enter shows the folder in the other panel, the tree keeps the keyboard
                if let Some(d) = tree.rows.get(tree.cur).map(|r| r.0.clone()) {
                    self.go = Some((1 - a, d));
                }
            } else {
                self.active = 1 - a; // the folder is open in the other panel already
            }
            return true;
        }
        let before = tree.rows.get(tree.cur).map(|r| r.0.clone());
        if !tree.key(key, hidden) {
            return false;
        }
        let now = tree.rows.get(tree.cur).map(|r| r.0.clone());
        if let Some(d) = now.filter(|d| Some(d) != before.as_ref()) {
            self.panels[a].dir = d.clone();
            if !self.opts.tree_enter {
                self.go = Some((1 - a, d));
            }
        }
        true
    }

    pub fn toggle_tree(&mut self, a: usize) {
        if self.panels[a].tree.is_none() {
            if self.in_zip() {
                return;
            }
            self.tree_set(a);
        } else {
            self.panels[a].tree = None;
        }
        self.rename = None;
        self.reload();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tree_opens_down_to_the_folder() {
        let base = std::env::temp_dir().join(format!("twin-panel-tree-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("a").join("b")).unwrap();
        std::fs::create_dir_all(base.join("c")).unwrap();
        let mut t = Tree::new(&base.join("a"), true);
        assert_eq!(t.rows[t.cur].0, base.join("a"));
        assert!(!t.rows[t.cur].2);
        let n = t.rows.len();
        t.toggle(t.cur, true); // open: b appears below
        assert_eq!(t.rows.len(), n + 1);
        assert_eq!(t.rows[t.cur + 1].0, base.join("a").join("b"));
        assert!(t.key(Key::ArrowDown, true) && t.key(Key::ArrowLeft, true)); // from b back up to a
        assert_eq!(t.rows[t.cur].0, base.join("a"));
        t.toggle(t.cur, true); // close
        assert_eq!(t.rows.len(), n);
        assert_eq!(t.rows[t.cur + 1].0, base.join("c"));
        let _ = std::fs::remove_dir_all(&base);
    }
}
