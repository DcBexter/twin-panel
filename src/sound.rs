//! Title, artist, album, year and length of sound files: FLAC, Ogg (Vorbis, Opus) and MP4 (M4A), and the length of MP3.
//! The files come from anywhere: every length in them is checked against what is there, and no more than
//! `MOST` is ever held of one of their parts.
use super::Path;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};

/// Title, artist, album, year, description, track, genre, as `props` has them.
pub type Tag = [String; 7];

#[derive(Default, Debug, PartialEq)]
pub struct Sound {
    pub tag: Tag,
    pub secs: Option<u64>,
}

/// The first part of a list of names that is read; what is behind it (pictures, as a rule) does not count.
const MOST: u64 = 1 << 20;
/// Parts looked at on one level of a file.
const PARTS: usize = 10_000;

/// What the file says about itself; None when it is none of these kinds, or broken from the start.
pub fn read(path: &Path) -> Option<Sound> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    let how: fn(&mut File) -> Option<Sound> = match ext.as_str() {
        "flac" => flac,
        "ogg" | "oga" | "opus" => ogg,
        "m4a" | "m4b" | "mp4" => mp4,
        "mp3" => |f| Some(Sound { secs: mp3(f), ..Default::default() }),
        _ => return None,
    };
    how(&mut File::open(path).ok()?)
}

/// `n` bytes from `at` on, fewer at the end of the file.
fn part(f: &mut (impl Read + Seek), at: u64, n: u64) -> Option<Vec<u8>> {
    f.seek(SeekFrom::Start(at)).ok()?;
    let mut b = vec![];
    f.take(n.min(MOST)).read_to_end(&mut b).ok()?;
    Some(b)
}

fn high_first(b: &[u8]) -> u64 {
    b.iter().fold(0, |n, x| n << 8 | u64::from(*x))
}

fn low_first(b: &[u8]) -> u64 {
    b.iter().rev().fold(0, |n, x| n << 8 | u64::from(*x))
}

/// The bytes a version 2 ID3 tag takes at the start of a file.
fn id3_len(head: &[u8]) -> u64 {
    match head {
        [b'I', b'D', b'3', _, _, flags, a, b, c, d, ..] => {
            let size = [a, b, c, d].iter().fold(0u64, |n, x| n << 7 | u64::from(**x & 0x7F));
            10 + size + if flags & 0x10 != 0 { 10 } else { 0 }
        }
        _ => 0,
    }
}

/// The text goes into its slot; the first of several counts.
fn keep(tag: &mut Tag, slot: usize, text: &str) {
    let text = text.trim_matches(['\0', ' ', '\r', '\n']);
    // a date begins with the year
    let text = if slot == 3 && text.as_bytes().get(4) == Some(&b'-') { &text[..4] } else { text };
    if tag[slot].is_empty() {
        tag[slot] = text.to_string();
    }
}

/// `NAME=text` lines with their lengths in front, as FLAC, Vorbis and Opus keep them. A list that breaks off gives
/// what stands before.
fn comments(b: &[u8], tag: &mut Tag) -> Option<()> {
    const NAMES: [(&str, usize); 10] = [
        ("title", 0),
        ("artist", 1),
        ("album", 2),
        ("date", 3),
        ("year", 3),
        ("description", 4),
        ("comment", 4),
        ("tracknumber", 5),
        ("track", 5),
        ("genre", 6),
    ];
    let next = |b: &mut &[u8]| {
        let (n, rest) = b.split_at_checked(4)?;
        let (one, rest) = rest.split_at_checked(usize::try_from(low_first(n)).ok()?)?;
        *b = rest;
        Some(String::from_utf8_lossy(one).into_owned())
    };
    let mut b = b;
    next(&mut b)?; // the program that wrote the list
    b = b.get(4..)?; // the number of lines: the lines themselves tell it too
    while let Some(line) = next(&mut b) {
        let Some((name, text)) = line.split_once('=') else { continue };
        if let Some((_, slot)) = NAMES.iter().find(|n| name.eq_ignore_ascii_case(n.0)) {
            keep(tag, *slot, text);
        }
    }
    Some(())
}

