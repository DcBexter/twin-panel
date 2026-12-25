//! Keys and aliases the person gives a command of their own: their names, the ones pressed, and the little form for them on
//! the settings page "Tasten und Rückfragen".
use super::{conf, conf_data, egui, marks, sys, tr, App, Key};
use crate::conf::Win;
use crate::conf_data::Ctl;

/// The controls of the little form on the page "Tasten und Rückfragen"; what they hold never reaches the settings file.
const FORM: [&str; 8] = [
    "diverses.strg",
    "diverses.alt",
    "diverses.umschalt",
    "diverses.win",
    "diverses.taste",
    "diverses.alias",
    "diverses.befehl",
    "diverses.parameter",
];

const NO_CMD: (&str, &str) = ("Wie bisher (kein eigener Befehl)", "As before (no command of your own)");

/// Keys that type a sign, by the place it has on a US keyboard: on a German one [ is Ü, ; is Ö and ' is Ä. They can be
/// redefined only with Ctrl or Alt, alone they arrive as text.
const SIGNS: [(Key, &str); 10] = [
    (Key::Comma, ","),
    (Key::Period, "."),
    (Key::Semicolon, ";"),
    (Key::Quote, "'"),
    (Key::OpenBracket, "["),
    (Key::CloseBracket, "]"),
    (Key::Backslash, "\\"),
    (Key::Slash, "/"),
    (Key::Equals, "="),
    (Key::Backtick, "`"),
];

/// The key the system calls number `vk`, as the key table writes it: what it types, or else its place.
pub fn sign_of(vk: u32) -> Option<&'static str> {
    let (typed, place) = sys::key_place(vk);
    // the places of [ ] ; ' ` \ = on the board; the others type what they are called everywhere
    let at = [(0x1A, "["), (0x1B, "]"), (0x27, ";"), (0x28, "'"), (0x29, "`"), (0x2B, "\\"), (0x0D, "=")];
    let named = |c: char| {
        let s = c.to_string();
        SIGNS.iter().map(|k| k.1).chain(["+", "-"]).find(|n| *n == s)
    };
    typed.and_then(named).or_else(|| at.iter().find(|p| p.0 == place).map(|p| p.1))
}

/// The names of the keys that can be redefined, as the settings file and the key table write them.
pub fn key_names() -> Vec<&'static str> {
    let c = conf_data::PAGES.iter().flat_map(|p| p.ctls).find(|c| c.key == "diverses.taste");
    // "EINF (INS)" is INS
    c.map_or(vec![], |c| c.items_en.split('|').collect())
}

pub fn combo(ctrl: bool, alt: bool, shift: bool, win: bool, key: &str) -> String {
    let m = [(ctrl, "CTRL+"), (alt, "ALT+"), (shift, "SHIFT+"), (win, "WIN+")];
    m.iter().filter(|m| m.0).map(|m| m.1).collect::<String>() + key
}

fn key_name(k: Key, m: egui::Modifiers) -> Option<&'static str> {
    let n = match k {
        Key::Insert => "INS",
        Key::Delete => "DEL",
        Key::Home => "HOME",
        Key::End => "END",
        Key::PageUp => "PGUP",
        Key::PageDown => "PGDN",
        Key::Space => "SPACE",
        Key::Backspace => "BACK",
        Key::Tab => "TAB",
        Key::ArrowLeft => "LEFT",
        Key::ArrowRight => "RIGHT",
        Key::ArrowUp => "UP",
        Key::ArrowDown => "DOWN",
        // with Ctrl or Alt; alone they arrive as text. The * has no key of its own in egui, see `star_key`
        Key::Plus if m.ctrl || m.alt => "+",
        Key::Minus if m.ctrl || m.alt => "-",
        Key::Plus | Key::Minus => return None,
        k => match SIGNS.iter().find(|s| s.0 == k) {
            Some(s) if m.ctrl || m.alt => s.1,
            Some(_) => return None,
            None => k.name(),
        },
    };
    key_names().into_iter().find(|x| *x == n)
}

/// The keys of the main keyboard that type a * with Shift (US and many others: 8, German: the one right of Ü):
/// egui tells only the key, not the sign, and with Ctrl it gives no text.
fn star_key(k: Key, m: egui::Modifiers) -> bool {
    m.ctrl && m.shift && matches!(k, Key::Num8 | Key::CloseBracket)
}

/// Windows: the * of the number pad went down; egui passes nothing on for it.
#[cfg(windows)]
static NUM_STAR: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Was the * of the number pad pressed since the last call?
// ponytail: Windows only; elsewhere Ctrl with that key never reaches the program, the * of the main keyboard does
pub fn num_star() -> bool {
    #[cfg(windows)]
    {
        NUM_STAR.swap(false, std::sync::atomic::Ordering::Relaxed)
    }
    #[cfg(not(windows))]
    false
}

