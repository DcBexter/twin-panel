//! Text of any size: how bytes become letters and rows without the whole text in memory, and the line numbers.
use super::store::read_at;
use std::borrow::Cow;
use std::path::{Path, PathBuf};

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// How the bytes of a text are read.
#[derive(Clone, Default)]
pub enum Enc {
    /// one byte a letter, by this table of 256
    One(Arc<Vec<char>>),
    #[default]
    Utf8,
    /// true = the high byte comes first
    Utf16(bool),
}

/// Columns a character takes at column `col`: a tab goes on to the next multiple of 8.
pub fn width_at(c: char, col: usize) -> usize {
    if c == '\t' {
        8 - col % 8
    } else {
        1
    }
}

impl Enc {
    /// The bytes the first letter of `b` takes; at least 1 while there are any.
    pub fn len(&self, b: &[u8]) -> usize {
        match self {
            Enc::One(_) => 1,
            Enc::Utf8 if b.first().is_none_or(u8::is_ascii) => 1,
            Enc::Utf8 => match b[..b.len().min(4)].utf8_chunks().next() {
                Some(c) => c.valid().chars().next().map_or(c.invalid().len(), char::len_utf8).max(1),
                None => 1,
            },
            Enc::Utf16(_) => {
                let pair = |i: usize, r: std::ops::RangeInclusive<u16>| self.unit(b, i).is_some_and(|u| r.contains(&u));
                let n = if pair(0, 0xD800..=0xDBFF) && pair(2, 0xDC00..=0xDFFF) { 4 } else { 2 };
                n.min(b.len()).max(1)
            }
        }
    }

    fn unit(&self, b: &[u8], i: usize) -> Option<u16> {
        let two = [*b.get(i)?, *b.get(i + 1)?];
        Some(if matches!(self, Enc::Utf16(true)) { u16::from_be_bytes(two) } else { u16::from_le_bytes(two) })
    }

    /// The first letter of `b` as far as rows need to know it: line ends, blanks and tabs are themselves.
    fn sign(&self, b: &[u8]) -> char {
        match self {
            Enc::Utf16(_) => self.unit(b, 0).and_then(|u| u8::try_from(u).ok()).map_or('x', char::from),
            _ => char::from(b[0]),
        }
    }

    pub fn text<'b>(&self, b: &'b [u8]) -> Cow<'b, str> {
        match self {
            Enc::One(_) if b.is_ascii() => String::from_utf8_lossy(b),
            Enc::One(t) => b.iter().map(|c| t[*c as usize]).collect::<String>().into(),
            Enc::Utf8 => String::from_utf8_lossy(b),
            Enc::Utf16(_) => {
                let units: Vec<u16> = (0..b.len() / 2).filter_map(|i| self.unit(b, 2 * i)).collect();
                String::from_utf16_lossy(&units).into()
            }
        }
    }

    /// The bytes of the mark at the start of a file.
    pub fn mark(&self, head: &[u8]) -> usize {
        match (self, head) {
            (Enc::Utf8, [0xEF, 0xBB, 0xBF, ..]) => 3,
            (Enc::Utf16(_), [0xFE, 0xFF, ..] | [0xFF, 0xFE, ..]) => 2,
            _ => 0,
        }
    }

    /// The first place from `at` on where a letter starts; `b` are the bytes there.
    pub fn sync(&self, at: usize, b: &[u8]) -> usize {
        match self {
            Enc::One(_) => at,
            Enc::Utf8 => at + b.iter().take(3).take_while(|c| **c & 0xC0 == 0x80).count(),
            Enc::Utf16(_) => at + at % 2,
        }
    }

    /// Where the line that begins at `from` in `b` ends, and where the next one begins.
    fn line(&self, b: &[u8], from: usize) -> (usize, usize) {
        let (step, at) = match self {
            Enc::Utf16(_) => (2, (from..b.len()).step_by(2).find(|i| self.sign(&b[*i..]) == '\n')),
            _ => (1, b[from..].iter().position(|c| *c == b'\n').map(|i| from + i)),
        };
        let at = at.unwrap_or(b.len());
        let (mut end, next) = (at, (at + step).min(b.len()));
        while end >= from + step && self.sign(&b[end - step..]) == '\r' {
            end -= step;
        }
        (end, next)
    }

    /// Where the line behind the first line end in `b` begins; the end of `b` when there is none.
    pub fn next_line(&self, b: &[u8]) -> usize {
        self.line(b, 0).1
    }

    /// The rows of the text `b` as byte ranges, `base` added. A line ends at its line break; longer than `width`
    /// columns it breaks after the last blank, or inside the word when there is none.
    pub fn rows(&self, b: &[u8], base: usize, width: usize) -> Vec<(usize, usize)> {
        let mut rows = vec![];
        let mut from = 0;
        while from < b.len() {
            let (end, next) = self.line(b, from);
            if end - from <= width && !b[from..end].contains(&b'\t') {
                rows.push((base + from, base + end));
            } else {
                self.wrap(&mut rows, b, (from, end), base, width);
            }
            from = next;
        }
        rows
    }

    fn wrap(
        &self,
        rows: &mut Vec<(usize, usize)>,
        b: &[u8],
        (mut from, end): (usize, usize),
        base: usize,
        width: usize,
    ) {
        let (mut at, mut col, mut blank) = (from, 0, from);
        while at < end {
            let c = self.sign(&b[at..end]);
            if col + width_at(c, col) > width && at > from {
                let cut = if blank > from { blank } else { at };
                rows.push((base + from, base + cut));
                // the start of the broken word is read once more, now from the start of its row
                (from, at, col, blank) = (cut, cut, 0, cut);
                continue;
            }
            col += width_at(c, col);
            at += self.len(&b[at..end]);
            if c == ' ' || c == '\t' {
                blank = at;
            }
        }
        rows.push((base + from, base + end));
    }
}

