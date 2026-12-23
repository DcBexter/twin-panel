//! Regular-expression search of the text views: the pattern, whole words, and the hit after or before a place.
use regex::{Regex, RegexBuilder};

/// The pattern as a regex. `case` counts the letters' case; `words` wraps the pattern in word boundaries.
pub fn compile(pat: &str, case: bool, words: bool) -> Result<Regex, regex::Error> {
    let body = if words { format!(r"\b(?:{pat})\b") } else { pat.to_string() };
    RegexBuilder::new(&body).case_insensitive(!case).build()
}

/// The first hit that starts at or after `from`, as its byte range. Empty hits do not count.
pub fn next(re: &Regex, text: &str, from: usize) -> Option<(usize, usize)> {
    let mut at = (from..=text.len()).find(|i| text.is_char_boundary(*i))?;
    loop {
        let m = re.find_at(text, at)?;
        if m.end() > m.start() {
            return Some((m.start(), m.end()));
        }
        at = m.start() + text[m.start()..].chars().next()?.len_utf8();
    }
}

/// The last hit that starts before `before`, as its byte range. Empty hits do not count.
pub fn prev(re: &Regex, text: &str, before: usize) -> Option<(usize, usize)> {
    re.find_iter(text)
        .take_while(|m| m.start() < before)
        .filter(|m| m.end() > m.start())
        .last()
        .map(|m| (m.start(), m.end()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_forward_and_backward_and_whole_words() {
        let t = "cat concat CAT x";
        let re = compile("cat", false, false).unwrap();
        assert_eq!(next(&re, t, 1), Some((7, 10)));
        assert_eq!(prev(&re, t, 15), Some((11, 14)));
        assert_eq!(prev(&re, t, 0), None);
        let words = compile("cat", true, true).unwrap();
        assert_eq!(next(&words, t, 0), Some((0, 3)));
        assert_eq!(next(&words, t, 1), None);
        assert!(compile("(", true, false).is_err());
    }
}