/// Looks at every message before the window gets it, for `num_star`.
#[cfg(windows)]
pub fn watch_num_star(options: &mut eframe::NativeOptions) {
    use winit::platform::windows::EventLoopBuilderExtWindows;
    /// The start of a MSG.
    #[repr(C)]
    struct Msg {
        window: isize,
        message: u32,
        key: usize,
    }
    const KEY_DOWN: [u32; 2] = [0x100, 0x104];
    const MULTIPLY: usize = 0x6A;
    options.event_loop_builder = Some(Box::new(|builder| {
        builder.with_msg_hook(|msg| {
            // SAFETY: winit hands over the MSG it has just taken from the queue
            let m = unsafe { &*msg.cast::<Msg>() };
            if KEY_DOWN.contains(&m.message) && m.key == MULTIPLY {
                NUM_STAR.store(true, std::sync::atomic::Ordering::Relaxed);
            }
            false // the window gets it as always
        });
    }));
}

/// Linux: the Super key is no modifier for egui, only a key that is held; from here on it counts as the command key.
pub fn with_super(ctx: &egui::Context, m: egui::Modifiers) -> egui::Modifiers {
    let held = cfg!(all(unix, not(target_os = "macos")))
        && ctx.input(|i| i.key_down(Key::SuperLeft) || i.key_down(Key::SuperRight));
    egui::Modifiers { mac_cmd: m.mac_cmd || held, ..m }
}

/// Is a Windows (macOS: command) key held?
fn win_key(m: egui::Modifiers) -> bool {
    #[cfg(windows)]
    {
        #[link(name = "user32")]
        extern "system" {
            fn GetAsyncKeyState(key: i32) -> i16;
        }
        let _ = m;
        // SAFETY: a plain query of the keyboard state, no pointers
        unsafe { GetAsyncKeyState(0x5B) < 0 || GetAsyncKeyState(0x5C) < 0 }
    }
    #[cfg(not(windows))]
    {
        m.mac_cmd
    }
}

/// "command parameter" of the records `name`, by their first field.
pub fn lines_of(set: &conf::Settings, name: &str) -> Vec<(String, String)> {
    let line = |r: Vec<String>| {
        let par = r.get(2).map_or("", String::as_str);
        (r[0].clone(), format!("{} {par}", r.get(1).map_or("", String::as_str)).trim().to_string())
    };
    set.recs(name).into_iter().map(line).filter(|l| !l.1.is_empty()).collect()
}

/// The form's fields are the window's own.
pub fn form_clear(s: &mut conf::Settings) {
    for k in FORM {
        s.set(k, if k == "diverses.befehl" { NO_CMD.0 } else { "" });
    }
    for k in &FORM[..4] {
        s.set(k, "0");
    }
}

impl Win {
    /// The key or alias the form shows, and the list it is kept in.
    pub fn form_id(&self) -> (&'static str, String) {
        if self.set.get("diverses.tastenkombinationen_umdefini") == "1" {
            return ("alias", self.set.get("diverses.alias").trim().to_string());
        }
        let on = |k: &str| self.set.on(k);
        let names = key_names();
        let key = self.set.get("diverses.taste").parse::<usize>().ok().and_then(|n| names.get(n).copied());
        (
            "keys",
            key.map_or(String::new(), |k| {
                combo(on("diverses.strg"), on("diverses.alt"), on("diverses.umschalt"), on("diverses.win"), k)
            }),
        )
    }

    /// The command and parameter fields show what is stored for the key or alias picked.
    pub fn form_load(&mut self) {
        let (list, id) = self.form_id();
        let rec = self.set.recs(list).into_iter().find(|r| r[0].eq_ignore_ascii_case(&id)).unwrap_or_default();
        self.set.set("diverses.befehl", rec.get(1).cloned().unwrap_or_default());
        self.set.set("diverses.parameter", rec.get(2).cloned().unwrap_or_default());
    }

    /// The form shows the stored definition number `n` of the list in use.
    pub fn form_pick(&mut self, n: usize) {
        let (list, _) = self.form_id();
        let Some(rec) = self.set.recs(list).into_iter().nth(n) else {
            return;
        };
        if list == "alias" {
            self.set.set("diverses.alias", rec[0].clone());
        } else {
            let mut parts: Vec<&str> = rec[0].split('+').collect();
            // "CTRL++" is Ctrl with the plus key
            let key = if rec[0].ends_with('+') { "+" } else { parts.pop().unwrap_or("") };
            let at = key_names().iter().position(|k| *k == key);
            self.set.set("diverses.taste", at.map_or(String::new(), |n| n.to_string()));
            for (k, name) in [
                ("diverses.strg", "CTRL"),
                ("diverses.alt", "ALT"),
                ("diverses.umschalt", "SHIFT"),
                ("diverses.win", "WIN"),
            ] {
                self.set.set(k, if parts.contains(&name) { "1" } else { "0" });
            }
        }
        self.form_load();
    }