/// Turns places in a decoded text into places in its bytes. The places asked for must not go back.
pub struct Walk<'a> {
    enc: &'a Enc,
    b: &'a [u8],
    chars: std::str::Chars<'a>,
    /// text and bytes are the same
    same: bool,
    /// the place reached in the text and in the bytes
    at: (usize, usize),
}

impl<'a> Walk<'a> {
    pub fn new(enc: &'a Enc, b: &'a [u8], text: &'a str) -> Walk<'a> {
        Walk { enc, b, chars: text.chars(), same: text.as_bytes() == b, at: (0, 0) }
    }

    pub fn to(&mut self, place: usize) -> usize {
        if self.same {
            return place;
        }
        while self.at.0 < place && self.at.1 < self.b.len() {
            self.at.1 += self.enc.len(&self.b[self.at.1..]);
            self.at.0 += self.chars.next().map_or(1, char::len_utf8);
        }
        self.at.1
    }
}

/// The bytes counted in one go for the line numbers.
const STEP: u64 = 1 << 20;

/// The line ends of a file, counted in the background: one number for each MiB.
pub struct Lines(Arc<Counts>);

struct Counts {
    path: PathBuf,
    enc_wide: Option<bool>,
    /// the line ends before each MiB of the file; the last one is the number of all so far
    before: Mutex<Vec<u64>>,
    done: AtomicBool,
    stop: AtomicBool,
}

impl Drop for Lines {
    fn drop(&mut self) {
        self.0.stop.store(true, Ordering::Relaxed);
    }
}

fn is_end(wide: Option<bool>, b: &[u8]) -> bool {
    match wide {
        None => b[0] == b'\n',
        Some(high_first) => b == if high_first { [0, b'\n'] } else { [b'\n', 0] },
    }
}

/// The line ends in `b`: in 16-bit text by pairs, else by bytes.
fn ends(wide: Option<bool>, b: &[u8]) -> impl Iterator<Item = usize> + '_ {
    let n = if wide.is_some() { 2 } else { 1 };
    b.chunks_exact(n).enumerate().filter(move |(_, c)| is_end(wide, c)).map(move |(i, _)| i * n)
}

impl Lines {
    /// Starts to count. `old`: the count of the same file before it grew, which goes on where it was.
    pub fn count(path: &Path, enc: &Enc, old: Option<&Lines>) -> Lines {
        let mut before = old.map_or(vec![], |l| l.0.before.lock().unwrap().clone());
        // the last number may stand for a part of a MiB
        before.pop();
        if before.is_empty() {
            before.push(0);
        }
        let enc_wide = if let Enc::Utf16(h) = enc { Some(*h) } else { None };
        let c = Arc::new(Counts {
            path: path.to_path_buf(),
            enc_wide,
            before: Mutex::new(before),
            done: AtomicBool::new(false),
            stop: AtomicBool::new(false),
        });
        let mine = c.clone();
        std::thread::spawn(move || {
            while !mine.stop.load(Ordering::Relaxed) {
                let (at, sum) = {
                    let b = mine.before.lock().unwrap();
                    ((b.len() as u64 - 1) * STEP, b[b.len() - 1])
                };
                let part = read_at(&mine.path, at, STEP).unwrap_or_default();
                if !part.is_empty() {
                    mine.before.lock().unwrap().push(sum + ends(mine.enc_wide, &part).count() as u64);
                }
                if (part.len() as u64) < STEP {
                    break;
                }
            }
            mine.done.store(true, Ordering::Relaxed);
        });
        Lines(c)
    }

