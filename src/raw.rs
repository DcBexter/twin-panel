//! File names that are not UTF-8. Outside Windows a name is any row of bytes; the lists, fields and settings keep text.
//! A byte that is no text becomes a character of its own from a range for private use, and goes back to the byte where
//! the text becomes a path again. Two names never look the same, so nothing is ever done to another file.
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// The characters for the bytes 0x80 to 0xFF. The last private range: fonts put their own signs into the first ones.
#[cfg(unix)]
const FROM: u32 = 0x10_F700;

/// The byte a character stands for.
#[cfg(unix)]
fn byte(c: char) -> Option<u8> {
    (c as u32).checked_sub(FROM + 0x80).filter(|n| *n < 0x80).map(|n| n as u8 + 0x80)
}

/// A name or path as text that leads back to it.
pub trait Raw {
    fn text(&self) -> String;
}

impl<T: AsRef<OsStr> + ?Sized> Raw for T {
    fn text(&self) -> String {
        let s = self.as_ref();
        #[cfg(unix)]
        if s.to_str().is_none_or(|t| t.contains(|c| byte(c).is_some())) {
            let put =
                |out: &mut String, b: &[u8]| out.extend(b.iter().filter_map(|b| char::from_u32(FROM + *b as u32)));
            let mut out = String::new();
            for part in s.as_encoded_bytes().utf8_chunks() {
                for c in part.valid().chars() {
                    // a name that really has one of these characters is written byte by byte too
                    match byte(c) {
                        Some(_) => put(&mut out, c.encode_utf8(&mut [0; 4]).as_bytes()),
                        None => out.push(c),
                    }
                }
                put(&mut out, part.invalid());
            }
            return out;
        }
        s.to_string_lossy().into_owned()
    }
}

/// The path a text stands for.
pub fn path(text: &str) -> PathBuf {
    #[cfg(unix)]
    if text.contains(|c| byte(c).is_some()) {
        let mut out = Vec::with_capacity(text.len());
        for c in text.chars() {
            match byte(c) {
                Some(b) => out.push(b),
                None => out.extend(c.encode_utf8(&mut [0; 4]).as_bytes()),
            }
        }
        return PathBuf::from(<std::ffi::OsString as std::os::unix::ffi::OsStringExt>::from_vec(out));
    }
    text.into()
}

/// `Path::join` for a name or path from a list or a field.
pub trait At {
    fn at(&self, name: impl AsRef<str>) -> PathBuf;
}

impl At for Path {
    fn at(&self, name: impl AsRef<str>) -> PathBuf {
        self.join(path(name.as_ref()))
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::ffi::OsStrExt;

    #[test]
    fn every_name_comes_back() {
        let names: [&[u8]; 7] = [
            b"a.txt",
            "ä€😀".as_bytes(),
            b"\xff",
            b"caf\xe9.txt",
            "x\u{10f7ff}".as_bytes(),
            b"\xf4\x8f\x9e",
            b"\x80\xc3",
        ];
        for n in names {
            let text = OsStr::from_bytes(n).text();
            assert_eq!(path(&text).as_os_str().as_bytes(), n, "{text:?}");
        }
        // what looks alike elsewhere stays apart
        let all: std::collections::HashSet<_> = names.iter().map(|n| OsStr::from_bytes(n).text()).collect();
        assert_eq!((all.len(), OsStr::from_bytes(b"\xff").text() != "\u{fffd}"), (7, true));
        assert_eq!(Path::new("/a").at("b\u{10f7e9}").as_os_str().as_bytes(), b"/a/b\xe9");
        assert_eq!(Path::new("/a").at("/c"), Path::new("/c"));
    }
}