fn flac(f: &mut (impl Read + Seek)) -> Option<Sound> {
    // some programs put the tag of an MP3 in front
    let mut at = id3_len(&part(f, 0, 10)?);
    if part(f, at, 4)? != b"fLaC" {
        return None;
    }
    at += 4;
    let mut s = Sound::default();
    for _ in 0..PARTS {
        let head = part(f, at, 4)?;
        if head.len() < 4 {
            break;
        }
        let len = high_first(&head[1..]);
        match head[0] & 0x7F {
            0 => {
                let b = part(f, at + 4, 18)?;
                let b = b.get(10..18)?;
                let (rate, all) = (high_first(&b[..3]) >> 4, high_first(&b[3..]) & 0xF_FFFF_FFFF);
                s.secs = all.checked_div(rate).filter(|_| all > 0);
            }
            4 => _ = comments(&part(f, at + 4, len)?, &mut s.tag),
            _ => {}
        }
        at += 4 + len;
        // the highest bit marks the last part before the sound
        if head[0] & 0x80 != 0 {
            break;
        }
    }
    Some(s)
}

/// The head of a page of an Ogg file: its time stamp, the stream it belongs to, and the lengths of its pieces.
fn page(b: &[u8]) -> Option<(u64, u64, &[u8])> {
    if b.len() < 27 || &b[..5] != b"OggS\0" {
        return None;
    }
    Some((low_first(&b[6..14]), low_first(&b[14..18]), b.get(27..27 + usize::from(b[26]))?))
}

/// The first two packets of the first stream of an Ogg file, and the number of the stream.
fn packets(f: &mut (impl Read + Seek)) -> Option<([Vec<u8>; 2], u64)> {
    let (mut out, mut k, mut at, mut mine) = ([vec![], vec![]], 0, 0, None);
    for _ in 0..PARTS {
        let head = part(f, at, 27 + 255)?;
        let Some((_, stream, pieces)) = page(&head) else { break };
        let body = at + 27 + pieces.len() as u64;
        let len = pieces.iter().map(|n| u64::from(*n)).sum();
        at = body + len;
        if *mine.get_or_insert(stream) != stream {
            continue;
        }
        let b = part(f, body, len)?;
        let mut b = &b[..];
        for n in pieces {
            let (piece, rest) = b.split_at_checked(usize::from(*n))?;
            out[k].extend(piece);
            b = rest;
            // a piece that is not full ends its packet; of a very long one the beginning will do
            if *n < 255 || out[k].len() as u64 > MOST {
                k += 1;
            }
            if k == 2 {
                return Some((out, mine?));
            }
        }
    }
    None
}

fn ogg(f: &mut (impl Read + Seek)) -> Option<Sound> {
    let ([head, list], stream) = packets(f)?;
    // the rate of the time stamps, and what of them is no sound
    let (rate, skip, list) = if head.starts_with(b"\x01vorbis") {
        (low_first(head.get(12..16)?), 0, list.strip_prefix(b"\x03vorbis")?)
    } else if head.starts_with(b"OpusHead") {
        (48_000, low_first(head.get(10..12)?), list.strip_prefix(b"OpusTags")?)
    } else {
        return None;
    };
    let mut s = Sound::default();
    comments(list, &mut s.tag);
    // the last page has the time at its end; no page is longer than this
    let len = f.seek(SeekFrom::End(0)).ok()?;
    let b = part(f, len.saturating_sub(66_000), 66_000)?;
    let last = b.windows(4).enumerate().rev().filter(|w| w.1 == b"OggS").find_map(|w| {
        let (time, from, _) = page(&b[w.0..])?;
        (from == stream && i64::try_from(time).is_ok()).then_some(time)
    });
    s.secs = last.and_then(|t| t.saturating_sub(skip).checked_div(rate));
    Some(s)
}

/// One box of an MP4 file: its name, and where its content begins and ends.
type Atom = ([u8; 4], u64, u64);

/// The boxes between two places.
fn atoms(f: &mut (impl Read + Seek), mut at: u64, end: u64) -> Vec<Atom> {
    let mut v = vec![];
    while at + 8 <= end && v.len() < PARTS {
        let Some(h) = part(f, at, 16).filter(|h| h.len() >= 8) else { break };
        let (len, head) = match high_first(&h[..4]) {
            0 => (end - at, 8),
            1 if h.len() == 16 => (high_first(&h[8..]), 16),
            n => (n, 8),
        };
        let Some(next) = at.checked_add(len).filter(|n| len >= head && *n <= end) else { break };
        v.push(([h[4], h[5], h[6], h[7]], at + head, next));
        at = next;
    }
    v
}

