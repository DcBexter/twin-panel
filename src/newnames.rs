//! Names for new folders and files with placeholders: a text that starts with "<" is a mask like the ones of the
//! multi-rename window, "<5-10>test[C]" stands for several names at once.
use super::renamer::{made_name, Rule, Src};
use super::{address, egui, tr, Path};
use crate::more::Tip as _;
use regex::{Captures, Regex};
use rust_bausteine::look;
use std::sync::LazyLock;

/// As many names one text may stand for, and as many numbers are tried for a free one.
const MOST: usize = 10_000;

static RANGE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^<(\d{1,9})-(\d{1,9})>").unwrap());
/// `[C]`, `[C10+5:3]`, `["("C")"]`: the counter with start, step and digits, and the texts around it.
static COUNTER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"\[(?:"([^"]*)")?C(\d*)(\+\d+)?(:(?:\d+|a))?(?:"([^"]*)")?\]"#).unwrap());

/// What the placeholders speak of.
pub struct From<'a> {
    pub dir: &'a Path,
    /// the name under the cursor and its time
    pub name: &'a str,
    pub mtime: i64,
    /// the time now and its milliseconds
    pub now: (i64, u32),
    /// the text of the clipboard for [X]
    pub clip: &'a str,
}

/// The text typed for new names, taken apart; None = it cannot be read, or stands for too many names.
pub struct Mask<'a> {
    mask: &'a str,
    /// the first number, how many, and the digits of the longer one
    range: Option<(u64, usize, usize)>,
}

