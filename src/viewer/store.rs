//! The bytes of the viewer: a file on disk read by blocks as they are needed, or bytes held in memory.
use std::cell::{Cell, RefCell};
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

/// The size of one block read from disk.
pub const BLOCK: usize = 64 << 10;
/// Blocks kept in memory; a view reads a few places at once, a search reads its own.
const KEPT: usize = 4;

#[derive(Default)]
pub enum Store {
    /// bytes already in memory (archive entries, bytes of the caller, short files)
    Mem(Vec<u8>),
    /// a file read where it is needed; its length is looked at again by `refresh`
    Disk { path: PathBuf, len: Cell<u64>, cache: RefCell<Cache> },
    #[default]
    Empty,
}

/// An open file and the blocks read last, as (block number, bytes).
#[derive(Default)]
pub struct Cache {
    file: Option<File>,
    blocks: Vec<(u64, Vec<u8>)>,
}

impl Store {
    pub fn disk(path: &Path) -> io::Result<Store> {
        let len = std::fs::metadata(path)?.len();
        Ok(Store::Disk { path: path.to_path_buf(), len: Cell::new(len), cache: RefCell::default() })
    }

    pub fn len(&self) -> u64 {
        match self {
            Store::Mem(v) => v.len() as u64,
            Store::Disk { len, .. } => len.get(),
            Store::Empty => 0,
        }
    }

    pub fn is_disk(&self) -> bool {
        matches!(self, Store::Disk { .. })
    }

    /// Looks at the file's length again; true when it changed (it grew, shrank or was replaced).
    pub fn refresh(&self) -> bool {
        let Store::Disk { path, len, cache } = self else {
            return false;
        };
        let now = std::fs::metadata(path).map_or(0, |m| m.len());
        if now == len.get() {
            return false;
        }
        len.set(now);
        cache.borrow_mut().blocks.clear();
        true
    }

    /// The bytes from `at` on, at most `n`; fewer when the file ends or has shrunk since it was looked at.
    pub fn get(&self, at: u64, n: usize) -> Vec<u8> {
        match self {
            Store::Mem(v) => v.get(at as usize..).map_or(vec![], |s| s[..s.len().min(n)].to_vec()),
            Store::Disk { len, cache, .. } => {
                let end = at.saturating_add(n as u64).min(len.get());
                let mut out = Vec::with_capacity(end.saturating_sub(at) as usize);
                let mut pos = at;
                let mut c = cache.borrow_mut();
                while pos < end {
                    let bi = pos / BLOCK as u64;
                    let Some(block) = self.block(&mut c, bi) else {
                        break;
                    };
                    let from = (pos - bi * BLOCK as u64) as usize;
                    if from >= block.len() {
                        break;
                    }
                    let take = (end - pos).min((block.len() - from) as u64) as usize;
                    out.extend_from_slice(&block[from..from + take]);
                    pos += take as u64;
                }
                out
            }
            Store::Empty => vec![],
        }
    }

    /// The block with number `bi`, read now when it is not kept; None when the file cannot be read.
    fn block<'c>(&self, c: &'c mut Cache, bi: u64) -> Option<&'c [u8]> {
        let Store::Disk { path, .. } = self else {
            return None;
        };
        if let Some(i) = c.blocks.iter().position(|b| b.0 == bi) {
            return Some(&c.blocks[i].1);
        }
        if c.file.is_none() {
            c.file = File::open(path).ok();
        }
        let file = c.file.as_mut()?;
        let mut data = vec![];
        file.seek(SeekFrom::Start(bi * BLOCK as u64)).ok()?;
        file.take(BLOCK as u64).read_to_end(&mut data).ok()?;
        if c.blocks.len() >= KEPT {
            c.blocks.remove(0);
        }
        c.blocks.push((bi, data));
        c.blocks.last().map(|b| b.1.as_slice())
    }

    pub fn path(&self) -> Option<&Path> {
        match self {
            Store::Disk { path, .. } => Some(path),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_across_blocks_and_follows_size_changes() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("f.bin");
        let data: Vec<u8> = (0..BLOCK * 2 + 100).map(|i| (i % 251) as u8).collect();
        std::fs::write(&p, &data).unwrap();
        let s = Store::disk(&p).unwrap();
        assert_eq!(s.len(), data.len() as u64);
        let at = BLOCK as u64 - 10;
        assert_eq!(s.get(at, 30), data[at as usize..at as usize + 30]);
        assert_eq!(s.get(data.len() as u64 + 5, 10), Vec::<u8>::new());
        // a file that shrinks gives less, never more; one that grows is seen after `refresh`
        std::fs::write(&p, &data[..BLOCK + 5]).unwrap();
        assert!(s.refresh());
        assert_eq!(s.get(BLOCK as u64, 100), data[BLOCK..BLOCK + 5]);
        std::fs::write(&p, &data).unwrap();
        assert!(s.refresh() && s.get(BLOCK as u64 * 2, 200).len() == 100);
    }
}