    pub fn done(&self) -> bool {
        self.0.done.load(Ordering::Relaxed)
    }

    /// The number of line ends counted so far.
    pub fn ends(&self) -> u64 {
        self.0.before.lock().unwrap().last().copied().unwrap_or(0)
    }

    /// The number of the line the place `at` is in, from 1 on; None while it is not counted yet.
    pub fn line_of(&self, at: u64) -> Option<u64> {
        let k = at / STEP;
        let before = *self.0.before.lock().unwrap().get(k as usize)?;
        let part = read_at(&self.0.path, k * STEP, at - k * STEP).ok()?;
        Some(before + ends(self.0.enc_wide, &part).count() as u64 + 1)
    }

    /// Where line `n` (from 1 on) begins; None when there is none, or none counted yet.
    pub fn start_of(&self, n: u64) -> Option<u64> {
        let nth = n.checked_sub(2)?; // so many line ends come before the one that begins the line
        let (k, before) = {
            let b = self.0.before.lock().unwrap();
            let k = b.partition_point(|c| *c <= nth);
            (k.checked_sub(1).filter(|_| k < b.len())?, b[k - 1])
        };
        let part = read_at(&self.0.path, k as u64 * STEP, STEP).ok()?;
        let at = ends(self.0.enc_wide, &part).nth((nth - before) as usize)?;
        Some(k as u64 * STEP + at as u64 + if self.0.enc_wide.is_some() { 2 } else { 1 })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_and_places_in_every_encoding() {
        let t = "ab cd ef\r\nläng€wort𝄞x z\n\n\ty\n";
        let wide = |be: bool| -> Vec<u8> {
            t.encode_utf16().flat_map(|u| if be { u.to_be_bytes() } else { u.to_le_bytes() }).collect()
        };
        for (enc, b) in
            [(Enc::Utf8, t.as_bytes().to_vec()), (Enc::Utf16(false), wide(false)), (Enc::Utf16(true), wide(true))]
        {
            let rows: Vec<String> =
                enc.rows(&b, 100, 6).iter().map(|r| enc.text(&b[r.0 - 100..r.1 - 100]).into_owned()).collect();
            assert_eq!(rows, ["ab cd ", "ef", "läng€w", "ort𝄞x ", "z", "", "\t", "y"]);
            let text = enc.text(&b).into_owned();
            let mut w = Walk::new(&enc, &b, &text);
            let (s, e) = (text.find('€').unwrap(), text.find('x').unwrap());
            assert_eq!(enc.text(&b[w.to(s)..w.to(e)]), "€wort𝄞");
        }
        // broken letters count one by one and never end the reading
        let bad = b"a\xC3(\xF0\x9F\xFFb";
        let text = Enc::Utf8.text(bad).into_owned();
        assert_eq!(Walk::new(&Enc::Utf8, bad, &text).to(text.find('b').unwrap()), 6);
        assert_eq!(Enc::Utf8.sync(5, "ä".as_bytes().split_at(1).1), 6);
        assert_eq!(Enc::Utf16(false).rows(b"a\0b", 0, 80).len(), 1);
    }

    #[test]
    fn line_numbers_across_parts() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("l.txt");
        let line = [b'x'; 1022]; // with its line end 1023 bytes: no MiB ends at a line end
        let mut data: Vec<u8> = vec![];
        for _ in 0..3000 {
            data.extend(line);
            data.push(b'\n');
        }
        std::fs::write(&p, &data).unwrap();
        let wait = |l: &Lines| {
            while !l.done() {
                std::thread::yield_now();
            }
        };
        let l = Lines::count(&p, &Enc::Utf8, None);
        wait(&l);
        assert_eq!((l.ends(), l.line_of(0), l.line_of(1023 * 2999 + 5)), (3000, Some(1), Some(3000)));
        for n in [2u64, 1026, 1027, 2050, 3000] {
            assert_eq!(l.start_of(n), Some((n - 1) * 1023));
        }
        assert_eq!((l.start_of(3001), l.start_of(3002), l.start_of(1)), (Some(3000 * 1023), None, None));
        // the file grows: the count goes on
        data.extend(b"\n\n");
        std::fs::write(&p, &data).unwrap();
        let l = Lines::count(&p, &Enc::Utf8, Some(&l));
        wait(&l);
        assert_eq!(l.ends(), 3002);
    }
}
