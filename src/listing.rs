//! Derived list data belongs to the rows it describes. Reloading a folder,
//! marking an item or receiving a size invalidates it before the next draw.
use crate::Entry;
use std::ops::{Deref, DerefMut};
use std::sync::OnceLock;

pub type Totals = (u64, u64, u64);

#[derive(Clone, Default)]
pub struct Entries {
    rows: Vec<Entry>,
    counts: OnceLock<(Totals, Totals)>,
    width: OnceLock<usize>,
}

impl From<Vec<Entry>> for Entries {
    fn from(rows: Vec<Entry>) -> Self {
        Self { rows, ..Self::default() }
    }
}

impl Deref for Entries {
    type Target = Vec<Entry>;

    fn deref(&self) -> &Self::Target {
        &self.rows
    }
}

impl DerefMut for Entries {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.counts.take();
        self.width.take();
        &mut self.rows
    }
}

impl<'a> IntoIterator for &'a mut Entries {
    type Item = &'a mut Entry;
    type IntoIter = std::slice::IterMut<'a, Entry>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter_mut()
    }
}

impl Entries {
    pub fn into_rows(self) -> Vec<Entry> {
        self.rows
    }

    pub fn longest_name(&self) -> usize {
        *self.width.get_or_init(|| self.iter().map(|e| e.name.chars().count()).max().unwrap_or(0))
    }

    /// (bytes, files, folders) for the list and its selection. A measured
    /// directory contributes bytes to a selection only, not the file total.
    pub fn counts(&self) -> (Totals, Totals) {
        *self.counts.get_or_init(|| {
            let (mut all, mut marked) = ((0, 0, 0), (0, 0, 0));
            for e in self.rows.iter().filter(|e| e.name != "..") {
                if e.is_dir {
                    all.2 += 1;
                } else {
                    all.0 += e.size;
                    all.1 += 1;
                }
                if e.selected {
                    marked.0 += e.size;
                    marked.1 += u64::from(!e.is_dir);
                    marked.2 += u64::from(e.is_dir);
                }
            }
            (all, marked)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_track_selection_sizes_and_list_changes() {
        let mut v = Entries::from(vec![
            Entry { name: "..".into(), selected: true, is_dir: true, ..Default::default() },
            Entry { name: "Äpfel".into(), is_dir: true, ..Default::default() },
            Entry { name: "x".into(), size: 7, selected: true, ..Default::default() },
        ]);
        assert_eq!(v.longest_name(), 5);
        assert_eq!(v.counts(), ((7, 1, 1), (7, 1, 0)));
        let saved = v.clone();
        v[1].selected = true;
        v[1].size = 10;
        assert_eq!(v.counts(), ((7, 1, 1), (17, 1, 1)));
        assert_eq!(saved.counts().1, (7, 1, 0));
        v.retain(|e| !e.is_dir);
        assert_eq!(v.longest_name(), 1);
        assert_eq!(v.counts(), ((7, 1, 0), (7, 1, 0)));
        v.clear();
        assert_eq!(v.longest_name(), 0);
        assert_eq!(v.counts(), Default::default());
    }
}