fn mp4(f: &mut (impl Read + Seek)) -> Option<Sound> {
    let len = f.seek(SeekFrom::End(0)).ok()?;
    let find = |v: Vec<Atom>, name: &[u8; 4]| v.into_iter().find(|a| a.0 == *name);
    let top = atoms(f, 0, len);
    top.first().filter(|a| &a.0 == b"ftyp")?;
    let (_, from, to) = find(top, b"moov")?;
    let moov = atoms(f, from, to);
    let mut s = Sound::default();
    if let Some(m) = find(moov.clone(), b"mvhd") {
        s.secs = mp4_secs(&part(f, m.1, 32)?);
    }
    // moov, udta, meta, ilst: one in the other; meta begins with four bytes of its own
    let mut at = moov;
    for (name, own) in [(b"udta", 0), (b"meta", 4), (b"ilst", 0)] {
        let Some(a) = find(at, name) else { return Some(s) };
        at = atoms(f, a.1 + own, a.2);
    }
    for a in at {
        let Some(slot) = mp4_slot(a.0) else { continue };
        if let Some(d) = find(atoms(f, a.1, a.2), b"data") {
            let b = part(f, d.1, d.2 - d.1)?;
            if let Some(b) = b.get(8..) {
                keep(&mut s.tag, slot, &mp4_text(a.0, b));
            }
        }
    }
    Some(s)
}

/// The length out of the head of the film: version 1 has long numbers.
fn mp4_secs(b: &[u8]) -> Option<u64> {
    let (rate, all) =
        if *b.first()? == 1 { (b.get(20..24)?, b.get(24..32)?) } else { (b.get(12..16)?, b.get(16..20)?) };
    high_first(all).checked_div(high_first(rate))
}

fn mp4_slot(name: [u8; 4]) -> Option<usize> {
    Some(match &name {
        b"\xA9nam" => 0,
        b"\xA9ART" => 1,
        b"\xA9alb" => 2,
        b"\xA9day" => 3,
        b"\xA9cmt" | b"desc" => 4,
        b"trkn" => 5,
        b"\xA9gen" | b"gnre" => 6,
        _ => return None,
    })
}

fn mp4_text(name: [u8; 4], b: &[u8]) -> String {
    match &name {
        // two numbers: the track, and how many there are
        b"trkn" => b.get(2..4).map_or(0, high_first).to_string(),
        // the number in the list of ID3, plus one
        b"gnre" => high_first(b.get(..2).unwrap_or_default()).saturating_sub(1).to_string(),
        _ => String::from_utf8_lossy(b).into_owned(),
    }
}

/// A frame of an MP3: samples, bits a second, samples a second, its length, and where a table of the whole file may be.
struct Frame {
    samples: u64,
    bits: u64,
    rate: u64,
    len: usize,
    table: usize,
}

fn frame(b: &[u8]) -> Option<Frame> {
    const FAST: [u64; 14] = [32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320];
    const SLOW: [u64; 14] = [8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160];
    let [0xFF, b1, b2, b3, ..] = *b else { return None };
    // eleven bits that are set, and layer III
    if b1 & 0xE6 != 0xE2 {
        return None;
    }
    let version = b1 >> 3 & 3; // 3 = MPEG 1, 2 = MPEG 2, 0 = MPEG 2.5
    let first = version == 3;
    let half = [2, 0, 1, 0][usize::from(version)];
    let rate = [44_100u64, 48_000, 32_000].get(usize::from(b2 >> 2 & 3)).filter(|_| version != 1)? >> half;
    let kbits = (if first { FAST } else { SLOW }).get(usize::from(b2 >> 4).checked_sub(1)?).copied()?;
    let samples = if first { 1152 } else { 576 };
    let len = samples / 8 * kbits * 1000 / rate + u64::from(b2 >> 1 & 1);
    let table = match (first, b3 >> 6 == 3) {
        (true, false) => 36,
        (true, true) | (false, false) => 21,
        (false, true) => 13,
    };
    Some(Frame { samples, bits: kbits * 1000, rate, len: len as usize, table })
}