    /// The command the key settings take ("diverses.befehl"), picked in the command chooser.
    pub fn form_cmd(&mut self, name: &str) {
        self.set.set("diverses.befehl", name);
    }

    /// The tick button: the command is stored for the key or alias; without a command the definition goes.
    pub fn form_store(&mut self, de: bool) {
        let (list, id) = self.form_id();
        let cmd = self.form_val("diverses.befehl").unwrap_or_default().trim().to_string();
        let mut recs = self.set.recs(list);
        recs.retain(|r| !r[0].eq_ignore_ascii_case(&id));
        if id.is_empty() || id.contains(['\t', ' ']) && list == "alias" {
            self.note = tr(
                de,
                "Erst eine Taste oder einen Alias (ohne Leerzeichen) angeben.",
                "Give a key or an alias (without spaces) first.",
            )
            .into();
            return;
        }
        self.note = if cmd.is_empty() {
            tr(de, "Die Definition ist entfernt.", "The definition is removed.").into()
        } else if recs.len() >= 200 {
            tr(de, "Mehr als 200 Definitionen gehen nicht.", "No more than 200 definitions.").into()
        } else {
            recs.push(vec![id.clone(), cmd, self.set.get("diverses.parameter").trim().to_string()]);
            format!("{id}: {}", tr(de, "gespeichert, gilt nach Anwenden oder OK.", "stored, in use after Apply or OK."))
        };
        self.set.set_recs(list, &recs);
    }

    /// What a control shows when it is not simply its setting.
    pub fn form_val(&self, key: &str) -> Option<String> {
        // the text of "no command" is a hint in the empty field, not a value
        (key == "diverses.befehl").then(|| Some(self.set.get(key)).filter(|v| *v != NO_CMD.0).unwrap_or("").to_string())
    }

    /// Controls that are greyed by more than one other control.
    pub fn form_live(&self, c: &Ctl) -> Option<bool> {
        let alias = self.set.get("diverses.tastenkombinationen_umdefini") == "1";
        match c.key {
            "diverses.strg" | "diverses.alt" | "diverses.umschalt" | "diverses.win" | "diverses.taste" => Some(!alias),
            "diverses.befehl" | "diverses.befehl_suchen" | "diverses.befehl_setzen" | "diverses.parameter" => {
                Some(!self.form_id().1.is_empty())
            }
            _ => None,
        }
    }

    /// The grey text in an empty field.
    pub fn form_hint(key: &str, de: bool) -> &'static str {
        if key == "diverses.befehl" {
            tr(de, NO_CMD.0, NO_CMD.1)
        } else {
            ""
        }
    }

    /// The entries of a field's list when they are the user's own.
    pub fn form_items(&self, key: &str) -> Option<Vec<String>> {
        (key == "diverses.alias").then(|| self.set.recs("alias").into_iter().map(|mut r| r.swap_remove(0)).collect())
    }
}

impl App {
    /// A typed line whose first word is an alias, with the alias's command in its place.
    pub fn alias(&self, line: &str) -> Option<String> {
        let (first, rest) = line.split_once(' ').unwrap_or((line, ""));
        let a = self.x.alias.iter().find(|a| a.0.eq_ignore_ascii_case(first))?;
        Some(marks::with_args(&a.1, rest).unwrap_or_else(|| format!("{} {rest}", a.1).trim().to_string()))
    }

    /// A key the settings give another command. False = not one of them.
    pub fn own_key(&mut self, name: Option<&str>, key: Key, m: egui::Modifiers) -> bool {
        if self.x.keys.is_empty() {
            return false;
        }
        let win = win_key(m);
        let find = |name: &str, shift: bool| {
            let combo = combo(m.ctrl, m.alt, shift, win, name);
            self.x.keys.iter().find(|k| k.0 == combo).map(|k| k.1.clone())
        };
        // a command for the key itself counts before one for the * it types with Shift
        let star = name.is_none() && star_key(key, m);
        let line = name.or_else(|| key_name(key, m)).and_then(|n| find(n, m.shift));
        let Some(line) = line.or_else(|| find("*", false).filter(|_| star)) else {
            return false;
        };
        self.run_typed(&line);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_have_the_names_of_the_table() {
        assert_eq!(combo(true, false, true, false, "F5"), "CTRL+SHIFT+F5");
        assert_eq!(
            [Key::F5, Key::Num7, Key::PageUp, Key::ArrowUp, Key::Plus].map(|k| key_name(k, Default::default())),
            [Some("F5"), Some("7"), Some("PGUP"), Some("UP"), None]
        );
        assert_eq!(key_name(Key::Plus, egui::Modifiers::CTRL), Some("+"));
    }
}