impl<'a> Mask<'a> {
    pub fn new(text: &'a str) -> Option<Mask<'a>> {
        let Some(m) = RANGE.captures(text) else {
            return Some(Mask { mask: text, range: None });
        };
        let (a, b): (u64, u64) = (m[1].parse().ok()?, m[2].parse().ok()?);
        let n = b.checked_sub(a)? as usize + 1;
        // the counter has ten digits at most
        let range = Some((a, n, m[1].len().max(m[2].len())));
        (n <= MOST).then_some(Mask { mask: &text[m[0].len() - 1..], range })
    }

    pub fn len(&self) -> usize {
        self.range.map_or(1, |r| r.1)
    }

    /// The name number `i`; None = what a placeholder asks for is not there. A text without "<" in front is
    /// the name itself.
    pub fn name(&self, i: usize, from: &From) -> Option<String> {
        // of a range the closing ">" is still there, else it is the "<" that says "mask"
        let Some(mask) = self.mask.strip_prefix(if self.range.is_some() { '>' } else { '<' }) else {
            return Some(self.mask.to_string());
        };
        let mask = COUNTER.replace_all(mask, |c: &Captures| self.counter(c, i));
        // what a variable holds is no mask
        let mut parts = mask.split("[%");
        let mut all = parts.next().unwrap_or("").to_string();
        for p in parts {
            match p.split_once("%]") {
                Some((var, rest)) => all += &(address::expand(&format!("%{var}%")).replace('[', "[[]") + rest),
                None => all += &format!("[%{p}"),
            }
        }
        // ponytail: [T1] counts for the whole text, not only from its place on
        let (mtime, ms) = if all.contains("[T1]") { (from.mtime, None) } else { (from.now.0, Some(from.now.1)) };
        let rule = Rule { name: all.replace("[T1]", ""), ext: String::new(), ..Rule::default() };
        made_name(
            &rule,
            &Src {
                dir: from.dir,
                name: from.name,
                mtime,
                ms,
                size: 0,
                is_dir: true,
                index: i,
                total: self.len(),
                clip: from.clip,
            },
        )
    }

    /// A counter as the multi-rename window knows it. One with texts around it is left out of the first name.
    fn counter(&self, c: &Captures, i: usize) -> String {
        let text = |n: usize| c.get(n).map_or("", |m| m.as_str());
        if i == 0 && (c.get(1).is_some() || c.get(5).is_some()) {
            return String::new();
        }
        let start = match (text(2), self.range) {
            ("", Some((a, ..))) => a.to_string(),
            ("", None) => "1".into(),
            (s, _) => s.into(),
        };
        let digits = match (text(4), self.range) {
            ("", Some((_, _, w))) => format!(":{w}"),
            (d, _) => d.to_string(),
        };
        format!("{}[C{start}{}{digits}]{}", text(1), text(3), text(5))
    }

    /// All names, or none when one cannot be made. A counter without a range takes the first number that is free.
    pub fn all(&self, from: &From, taken: &dyn Fn(&str) -> bool) -> Vec<String> {
        if self.range.is_none() && self.mask.starts_with('<') && COUNTER.is_match(self.mask) {
            let free = (0..MOST).map_while(|i| self.name(i, from)).find(|n| !taken(n));
            return free.into_iter().collect();
        }
        (0..self.len()).map(|i| self.name(i, from)).collect::<Option<_>>().unwrap_or_default()
    }
}

/// The button with the placeholders; a chosen one goes to the end of the text.
pub fn menu(ui: &mut egui::Ui, de: bool, text: &mut String) {
    look::menu_button(ui, "[ ]", |ui| {
        for (token, what_de, what_en) in [
            ("[Y]-[M]-[D]", "Datum", "Date"),
            ("[h]-[m]-[s]", "Uhrzeit", "Time"),
            (
                "[T1]",
                "Datum und Zeit der Datei unter dem Cursor statt jetzt",
                "Date and time of the file at the cursor",
            ),
            ("[N]", "Name unter dem Cursor", "Name at the cursor"),
            ("[P]", "Name dieses Ordners", "Name of this folder"),
            ("[C]", "nächste freie Nummer", "Next free number"),
            ("[\" (\"C\")\"]", "Nummer in Klammern, die erste ohne", "Number in brackets, the first without"),
            ("[%USERNAME%]", "Umgebungsvariable", "Environment variable"),
            ("[X]", "Text der Zwischenablage", "Text of the clipboard"),
        ] {
            if ui.button(format!("{token}   {}", tr(de, what_de, what_en))).clicked() {
                if !text.starts_with('<') {
                    text.insert(0, '<');
                }
                text.push_str(token);
                ui.close();
            }
        }
        if ui.button(format!("<1-10>   {}", tr(de, "mehrere: Nummern von bis", "Several: numbers from to"))).clicked() {
            let rest = text.trim_start_matches('<').to_string();
            let counter = if rest.contains("[C") { "" } else { "[C]" };
            *text = format!("<1-10>{rest}{counter}");
            ui.close();
        }
    })
    .response
    .tip(tr(de, "Platzhalter einfügen", "Insert a placeholder"));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn go(text: &str, taken: &[&str]) -> Vec<String> {
        // 0 and one day later, both in the middle of the day whatever the time zone
        let now = (43_200 + 86_400, 42);
        let from = From { dir: Path::new("x/here"), name: "old.txt", mtime: 43_200, now, clip: "a|b" };
        Mask::new(text).map(|m| m.all(&from, &|n| taken.contains(&n))).unwrap_or_default()
    }

    #[test]
    fn masks_for_new_names() {
        assert_eq!(go("plain [C]", &[]), ["plain [C]"]);
        assert_eq!(go("<<abc", &[]), ["<abc"]);
        assert_eq!(go("<8-10>t[C]", &[]), ["t08", "t09", "t10"]);
        assert_eq!(go("<1-3>t[C10+5:3].x", &[]), ["t010.x", "t015.x", "t020.x"]);
        assert_eq!(go("<1-3>t[\" (\"C\")\"]", &[]), ["t", "t (2)", "t (3)"]);
        assert_eq!(go("<t[C]", &["t1", "t2"]), ["t3"]);
        assert_eq!(go("<t[\"_\"C]", &["t"]), ["t_2"]);
        assert_eq!(go("<[Y]-[M]-[D] [N] [P]", &[]), ["1970-01-02 old here"]);
        assert_eq!(go("<[T1][D]", &[]), ["01"]);
        assert_eq!(go("<[X] [v]", &[]), ["a_b 042"]);
        // what a placeholder asks for is not there: no name, least of all the one under the cursor
        assert!(go("<x[T4][D]", &[]).is_empty() && go("<1-3>x[T4][C]", &[]).is_empty());
        assert_eq!(go("<[%NO_SUCH_NAME_HERE%]", &[]), ["%NO_SUCH_NAME_HERE%"]);
        assert!(go("<9-3>t[C]", &[]).is_empty() && go("<1-999999999>t[C]", &[]).is_empty());
    }
}