/// The length of an MP3 in seconds: by the table in its first frame, or by its size when every frame has the same.
// ponytail: a file whose frames differ and that has no table gets a wrong length; the way out is to read every frame
fn mp3(f: &mut (impl Read + Seek)) -> Option<u64> {
    let start = id3_len(&part(f, 0, 10)?);
    let b = part(f, start, 64 << 10)?;
    // a real frame has another one right behind it
    let (at, fr) = (0..b.len()).find_map(|i| {
        let fr = frame(&b[i..])?;
        b.get(i + fr.len..).is_none_or(|n| n.len() < 4 || frame(n).is_some()).then_some((i, fr))
    })?;
    let b = &b[at..];
    let number = |from: usize| b.get(from..from + 4).map(high_first).filter(|n| *n > 0);
    let table = match b.get(fr.table..fr.table + 8) {
        Some([b'X', b'i', b'n', b'g', .., has] | [b'I', b'n', b'f', b'o', .., has]) if has & 1 != 0 => {
            number(fr.table + 8)
        }
        _ if b.get(36..40) == Some(b"VBRI") => number(36 + 14),
        _ => None,
    };
    if let Some(n) = table {
        return Some(n * fr.samples / fr.rate);
    }
    let len = f.seek(SeekFrom::End(0)).ok()?;
    Some(len.saturating_sub(start + at as u64) * 8 / fr.bits)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn low(n: usize) -> [u8; 4] {
        (n as u32).to_le_bytes()
    }

    fn list(lines: &[&str]) -> Vec<u8> {
        let mut b = [&low(4)[..], b"made", &low(lines.len())].concat();
        lines.iter().for_each(|l| b.extend([&low(l.len())[..], l.as_bytes()].concat()));
        b
    }

    fn lines() -> Vec<u8> {
        list(&["TITLE=Lied", "Artist=Ä & B", "artist=C", "album=Platte", "DATE=2003-05-01", "x", "TRACKNUMBER=7"])
    }

    fn ogg_page(stream: u32, time: i64, packets: &[&[u8]], open: bool) -> Vec<u8> {
        let mut pieces = vec![];
        for (k, p) in packets.iter().enumerate() {
            pieces.extend(vec![255u8; p.len() / 255]);
            if !(open && k + 1 == packets.len()) {
                pieces.push((p.len() % 255) as u8);
            }
        }
        let mut b = b"OggS\0\0".to_vec();
        b.extend(time.to_le_bytes());
        b.extend(stream.to_le_bytes());
        b.extend([0; 8]);
        b.push(pieces.len() as u8);
        b.extend(pieces);
        packets.iter().for_each(|p| b.extend(*p));
        b
    }

    fn atom(name: &[u8; 4], body: &[u8]) -> Vec<u8> {
        [&(body.len() as u32 + 8).to_be_bytes()[..], name, body].concat()
    }

    type Reader = fn(&mut Cursor<Vec<u8>>) -> Option<Sound>;

    /// Every file with its reader.
    fn files() -> Vec<(Reader, Vec<u8>)> {
        let mut info = vec![0u8; 34];
        // 44,100 a second and 44,100 * 205 samples
        info[10..18].copy_from_slice(&((44_100u64 << 44) | (44_100 * 205)).to_be_bytes());
        let block = |kind: u8, b: &[u8]| [&[kind][..], &(b.len() as u32).to_be_bytes()[1..], b].concat();
        let flac_file = [
            b"ID3\x04\0\0\0\0\0\x05xxxxx".to_vec(),
            b"fLaC".to_vec(),
            block(0, &info),
            block(6, &[9; 3000]),
            block(0x84, &lines()),
            vec![1; 50],
        ];
        let head = [&b"\x01vorbis\0\0\0\0\x02"[..], &44_100u32.to_le_bytes(), &[0; 14]].concat();
        let names = [&b"\x03vorbis"[..], &lines()].concat();
        // the list of names goes over two pages, and another stream lies between them
        let long = [names, vec![0; 600]].concat();
        let vorbis = [
            ogg_page(1, 0, &[&head], false),
            ogg_page(1, -1, &[&long[..510]], true),
            ogg_page(2, 9_999_999, &[b"other"], false),
            ogg_page(1, 0, &[&long[510..], b"\x05vorbis"], false),
            ogg_page(1, 44_100 * 205 + 3, &[&[7; 100]], false),
            ogg_page(2, 9_999_999, &[b"other"], false),
        ];
        let opus = [
            ogg_page(5, 0, &[b"OpusHead\x01\x02\x38\x01\x44\xAC\0\0\0\0\0"], false),
            ogg_page(5, 0, &[&[&b"OpusTags"[..], &lines()].concat()], false),
            ogg_page(5, 48_000 * 205 + 312, &[&[7; 100]], false),
        ];
        let data = |b: &[u8]| atom(b"data", &[&[0, 0, 0, 1, 0, 0, 0, 0][..], b].concat());
        let ilst = [
            atom(b"covr", &data(&[3; 5000])),
            atom(b"\xA9nam", &data(b"Lied")),
            atom(b"\xA9ART", &data("Ä & B".as_bytes())),
            atom(b"\xA9alb", &data(b"Platte")),
            atom(b"\xA9day", &data(b"2003-05-01T07:00:00Z")),
            atom(b"trkn", &data(&[0, 0, 0, 7, 0, 9, 0, 0])),
        ];
        let meta = atom(b"meta", &[&[0; 4][..], &atom(b"hdlr", &[0; 25]), &atom(b"ilst", &ilst.concat())].concat());
        let mvhd = [&[0u8; 12][..], &1000u32.to_be_bytes(), &205_900u32.to_be_bytes(), &[0; 80]].concat();
        let moov = [atom(b"mvhd", &mvhd), atom(b"trak", &[0; 40]), atom(b"udta", &meta)].concat();
        let film = [atom(b"ftyp", b"M4A \0\0\0\0"), atom(b"mdat", &[1; 999]), atom(b"moov", &moov)];
        vec![(flac, flac_file.concat()), (ogg, vorbis.concat()), (ogg, opus.concat()), (mp4, film.concat())]
    }

    #[test]
    fn names_and_length_of_every_kind() {
        let want = ["Lied", "Ä & B", "Platte", "2003", "", "7", ""].map(String::from);
        for (n, (how, b)) in files().into_iter().enumerate() {
            assert_eq!(how(&mut Cursor::new(b)), Some(Sound { tag: want.clone(), secs: Some(205) }), "{n}");
        }
    }

    #[test]
    fn broken_files_end_the_reading() {
        for (how, b) in files() {
            for cut in (0..b.len()).step_by(7) {
                how(&mut Cursor::new(b[..cut].to_vec()));
            }
            // every length in the file wrong once, and a wrong kind of file for the reader
            for k in 0..b.len().min(1500) {
                for v in [0, 1, 0x7F, 0xFF] {
                    let mut bad = b.clone();
                    bad[k] = v;
                    how(&mut Cursor::new(bad.clone()));
                    if k < 40 {
                        flac(&mut Cursor::new(bad.clone()));
                        ogg(&mut Cursor::new(bad.clone()));
                        mp4(&mut Cursor::new(bad.clone()));
                        mp3(&mut Cursor::new(bad));
                    }
                }
            }
        }
    }

    #[test]
    fn length_of_an_mp3() {
        // 128 kbit, 44.1 kHz, stereo: 417 bytes a frame; ten seconds
        let one = [&[0xFF, 0xFB, 0x90, 0x00][..], &[0; 413]].concat();
        let tag = b"ID3\x03\0\0\0\0\0\x05\xFF\xFB\x90\0\0";
        let plain = [&tag[..], &one.repeat(384)].concat();
        assert_eq!(mp3(&mut Cursor::new(plain)), Some(10));
        // the table counts, not the size
        for (at, name) in [(36, &b"Xing\0\0\0\x01"[..]), (36, &b"VBRI\0\x01\0\0\0\0\0\0\0\0"[..])] {
            let mut first = one.clone();
            first[at..at + name.len()].copy_from_slice(name);
            first[at + name.len()..][..4].copy_from_slice(&3829u32.to_be_bytes());
            assert_eq!(mp3(&mut Cursor::new([first, one.clone()].concat())), Some(100));
        }
        // MPEG 2, 22.05 kHz, 64 kbit, mono
        let slow = [&[0xFF, 0xF3, 0x80, 0xC0][..], &[0; 204]].concat();
        assert_eq!(mp3(&mut Cursor::new(slow.repeat(385))), Some(10));
        assert_eq!(mp3(&mut Cursor::new(b"no sound at all".repeat(9))), None);
    }
}
