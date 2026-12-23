//! The bytes of the viewer: a file on disk read where it is needed, or bytes held in memory.
use std::cell::{Cell, RefCell};
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// A read starts at a multiple of this and goes on at least this far beyond what was asked for.
const BLOCK: u64 = 64 << 10;
/// A longer read is not kept: it is a whole text or a window of rows, asked for once.
const KEPT: u64 = 1 << 20;

pub enum Store {
    /// bytes already in memory (archive entries, bytes of the caller)
    Mem(Vec<u8>),
    /// a file; its length is looked at again by `refresh`
    Disk(Disk),
}

pub struct Disk {
    path: PathBuf,
    /// the file's length and time when it was last looked at
    seen: Cell<(u64, Option<SystemTime>)>,
    /// what was read last and where it starts; the file itself is not held open, so it can be deleted or moved
    kept: RefCell<(u64, Vec<u8>)>,
}

impl Default for Store {
    fn default() -> Store {
        Store::Mem(vec![])
    }
}

/// The bytes of `path` from `at` on, at most `n`; fewer at the end of the file.
pub fn read_at(path: &Path, at: u64, n: u64) -> io::Result<Vec<u8>> {
    let mut f = File::open(path)?;
    f.seek(SeekFrom::Start(at))?;
    let mut b = vec![];
    f.take(n).read_to_end(&mut b)?;
    Ok(b)
}

fn look(path: &Path) -> io::Result<(u64, Option<SystemTime>)> {
    let md = std::fs::metadata(path)?;
    // a pipe or a device could keep the window waiting for ever
    if !md.is_file() {
        return Err(io::ErrorKind::Unsupported.into());
    }
    Ok((md.len(), md.modified().ok()))
}

impl Store {
    /// The file `path`; an error when it cannot be read. `head` is how much of a file without a length is taken.
    pub fn disk(path: &Path, head: u64) -> io::Result<Store> {
        let seen = look(path)?;
        let first = read_at(path, 0, if seen.0 == 0 { head } else { 1 })?;
        // the files of /proc say 0 and still have content
        if seen.0 == 0 && !first.is_empty() {
            return Ok(Store::Mem(first));
        }
        Ok(Store::Disk(Disk { path: path.to_path_buf(), seen: Cell::new(seen), kept: RefCell::default() }))
    }

    pub fn len(&self) -> u64 {
        match self {
            Store::Mem(v) => v.len() as u64,
            Store::Disk(d) => d.seen.get().0,
        }
    }

    /// The file behind the bytes.
    pub fn path(&self) -> Option<&Path> {
        match self {
            Store::Mem(_) => None,
            Store::Disk(d) => Some(&d.path),
        }
    }

    /// Looks at the file again; true when it changed. A file that is gone counts as empty.
    pub fn refresh(&self) -> bool {
        let Store::Disk(d) = self else {
            return false;
        };
        let now = look(&d.path).unwrap_or((0, None));
        if now == d.seen.replace(now) {
            return false;
        }
        d.kept.take();
        true
    }

    /// The bytes from `at` on, at most `n`; fewer when the file ends, or cannot be read any more.
    pub fn get(&self, at: u64, n: usize) -> Vec<u8> {
        let end = at.saturating_add(n as u64).min(self.len());
        if at >= end {
            return vec![];
        }
        let d = match self {
            Store::Mem(v) => return v[at as usize..end as usize].to_vec(),
            Store::Disk(d) => d,
        };
        if end - at > KEPT {
            return read_at(&d.path, at, end - at).unwrap_or_default();
        }
        let mut kept = d.kept.borrow_mut();
        if at < kept.0 || end > kept.0 + kept.1.len() as u64 {
            let from = at / BLOCK * BLOCK;
            *kept = (from, read_at(&d.path, from, end - from + BLOCK).unwrap_or_default());
        }
        let from = (at - kept.0) as usize;
        kept.1.get(from..).map_or(vec![], |s| s[..s.len().min((end - at) as usize)].to_vec())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_anywhere_and_follows_size_changes() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("f.bin");
        let block = BLOCK as usize;
        let data: Vec<u8> = (0..block * 2 + 100).map(|i| (i % 251) as u8).collect();
        std::fs::write(&p, &data).unwrap();
        let s = Store::disk(&p, 10).unwrap();
        assert_eq!(s.len(), data.len() as u64);
        assert_eq!(s.get(BLOCK - 10, 30), data[block - 10..block + 20]);
        assert_eq!(s.get(5, 3), data[5..8]);
        assert_eq!(s.get(0, usize::MAX), data);
        assert!(s.get(data.len() as u64 + 5, 10).is_empty());
        // a file that shrinks gives less, never more; one that grows is seen after `refresh`
        std::fs::write(&p, &data[..block + 5]).unwrap();
        assert!(s.refresh() && !s.refresh());
        assert_eq!(s.get(BLOCK, 100), data[block..block + 5]);
        std::fs::write(&p, &data).unwrap();
        assert!(s.refresh() && s.get(BLOCK * 2, 200).len() == 100);
        std::fs::remove_file(&p).unwrap();
        assert!(s.refresh() && s.len() == 0 && s.get(0, 10).is_empty());
        assert!(Store::disk(dir.path(), 10).is_err());
    }
}
