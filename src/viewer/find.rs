//! What a search looks for, as one regular expression over the letters or over the bytes of a file.
use super::Find;
use regex::{bytes, Regex, RegexBuilder};

#[derive(Clone)]
pub enum Pat {
    Text(Regex),
    Bytes(bytes::Regex),
}

fn is_word(c: Option<char>) -> bool {
    c.is_some_and(|c| c.is_alphanumeric() || c == '_')
}

/// `body` as a whole word; plain text asks for a word's edge only where it has a letter there itself.
fn whole(body: &str, f: &Find) -> String {
    let edge = |c: Option<char>| if f.regex || is_word(c) { r"\b" } else { "" };
    format!("{}(?:{body}){}", edge(f.text.chars().next()), edge(f.text.chars().next_back()))
}

/// The search over letters. The error is the text of the regex library.
pub fn text(f: &Find) -> Result<Pat, String> {
    let body = if f.regex { f.text.clone() } else { regex::escape(&f.text) };
    let body = if f.words { whole(&body, f) } else { body };
    // a line can also end with CR LF
    let re = RegexBuilder::new(&body).case_insensitive(!f.case).multi_line(true).crlf(true).build();
    re.map(Pat::Text).map_err(|e| e.to_string())
}

fn hex(b: u8) -> String {
    format!("\\x{b:02X}")
}

/// The search over bytes; `chars` is the letter each byte is shown as.
pub fn bytes(f: &Find, chars: &[char]) -> Result<Pat, String> {
    let body: String = if f.regex {
        regex_bytes(&f.text, chars)
    } else {
        f.text.chars().map(|c| plain_byte(c, chars, f.case)).collect()
    };
    let body = if f.words { whole(&body, f) } else { body };
    build_bytes(&body, !f.case)
}

/// A letter of a plain search over bytes; `case` = upper and lower case differ.
fn plain_byte(c: char, chars: &[char], case: bool) -> String {
    // a dot stands for what cannot be drawn, but only a dot is looked for
    if c.is_ascii() && !c.is_alphabetic() {
        return hex(c as u8);
    }
    let same = |a: char, b: char| a == b || (!case && a.to_lowercase().eq(b.to_lowercase()));
    // every byte that shows the letter; one that no byte shows is never found
    let hits: String = (0..=255u8).filter(|b| same(chars[*b as usize], c)).map(hex).collect();
    if hits.is_empty() {
        "[a&&b]".into()
    } else {
        format!("[{hits}]")
    }
}

/// A regular expression as one over bytes.
fn regex_bytes(text: &str, chars: &[char]) -> String {
    // letters beyond ASCII are the bytes they are shown for
    let byte = |c: char| (128..=255u8).find(|b| chars[*b as usize] == c).map_or(c.to_string(), hex);
    text.chars().map(|c| if c.is_ascii() { c.to_string() } else { byte(c) }).collect()
}

fn build_bytes(body: &str, any_case: bool) -> Result<Pat, String> {
    let re = bytes::RegexBuilder::new(body).unicode(false).case_insensitive(any_case).multi_line(true).build();
    re.map(Pat::Bytes).map_err(|e| e.to_string())
}

/// The search for the bytes written as hex pairs; None when they are none.
pub fn pairs(text: &str) -> Option<Pat> {
    let digits: String = text.split_whitespace().collect();
    if digits.is_empty() || !digits.len().is_multiple_of(2) || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let body: String =
        digits.as_bytes().as_chunks::<2>().0.iter().map(|p| format!("\\x{}", String::from_utf8_lossy(p))).collect();
    build_bytes(&body, false).ok()
}

/// The first hit that starts at or after `from`, as its byte range. Empty hits do not count.
pub fn next(re: &Regex, text: &str, from: usize) -> Option<(usize, usize)> {
    let mut at = (from..=text.len()).find(|i| text.is_char_boundary(*i))?;
    loop {
        let m = re.find_at(text, at)?;
        if !m.is_empty() {
            return Some((m.start(), m.end()));
        }
        at = m.start() + text[m.start()..].chars().next()?.len_utf8();
    }
}

/// The last hit that starts before `before`, as its byte range. Empty hits do not count.
pub fn prev(re: &Regex, text: &str, before: usize) -> Option<(usize, usize)> {
    let hits = re.find_iter(text).take_while(|m| m.start() < before);
    hits.filter(|m| !m.is_empty()).last().map(|m| (m.start(), m.end()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(text: &str) -> Find {
        Find { text: text.into(), ..Default::default() }
    }

    #[test]
    fn letters_forward_backward_and_whole_words() {
        let t = "cat concat CAT x\r\n(ß.";
        let re = |f: &Find| match text(f) {
            Ok(Pat::Text(re)) => re,
            _ => panic!("no expression"),
        };
        assert_eq!(next(&re(&f("cat")), t, 1), Some((7, 10)));
        assert_eq!(prev(&re(&f("cat")), t, 15), Some((11, 14)));
        assert_eq!(prev(&re(&f("cat")), t, 0), None);
        let words = Find { case: true, words: true, ..f("cat") };
        assert_eq!((next(&re(&words), t, 0), next(&re(&words), t, 1)), (Some((0, 3)), None));
        // plain text is taken as it is, also with "whole words" and signs at its edges
        assert_eq!(next(&re(&Find { words: true, ..f("(ß.") }), t, 0), Some((18, 22)));
        assert_eq!(next(&re(&Find { regex: true, ..f("x$") }), t, 0), Some((15, 16)));
        assert_eq!(next(&re(&Find { regex: true, ..f("q*") }), t, 0), None);
        assert!(text(&Find { regex: true, ..f("(") }).is_err());
    }

    #[test]
    fn bytes_by_letter_and_by_number() {
        let mut chars: Vec<char> = (0..=255u8).map(char::from).collect();
        chars[0] = '.';
        let hit = |p: Pat, b: &[u8]| match p {
            Pat::Bytes(re) => re.find(b).map(|m| (m.start(), m.end())),
            Pat::Text(_) => None,
        };
        assert_eq!(hit(bytes(&f("ä."), &chars).unwrap(), b"\xE4\0\xC4."), Some((2, 4)));
        assert_eq!(hit(bytes(&Find { case: true, ..f("ä") }, &chars).unwrap(), b"\xC4"), None);
        assert_eq!(hit(bytes(&f("€"), &chars).unwrap(), b"abc"), None);
        assert_eq!(hit(bytes(&Find { regex: true, ..f("[äb]+") }, &chars).unwrap(), b"a\xE4b"), Some((1, 3)));
        assert_eq!(hit(pairs("0a FF").unwrap(), b"\x0A\x0A\xFF"), Some((1, 3)));
        assert!(pairs("0").is_none() && pairs("0g").is_none() && pairs("").is_none());
    }
}
