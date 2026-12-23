//! Search through a whole file part by part. Each part also reads some of its neighbours, so a hit that crosses
//! a border is found, and found once: by the part its start belongs to.
use super::find::Pat;
use super::page::{Enc, Walk};
use std::io;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// The bytes one step looks at.
pub const PART: u64 = 1 << 20;
/// How far a hit may reach beyond its part.
// ponytail: a longer hit that crosses a border is cut or missed; only a regular expression can have one
const BEYOND: u64 = 64 << 10;

pub struct Scan<'a> {
    pub pat: &'a Pat,
    /// how the letters are read when `pat` looks for letters
    pub enc: &'a Enc,
    pub len: u64,
    pub part: u64,
    /// set from outside: the search ends without a hit
    pub stop: &'a AtomicBool,
    /// the bytes looked at so far
    pub done: &'a AtomicU64,
}

/// Reads bytes: from a place on, at most so many.
type Read<'r> = dyn FnMut(u64, u64) -> io::Result<Vec<u8>> + 'r;

impl Scan<'_> {
    /// The first hit that starts at or after `at`, or with `back` the last one that starts before it.
    pub fn find(&self, read: &mut Read, at: u64, back: bool) -> io::Result<Option<(u64, u64)>> {
        let (mut lo, mut hi) = (at.min(self.len), at.min(self.len));
        while if back { lo > 0 } else { hi < self.len } {
            (lo, hi) = if back { (lo.saturating_sub(self.part), lo) } else { (hi, (hi + self.part).min(self.len)) };
            if self.stop.load(Ordering::Relaxed) {
                break;
            }
            // some of the part before, so that "start of a word" and "start of a line" see what stands there
            let from = lo.saturating_sub(self.enc.reach() as u64) & !1;
            let buf = read(from, hi + BEYOND - from)?;
            let skip = match self.pat {
                Pat::Bytes(_) => 0,
                Pat::Text(_) if from == 0 => self.enc.mark(&buf),
                Pat::Text(_) => self.enc.sync(0, &buf),
            };
            let place = |at: u64| (at - from).saturating_sub(skip as u64) as usize;
            if let Some((s, e)) = self.hit(&buf[skip..], place(lo)..place(hi), back) {
                let base = from + skip as u64;
                return Ok(Some((base + s as u64, base + e as u64)));
            }
            self.done.fetch_add(hi - lo, Ordering::Relaxed);
        }
        Ok(None)
    }

    /// The first or the last hit of `buf` that starts in `own`.
    fn hit(&self, buf: &[u8], own: std::ops::Range<usize>, back: bool) -> Option<(usize, usize)> {
        let mut best = None;
        // false = the hits after this one do not matter
        let mut take = |s: usize, e: usize| {
            if own.contains(&s) && e > s {
                best = Some((s, e));
            }
            s < own.end && (back || best.is_none())
        };
        match self.pat {
            Pat::Bytes(re) => {
                let _ = re.find_iter(buf).all(|m| take(m.start(), m.end()));
            }
            Pat::Text(re) => {
                let text = self.enc.text(buf);
                let mut walk = Walk::new(self.enc, buf, &text);
                let _ = re.find_iter(&text).all(|m| {
                    let s = walk.to(m.start());
                    take(s, walk.to(m.end()))
                });
            }
        }
        best
    }
}

#[cfg(test)]
mod tests {
    use super::super::{find, Find};
    use super::*;

    fn run(data: &[u8], enc: &Enc, f: Find, at: u64, back: bool) -> Option<(u64, u64)> {
        let (stop, done) = (AtomicBool::new(false), AtomicU64::new(0));
        let pat = find::text(&f).unwrap();
        // parts of 5 bytes: every hit crosses a border somewhere
        let s = Scan { pat: &pat, enc, len: data.len() as u64, part: 5, stop: &stop, done: &done };
        let mut read = |at: u64, n: u64| {
            let at = at as usize;
            Ok(data[at..data.len().min(at + n as usize)].to_vec())
        };
        s.find(&mut read, at, back).unwrap()
    }

    #[test]
    fn finds_across_borders_in_both_directions() {
        let f = |t: &str| Find { text: t.into(), ..Default::default() };
        let data = b"abcdefgh_NEEDLE_xyz_NEEDLE_";
        let go = |at, back| run(data, &Enc::Utf8, f("needle"), at, back);
        assert_eq!((go(0, false), go(10, false), go(21, false)), (Some((9, 15)), Some((20, 26)), None));
        assert_eq!((go(27, true), go(20, true), go(9, true)), (Some((20, 26)), Some((9, 15)), None));
        // the edge of a word and the start of a line are right at a border too
        let words = Find { words: true, ..f("cat") };
        assert_eq!(run(b"cat concat cat\n", &Enc::Utf8, words, 1, false), Some((11, 14)));
        let line = Find { regex: true, ..f("^c") };
        assert_eq!(run(b"abcdecab\nc", &Enc::Utf8, line, 0, false), Some((9, 10)));
        // the mark at the start of a file is no letter
        let first = Find { regex: true, ..f("^b") };
        assert_eq!(run(b"\xEF\xBB\xBFb", &Enc::Utf8, first, 0, false), Some((3, 4)));
        // letters of several bytes, in UTF-8 and in 16 bits
        let t = "ääääÄÖÜ€wort€";
        assert_eq!(run(t.as_bytes(), &Enc::Utf8, f("€WORT"), 0, false), Some((14, 21)));
        let wide: Vec<u8> = t.encode_utf16().flat_map(u16::to_le_bytes).collect();
        assert_eq!(run(&wide, &Enc::Utf16(false), f("€WORT"), 0, false), Some((14, 24)));
        assert_eq!(run(&wide, &Enc::Utf16(false), f("ä"), 24, true), Some((8, 10)));
    }

    #[test]
    fn stops_when_told() {
        let (stop, done) = (AtomicBool::new(true), AtomicU64::new(0));
        let pat = find::text(&Find { text: "a".into(), ..Default::default() }).unwrap();
        let s = Scan { pat: &pat, enc: &Enc::Utf8, len: 9, part: 5, stop: &stop, done: &done };
        assert_eq!(s.find(&mut |_, _| Ok(b"aaaaaaaaa".to_vec()), 0, false).unwrap(), None);
        assert_eq!(done.into_inner(), 0);
    }
}
