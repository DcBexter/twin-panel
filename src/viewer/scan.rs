//! Search through a whole file in windows of bytes. Each window also reads the start of the next one, so a hit
//! that crosses a window border is found once, by the window its start belongs to.
use regex::bytes::Regex;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// The most bytes a regular expression hit may take and still be found across a window border.
// ponytail: a hit longer than this that crosses a window border is missed; the window is 1 MiB
pub const REGEX_OVERLAP: usize = 4096;

/// What is searched for: the bytes (folded to lower case for ASCII when letters do not count), or a regex.
pub enum Matcher {
    Bytes { needle: Vec<u8>, words: bool, fold: bool },
    Re(Regex),
}

impl Matcher {
    /// The bytes a window reads past its own end.
    fn overlap(&self) -> usize {
        match self {
            Matcher::Bytes { needle, .. } => needle.len().saturating_sub(1),
            Matcher::Re(_) => REGEX_OVERLAP,
        }
    }
}

fn word_byte(b: Option<&u8>) -> bool {
    b.is_some_and(u8::is_ascii_alphanumeric)
}

/// Calls `f` with every hit that starts among the first `owned` bytes of `buf` (file offset `base`), in order,
/// until `f` returns false.
fn each_hit(buf: &[u8], base: u64, owned: usize, m: &Matcher, mut f: impl FnMut(u64, u64) -> bool) {
    match m {
        Matcher::Bytes { needle, words, fold } => {
            let n = needle.len();
            if n == 0 || buf.len() < n {
                return;
            }
            for s in 0..owned.min(buf.len() + 1 - n) {
                let w = &buf[s..s + n];
                let same = if *fold { w.eq_ignore_ascii_case(needle) } else { w == needle.as_slice() };
                let whole = !words || (!(s > 0 && word_byte(buf.get(s - 1))) && !word_byte(buf.get(s + n)));
                if same && whole && !f(base + s as u64, base + (s + n) as u64) {
                    return;
                }
            }
        }
        Matcher::Re(re) => {
            let mut p = 0;
            while let Some(hit) = re.find_at(buf, p) {
                if hit.start() >= owned {
                    return;
                }
                if hit.end() > hit.start() && !f(base + hit.start() as u64, base + hit.end() as u64) {
                    return;
                }
                p = hit.start() + 1;
            }
        }
    }
}

/// The first hit starting at or after `at` when `back` is false; the last hit starting before `at` when it is true.
/// `window` is the number of bytes each step owns. `cancel` stops the search (None then); `done` gets the offset
/// the search has read to.
pub fn find(
    path: &Path,
    m: &Matcher,
    back: bool,
    at: u64,
    window: usize,
    cancel: &AtomicBool,
    done: &AtomicU64,
) -> std::io::Result<Option<(u64, u64)>> {
    let len = std::fs::metadata(path)?.len();
    let mut file = File::open(path)?;
    let (mut pos, stop) = if back { (0, at.min(len)) } else { (at.min(len), len) };
    let mut found = None;
    while pos < stop {
        if cancel.load(Ordering::Relaxed) {
            return Ok(None);
        }
        let own = (stop - pos).min(window as u64) as usize;
        let want = own + m.overlap();
        let mut buf = vec![0u8; want];
        file.seek(SeekFrom::Start(pos))?;
        let mut got = 0;
        while got < want {
            match file.read(&mut buf[got..])? {
                0 => break,
                n => got += n,
            }
        }
        buf.truncate(got);
        let mut last = None;
        each_hit(&buf, pos, own.min(got), m, |s, e| {
            // a hit before `at` in a backward search, or any hit in a forward one, is the one asked for
            if back {
                last = Some((s, e));
                true
            } else if s >= at {
                last = Some((s, e));
                false
            } else {
                true
            }
        });
        if last.is_some() {
            if !back {
                return Ok(last);
            }
            found = last.or(found);
        }
        pos += own as u64;
        done.store(pos, Ordering::Relaxed);
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(name: &str, data: &[u8]) -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join(name);
        std::fs::write(&p, data).unwrap();
        (dir, p)
    }

    #[test]
    fn finds_across_window_borders_in_both_directions() {
        let data = b"abcdefgh_NEEDLE_xyz_NEEDLE_";
        let (_d, p) = file("s.bin", data);
        let m = Matcher::Bytes { needle: b"needle".to_vec(), words: false, fold: true };
        let (stop, done) = (AtomicBool::new(false), AtomicU64::new(0));
        // windows of 5 bytes: the hit at 9 crosses the border at 10
        assert_eq!(find(&p, &m, false, 0, 5, &stop, &done).unwrap(), Some((9, 15)));
        assert_eq!(find(&p, &m, false, 10, 5, &stop, &done).unwrap(), Some((20, 26)));
        assert_eq!(find(&p, &m, true, 27, 5, &stop, &done).unwrap(), Some((20, 26)));
        assert_eq!(find(&p, &m, true, 20, 5, &stop, &done).unwrap(), Some((9, 15)));
        assert_eq!(find(&p, &m, true, 9, 5, &stop, &done).unwrap(), None);
    }

    #[test]
    fn words_regex_and_cancel() {
        let (_d, p) = file("w.txt", b"cat concat cat\n");
        let words = Matcher::Bytes { needle: b"cat".to_vec(), words: true, fold: false };
        let (stop, done) = (AtomicBool::new(false), AtomicU64::new(0));
        assert_eq!(find(&p, &words, false, 1, 4, &stop, &done).unwrap(), Some((11, 14)));
        let re = Matcher::Re(Regex::new(r"c\w+t").unwrap());
        assert_eq!(find(&p, &re, false, 0, 4, &stop, &done).unwrap(), Some((0, 3)));
        stop.store(true, Ordering::Relaxed);
        assert_eq!(find(&p, &words, false, 0, 4, &stop, &done).unwrap(), None);
    }
}
