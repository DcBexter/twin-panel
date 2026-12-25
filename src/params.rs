//! What may stand behind a `cm_` command: a number, a name or switches such as `/T="d:\x\"G`, and several commands
//! in a row, which run one after the other without holding up the window.
use super::cmds::{self, Row, X};
use super::{arcedit::Clash, arch, attrdlg, copydlg, fsops, fsops::home, modes, sys, tabs, viewer};
use super::{egui, tr, App, Cmd, Dlg, HashMap, Path, PathBuf};
use crate::raw::{self, At, Raw};
use std::iter::Peekable;
use std::str::Chars;
use std::time::{Duration, Instant};

/// The commands of a line `cm_A 1,cm_B,cd x`: commas inside quotes stay. Only one = nothing to split.
/// `known`: whether a part begins with one of our commands; one that does not makes the line a program's.
pub fn chain(line: &str, known: impl Fn(&str) -> bool) -> Option<Vec<String>> {
    let mut quote = false;
    let parts = line.split(|c: char| {
        quote ^= c == '"';
        c == ',' && !quote
    });
    let parts: Vec<String> = parts.map(|p| p.trim().to_string()).filter(|p| !p.is_empty()).collect();
    (parts.len() > 1 && parts.iter().all(|p| known(p))).then_some(parts)
}

/// Switches as in `/V0H1T="c:\test\"G`: each a letter with what follows it. A quote inside a value is doubled, a
/// value may stand in `<...>`. None = a letter that is not in `allowed`, so the text is a name.
pub fn switches(s: &str, allowed: &str) -> Option<Vec<(char, String)>> {
    let mut it = s.strip_prefix('/')?.chars().peekable();
    let mut out = Vec::new();
    while let Some(c) = it.next() {
        if c == '/' || c.is_whitespace() {
            continue;
        }
        if !allowed.contains(c) {
            return None;
        }
        let v = if it.next_if_eq(&'=').is_some() { given_value(&mut it) } else { number_value(&mut it) };
        out.push((c, v));
    }
    Some(out)
}

/// What stands behind the `=` of a switch.
fn given_value(it: &mut Peekable<Chars>) -> String {
    let mut v = String::new();
    let end = match it.next_if(|c| matches!(c, '"' | '<')) {
        Some('<') => '>',
        Some(_) => '"',
        None => ' ',
    };
    // the numbers of `<<1-3>name[C]>` have brackets of their own
    if end == '>' && it.next_if_eq(&'<').is_some() {
        v.push('<');
        while let Some(d) = it.next_if(|c| c.is_ascii_digit() || *c == '-') {
            v.push(d);
        }
        if v.contains('-') {
            v.extend(it.next_if_eq(&'>'));
        }
    }
    while let Some(c) = it.next() {
        if c == end && !(end == '"' && it.next_if_eq(&'"').is_some()) {
            break;
        }
        v.push(c);
    }
    v
}

/// The number straight behind a switch letter.
fn number_value(it: &mut Peekable<Chars>) -> String {
    let mut v = String::new();
    while let Some(d) = it.next_if(|c| c.is_ascii_digit() || (*c == '-' && v.is_empty())) {
        v.push(d);
    }
    v
}

/// The value of switch `k`; the last one counts.
pub fn sw(s: &[(char, String)], k: char) -> Option<&str> {
    s.iter().rev().find(|x| x.0 == k).map(|x| x.1.as_str())
}

/// The archive a command names with /T; `old` is the usual one, `ext` the ending of a format that was asked for.
fn pack_target(named: Option<&str>, dir: &Path, old: PathBuf, ext: Option<&str>) -> PathBuf {
    let mut to = old.clone();
    if let Some(t) = named {
        // no name of its own: the usual one, in this folder or in the one before the dot
        let folder = t.strip_suffix('.').filter(|t| t.is_empty() || t.ends_with(['/', '\\']));
        to = match (folder, t.is_empty()) {
            (None, false) => dir.at(t),
            (f, _) => dir.at(f.unwrap_or("")).join(old.file_name().unwrap_or_default()),
        };
    }
    let usual = to == old || named.is_none_or(|t| t.is_empty() || t.ends_with('.'));
    if let Some(ext) = ext.filter(|_| usual) {
        to.set_extension(ext);
    }
    to
}

/// Puts a yes/no switch (`V`, `V1` on, `V0` off) into `to`.
pub fn sw_on(s: &[(char, String)], k: char, to: &mut bool) {
    if let Some(v) = sw(s, k) {
        *to = v != "0";
    }
}

/// Several names in one value: `a|b`, or each between quotes of its own. A text with placeholders is one.
fn names(v: &str) -> Vec<String> {
    if v.starts_with('<') {
        return vec![v.to_string()];
    }
    if !v.contains('|') && v.contains('"') {
        return super::cmds::split_args(v);
    }
    attrdlg::split_bar(v).iter().map(|n| n.trim().trim_matches('"').to_string()).filter(|n| !n.is_empty()).collect()
}

/// Place `n` of `len`, counted from 1, or with a minus from the end. The hundreds stand for the same places.
fn nth(n: i64, len: usize) -> Option<usize> {
    let n = if n.abs() > 100 { n - 100 * n.signum() } else { n };
    let k = if n < 0 { len as i64 + n } else { n - 1 };
    usize::try_from(k).ok().filter(|k| *k < len)
}

/// Commands that switch something: a number behind them says which way.
fn switchable(c: Cmd) -> bool {
    matches!(
        c,
        Cmd::Hidden
            | Cmd::Vertical
            | Cmd::Branch
            | Cmd::Mode(2 | 3)
            | Cmd::Quick
            | Cmd::Reverse
            | Cmd::X(
                X::Vis(_)
                    | X::SyncCd
                    | X::WatchOff
                    | X::VMode(101)
                    | X::SepQuick
                    | X::FtpDo(0)
                    | X::Dark(0)
                    | X::BranchSel
                    | X::TabDo(7 | 8)
                    | X::Filter(1)
            )
    )
}

impl App {
    /// The panel a command's row is for.
    fn side_of(&self, side: u8) -> usize {
        match side {
            1 => 0,
            2 => 1,
            3 => 1 - self.active,
            _ => self.active,
        }
    }

    /// `f` with panel `i` as the active one.
    pub fn on_side<T>(&mut self, i: usize, f: impl FnOnce(&mut App) -> T) -> T {
        let back = std::mem::replace(&mut self.active, i);
        let v = f(self);
        self.active = back;
        v
    }

    /// Runs the command of row `r` as `arg` asks. False: it takes no such text, the plain command runs.
    pub fn cm_param(&mut self, r: &Row, arg: &str) -> bool {
        let i = self.side_of(r.side);
        match arg.parse::<i64>() {
            Ok(n @ 4..=6) if self.switch_unsaved(r.cmd, i, n) => true,
            Ok(n) if switchable(r.cmd) && n < 8 => self.switch_to(r, i, n),
            Ok(n) => self.num_param(r, i, n) || self.sort_param(r, i, n) || self.name_param(r, i, arg),
            Err(_) => self.name_param(r, i, arg) || self.file_param(r, i, arg),
        }
    }

    /// 4 on top of 0, 1 and 2: the switch counts until the program ends, the settings file keeps the state
    /// before. False = nothing the settings file has on its own.
    fn switch_unsaved(&mut self, cmd: Cmd, i: usize, n: i64) -> bool {
        let key = match cmd {
            Cmd::Hidden => "hidden",
            Cmd::X(X::Vis(k)) => k,
            Cmd::X(X::VMode(101)) => modes::AUTO,
            _ => return false,
        };
        let on = self.checked(cmd);
        if on == (n & 3 == 1) && n & 3 != 0 {
            return true;
        }
        // what a switch like this one left alone before is still what counts
        let keep = self.x.unsaved.get(key).filter(|u| u.0 != u.1 && u.0 == on).map_or(on, |u| u.1);
        match cmd {
            Cmd::Hidden => self.toggle_hidden(),
            Cmd::X(X::Vis(k)) => self.toggle_vis(k),
            _ => self.vmode_auto_toggle(i),
        }
        self.x.unsaved.insert(key, (!on, keep));
        self.save_conf();
        true
    }

    /// 0 switches, 1 switches on, 2 or -1 off.
    fn switch_to(&mut self, r: &Row, i: usize, n: i64) -> bool {
        let on = self.on_side(i, |app| app.checked(r.cmd));
        let to = match n {
            -1 => false,
            n if n & 3 == 0 => !on,
            n => n & 3 == 1,
        };
        if on != to {
            // these come back by another command, not by the same one again
            let cmd = match r.cmd {
                Cmd::Mode(_) if !to => Cmd::Mode(0),
                Cmd::X(X::BranchSel) if !to => Cmd::Branch,
                c => c,
            };
            self.fire(r.side, cmd);
        }
        true
    }

    /// Commands with a place, a count or a size behind them.
    fn num_param(&mut self, r: &Row, i: usize, n: i64) -> bool {
        match r.cmd {
            Cmd::X(X::DriveIdx(_)) => {
                let k = nth(n, self.drives.len()).map_or(0, |k| k as u8 + 1);
                self.todo.push(Cmd::X(X::DriveIdx(k)));
            }
            Cmd::X(X::Split(p)) => self.split_by(p == 100, n),
            Cmd::X(X::Zoom(_)) => self.todo.push(Cmd::X(X::Zoom(n.unsigned_abs().clamp(50, 300) as i16))),
            Cmd::X(X::Filter(2)) if n == 8 => {
                let x = &mut self.panels[i].x;
                x.filter_kept = Some((x.filter.clone(), x.execs));
            }
            Cmd::X(X::Filter(2)) if n == 9 => {
                let x = &mut self.panels[i].x;
                if let Some(f) = x.filter_kept.clone() {
                    (x.filter, x.execs) = f;
                    self.reload();
                }
            }
            Cmd::X(X::Filter(5)) if n == 1 => self.fire(r.side, Cmd::X(X::Filter(6))),
            _ => return self.tab_param(r.cmd, i, n) || self.cursor_param(r.cmd, i, n) || self.list_param(r.cmd, i, n),
        }
        true
    }

    /// The commands that open a list or a window or read one, with a number behind them.
    fn list_param(&mut self, cmd: Cmd, i: usize, n: i64) -> bool {
        match cmd {
            Cmd::Exit if n & 23 != 0 => self.exit_with(n),
            Cmd::NewFile if n == 1 => attrdlg::open_file(self, false),
            Cmd::Hotlist if (0..16).contains(&n) => {
                // ponytail: the list opens in the middle, whatever place is asked for, and without numbers (8)
                self.active = match n & 7 {
                    2 => 1,
                    3 => 0,
                    5 => 1 - self.active,
                    _ => self.active,
                };
                self.todo.push(Cmd::Hotlist);
            }
            Cmd::Reread if n & 3 != 0 => {
                // the list is always read anew; 2 on its own only looks for the view mode
                if n & 1 != 0 {
                    self.todo.push(Cmd::Reread);
                }
                if n & 2 != 0 {
                    self.mode_auto(i);
                }
            }
            Cmd::X(X::TabList) if n & 1 != 0 => self.list_tab_dirs(i),
            // 1 alone is the whole list with its header, any other number the sum of its columns
            Cmd::CopyDetails | Cmd::X(X::Names(_, cmds::DETAILS, _)) if n > 0 => {
                let (path, head) = if let Cmd::X(X::Names(p, _, h)) = cmd { (p, h) } else { (0, false) };
                let (cols, head) = if n == 1 { (cmds::DETAILS, true) } else { ((n & 15) as u8, head) };
                self.todo.push(Cmd::X(X::Names(path, cols, head)));
            }
            Cmd::X(X::CmpSub) if n == 1 || n == 2 => self.cmp_sub(n as u8),
            _ => return false,
        }
        true
    }

    /// cm_Exit: 1 and 2 start the program again, 16 as administrator; 4 keeps folders and lists whatever the settings say.
    fn exit_with(&mut self, n: i64) {
        if n & 4 != 0 {
            (self.opts.save_dirs, self.opts.save_mode) = (true, true);
        }
        if n & 19 != 0 {
            return self.restart(n & 16 != 0);
        }
        self.save_conf();
        self.todo.push(Cmd::Exit);
    }

    /// The width of the left panel: `n` percent of it for the active side when `whole`, else `n` more than it has.
    fn split_by(&mut self, whole: bool, n: i64) {
        // the settings hold the width of the left panel
        let part = |v: f32| if self.active == 0 { v } else { 100.0 - v };
        let v = if whole { n.unsigned_abs() as f32 } else { part(self.split() * 100.0) + n as f32 };
        let left = if n < 0 && whole { v } else { part(v) };
        self.split_set(left);
        self.save_conf();
    }

    /// The tab commands with a number behind them.
    fn tab_param(&mut self, cmd: Cmd, i: usize, n: i64) -> bool {
        match cmd {
            Cmd::X(X::TabN(_)) => {
                if let Some(k) = nth(n, self.tabs[i].len()) {
                    self.tab_switch(i, k);
                }
            }
            Cmd::Tab(1) if n == 1 => {
                let k = self.x.last_tab[i];
                self.tab_switch(i, k);
            }
            // 1 a locked one too, without a question; 2 the tab on its left comes to the front
            Cmd::CloseTab if n & 1 != 0 || (n & 2 != 0 && self.panels[i].x.lock == 0) => {
                let t = self.tab[i];
                self.on_side(i, |app| app.close_tab(i));
                if n & 2 != 0 {
                    self.tab_switch(i, t.saturating_sub(1));
                }
            }
            Cmd::CloseTabs if (1..=3).contains(&n) && self.tabs[i].len() > 1 => self.close_tabs(i, n),
            _ => return false,
        }
        true
    }

    /// Closes the other tabs of side `i`: 1 those without a lock, 2 all of them, 3 all after a question.
    fn close_tabs(&mut self, i: usize, n: i64) {
        let close = move |app: &mut App| {
            if n > 1 {
                app.tabs[i].iter_mut().for_each(|p| p.x.lock = 0);
            }
            tabs::close_other_tabs(app, i);
        };
        if n < 3 {
            return close(self);
        }
        self.dlg = Dlg::Confirm {
            title: tr(self.de, "Ordner-Tabs", "Folder tabs").into(),
            text: tr(self.de, "Auch die gesperrten Tabs schließen?", "Close the locked tabs too?").into(),
            yes: Some(Box::new(close)),
        };
    }

    /// The commands that move the cursor or mark, with a count behind them.
    fn cursor_param(&mut self, cmd: Cmd, i: usize, n: i64) -> bool {
        match cmd {
            Cmd::X(X::Go(k @ (0 | 1))) => {
                let p = &mut self.panels[i];
                let first = p.entries.iter().position(|e| if k == 0 { e.name != ".." } else { !e.is_dir });
                if let Some(at) = first {
                    p.cursor = (at + n.max(0) as usize).min(p.entries.len() - 1);
                    p.reveal();
                }
            }
            Cmd::X(X::CurSel(k)) => {
                let at = self.panels[i].cursor;
                for _ in 0..n.unsigned_abs().clamp(1, self.panels[i].entries.len().max(1) as u64) {
                    self.cur_sel(i, k);
                }
                if n < 0 {
                    self.panels[i].cursor = at;
                }
            }
            Cmd::SelAll if n != 0 => self.mark_step(i, n, true, 0),
            Cmd::UnselAll if n != 0 => self.mark_step(i, n, false, 0),
            Cmd::X(X::MarkAll(op @ (0 | 1), what)) if n != 0 => self.mark_step(i, n, op == 0, what),
            Cmd::CmpDirs if n == 1 || n == 2 => self.cmp_missing(n == 2),
            _ => return false,
        }
        true
    }

    /// Marks every `n`-th row of side `i` from the cursor on, upwards when `n` is negative.
    fn mark_step(&mut self, i: usize, n: i64, on: bool, what: u8) {
        let cfg = self.opts.num_dirs;
        let p = &mut self.panels[i];
        let mut at = p.cursor as i64;
        while let Some(e) = usize::try_from(at).ok().and_then(|k| p.entries.get_mut(k)) {
            if e.name != ".." && super::cmds::fits(what, e.is_dir, cfg) {
                e.selected = on;
            }
            at += n;
        }
    }

    /// Marks on both sides the files the other side lacks; `sizes`: also those of another size.
    fn cmp_missing(&mut self, sizes: bool) {
        let list = |p: &super::Panel| -> HashMap<String, u64> {
            p.entries.iter().filter(|e| !e.is_dir).map(|e| (e.name.to_lowercase(), e.size)).collect()
        };
        let lists = [list(&self.panels[0]), list(&self.panels[1])];
        for i in 0..2 {
            for e in self.panels[i].entries.iter_mut().filter(|e| !e.is_dir) {
                let there = lists[1 - i].get(&e.name.to_lowercase());
                e.selected = there.is_none_or(|s| sizes && *s != e.size);
            }
        }
    }

    /// The sort commands: 1 upwards, 2 downwards, 3 the other way; as a further order; 8 keeps, 9 brings back.
    fn sort_param(&mut self, r: &Row, i: usize, n: i64) -> bool {
        let (m, col) = match r.cmd {
            Cmd::Sort(m) => (Some(m), false),
            Cmd::X(X::SortCol(c)) => (self.sort_mode(i, c), true),
            Cmd::Reverse => (None, false),
            _ => return false,
        };
        let p = &mut self.panels[i];
        match n {
            8 if !col => p.x.sort_kept = Some((p.sort, p.x.more.clone())),
            9 if !col => {
                if let Some((sort, more)) = p.x.sort_kept.clone() {
                    (p.sort, p.x.more) = (sort, more);
                    p.resort(None);
                }
            }
            _ => {
                if let Some(m) = m {
                    self.sort_by_number(i, m, col, n);
                }
            }
        }
        true
    }

    /// The order `m` for side `i` with the direction and the further orders `n` asks for.
    fn sort_by_number(&mut self, i: usize, m: u8, col: bool, n: i64) {
        let down = [None, Some(false), Some(true), None][(n & 3) as usize];
        // a column takes 8 for a further order, and 4 turns the last further one round
        if n & if col { 8 } else { 4 } != 0 {
            self.sort_more(i, m, down);
        } else {
            let p = &mut self.panels[i];
            if let Some(o) = p.x.more.last_mut().filter(|_| col && n & 4 != 0) {
                o.1 = !o.1;
            } else {
                p.x.more.clear();
            }
            p.sort = down.map_or_else(|| super::mech::next_sort(p.sort, m), |d| (m, d));
            p.resort(None);
        }
    }

    /// Commands that take a name, or its number: view modes, columns, drives, connections.
    fn name_param(&mut self, r: &Row, i: usize, arg: &str) -> bool {
        let n = arg.parse::<usize>().ok();
        let is = |t: &str| t.eq_ignore_ascii_case(arg.trim_matches('"'));
        let views = &self.panels[i].list.views;
        match r.cmd {
            Cmd::X(X::VMode(100)) => {
                match n.or_else(|| views.modes.iter().skip(1).position(|m| is(&m.title)).map(|k| k + 1)) {
                    Some(n) => self.fire(r.side, Cmd::X(X::VMode(n.min(99) as u8))),
                    None => self.no_such(arg),
                }
            }
            Cmd::X(X::View(k @ (0 | 102 | 103))) => {
                let i = if k == 0 { i } else { k as usize - 102 };
                match n.or_else(|| views.sets.iter().position(|s| is(&s.0)).map(|k| k + 1)) {
                    Some(n) => self.cols_set(i, n.wrapping_sub(1)),
                    None => self.no_such(arg),
                }
            }
            Cmd::X(X::Place(5)) => {
                let letter = n.filter(|n| (65..=90).contains(n)).map(|n| n as u8);
                let letter =
                    letter.or(arg.bytes().next().filter(|_| matches!(arg.trim_end_matches([':', '\\']).len(), 1)));
                match (arg, letter) {
                    ("\\" | "/", _) => self.fire(r.side, Cmd::Root),
                    (".", _) => self.fire(r.side, Cmd::Parent),
                    ("[", _) => self.fire(r.side, Cmd::X(X::Place(2))),
                    (_, Some(c)) => self.fire(r.side, Cmd::X(X::Drive(c.to_ascii_lowercase()))),
                    _ => return false,
                }
            }
            Cmd::FtpList => self.ftp_open_named(arg.trim_matches('"')),
            // a drive by its letter or the number of the letter
            Cmd::X(X::SearchHere) => {
                let code = n.and_then(|n| u8::try_from(n).ok()).map(char::from);
                let one = arg.trim_end_matches([':', '\\']);
                let letter = code.or(one.chars().next().filter(|_| one.len() == 1));
                let Some(c) = letter.filter(char::is_ascii_alphabetic) else { return false };
                self.search_in(format!("{}:\\", c.to_ascii_uppercase()));
            }
            _ => return false,
        }
        true
    }

    fn no_such(&mut self, name: &str) {
        let text = tr(self.de, "Einen Eintrag dieses Namens gibt es nicht.", "There is no entry of this name.");
        self.error(format!("{name}\n{text}"));
    }

    /// Commands for files with switches or a plain file name behind them.
    fn file_param(&mut self, r: &Row, i: usize, arg: &str) -> bool {
        if self.panels[i].remote.is_some() || self.panels[i].zip.is_some() {
            return false;
        }
        match r.cmd {
            Cmd::MkDir => self.folders_param(arg),
            Cmd::Edit | Cmd::NewFile => self.edit_param(arg),
            Cmd::View | Cmd::ViewCur => self.view_param(arg),
            Cmd::ViewExt => {
                let file = self.panels[i].dir.at(arg.trim_matches('"'));
                if let Err(e) = fsops::edit(&file, &self.opts.viewer) {
                    self.error(e);
                }
            }
            Cmd::Copy | Cmd::Move | Cmd::X(X::Shortcut) => {
                let Some(s) = switches(arg, "PVBORSHAGTW") else { return false };
                match r.cmd {
                    Cmd::X(_) => copydlg::open_copy(self, copydlg::Kind::Link),
                    c => self.copy_move(c == Cmd::Move, 1 - i),
                }
                copydlg::preset(self, &s);
            }
            Cmd::Unpack => {
                let Some(s) = switches(arg, "TDOSPAGW") else { return false };
                let (dir, other) = (self.panels[i].dir.clone(), self.panels[1 - i].dir.clone());
                self.unpack(i, &dir, &other, self.de);
                copydlg::preset(self, &s);
            }
            Cmd::Pack | Cmd::X(X::PackMove) => {
                let Some(s) = switches(arg, "TDRSMXOABCPGEFZ") else { return false };
                self.pack_open(r.cmd != Cmd::Pack);
                self.pack_preset(&s, &self.panels[i].dir.clone());
            }
            _ => return false,
        }
        true
    }

    /// The names a list stands for: one text with placeholders makes its own, any other name is one.
    fn made_names(&mut self, list: Vec<String>) -> Option<Vec<String>> {
        let [one] = &list[..] else { return Some(list) };
        if !one.starts_with('<') {
            return Some(list);
        }
        let made = attrdlg::new_names(self, one, &super::clip::text_for(&[one]), false);
        if made.is_none() {
            self.error(format!("{one}\n{}", tr(self.de, "Ungültiger Name", "Invalid name")));
        }
        made
    }

    /// cm_MkDir: the names in N, below the folder in S; G makes them without a window, L1 puts the cursor on the last
    /// one, L2 opens it.
    fn folders_param(&mut self, arg: &str) {
        let s = switches(arg, "NGLSsW").unwrap_or_else(|| vec![('N', arg.into())]);
        let list = names(sw(&s, 'N').unwrap_or_default());
        if sw(&s, 'G').is_none() || list.is_empty() {
            return attrdlg::open_folder_named(self, attrdlg::join_names(&list));
        }
        let Some(list) = self.made_names(list) else { return };
        let a = self.active;
        let dir = self.panels[a].dir.clone();
        let base = dir.at(sw(&s, 'S').or(sw(&s, 's')).unwrap_or_default());
        let mut errs = Vec::new();
        if sw(&s, 's').is_some() && !base.is_dir() {
            errs.push(base.display().to_string());
        } else {
            for n in &list {
                if let Err(e) = std::fs::create_dir_all(base.at(n)) {
                    errs.push(format!("{n}: {e}"));
                }
            }
        }
        self.reload();
        let last = base.at(&list[list.len() - 1]);
        match sw(&s, 'L') {
            Some("1") => {
                let name = last.file_name().unwrap_or_default().text();
                self.panels[a].resort(Some(&name));
            }
            Some("2") if last.is_dir() => self.goto(a, last, None, None),
            _ => {}
        }
        if !errs.is_empty() && sw(&s, 'W').is_none() {
            self.error(errs.join("\n"));
        }
    }

    /// cm_Edit: a file name, or the names in N; C makes those that are missing, T from a template of the same
    /// ending, L0 leaves the editor out, L2 and L3 open with the program of the file type, V in its way.
    fn edit_param(&mut self, arg: &str) {
        let s = switches(arg, "NCGLVT").unwrap_or_else(|| vec![('N', arg.into())]);
        let mut list = names(sw(&s, 'N').unwrap_or_default());
        let dir = self.panels[self.active].dir.clone();
        if list.is_empty() {
            list = self.panels[self.active].cur().filter(|e| !e.is_dir).map(|e| e.name.clone()).into_iter().collect();
        }
        let Some(list) = self.made_names(list) else { return };
        let like = sw(&s, 'T').map(|t| super::address::expand(t.trim()));
        let make = like.is_some() || sw(&s, 'C').is_some();
        let verb = sw(&s, 'V').unwrap_or_default();
        let how = sw(&s, 'L').unwrap_or(if make && list.len() > 1 { "0" } else { "1" });
        for n in &list {
            let p = dir.at(n);
            let made = if make { make_file(&p, like.as_deref()) } else { Ok(()) };
            let done = made.and_then(|_| match how {
                "0" => Ok(()),
                "2" | "3" if verb.is_empty() => open::that_detached(&p),
                "2" | "3" => sys::open_verb(&p, verb),
                _ => fsops::edit(&p, &self.opts.editor),
            });
            if let Err(e) = done {
                self.error(format!("{}: {e}", p.display()));
            }
        }
        if make {
            self.reload();
        }
    }

    /// cm_List: an optional `/T7` with the kind of view, then the file; none = the one under the cursor.
    fn view_param(&mut self, arg: &str) {
        let (first, rest) = arg.split_once(' ').unwrap_or((arg, ""));
        let s = switches(first, viewer::PRESET);
        let name = if s.is_some() { rest } else { arg }.trim().trim_matches('"');
        let name = if name.is_empty() { self.cursor_name(self.active) } else { name.to_string() };
        self.view_file(self.panels[self.active].dir.at(name), &s.unwrap_or_default());
    }

    /// The internal viewer with the file `p`; `how`: the switches that say how it shows it.
    pub fn view_file(&mut self, p: PathBuf, how: &[(char, String)]) {
        match viewer::Viewer::open(&self.set, vec![viewer::Src::File(p.clone())], 0) {
            Ok(mut v) => {
                v.preset(how);
                self.dlg = Dlg::View(Box::new(v));
            }
            Err(e) => self.error(format!("{}: {e}", p.display())),
        }
    }

    /// The switches of cm_PackFiles, put into the pack window that has just opened; G starts the packing.
    fn pack_preset(&mut self, s: &[(char, String)], dir: &Path) {
        let Dlg::Pack(mut d) = std::mem::replace(&mut self.dlg, Dlg::None) else { return };
        let kind = sw(s, 'E').and_then(|e| arch::KINDS.iter().position(|k| k.1.eq_ignore_ascii_case(e)));
        d.kind = kind.unwrap_or(d.kind);
        let old = raw::path(d.target.split_once(':').map_or(d.target.as_str(), |t| t.1));
        let to = pack_target(sw(s, 'T'), dir, old, kind.map(|k| arch::KINDS[k].2));
        d.target = format!("{}:{}", arch::KINDS[d.kind].1, to.text());
        for (k, v) in [
            ('D', &mut d.paths),
            ('R', &mut d.recurse),
            ('S', &mut d.multi),
            ('M', &mut d.mv),
            ('X', &mut d.sfx),
            ('A', &mut d.separate),
            ('B', &mut d.nobase),
        ] {
            sw_on(s, k, v);
        }
        if let Some(p) = sw(s, 'P') {
            (d.lock, d.pass) = (true, [p.into(), p.into()]);
        }
        // the way to lock: 0 the old one of ZIP, 1 to 3 AES, which is always written with its longest key
        if let Some(c) = sw(s, 'C') {
            d.lock = true;
            d.old_crypt = match c {
                "0" => true,
                "1" | "2" | "3" => false,
                _ => d.old_crypt,
            };
        }
        d.clash = match sw(s, 'O') {
            Some("1") => Clash::Replace,
            // what is left out must not be deleted as if it were packed
            Some("2") if !d.mv => Clash::Skip,
            _ => Clash::Ask,
        };
        d.more = sw(s, 'F').map(cmds::split_args).unwrap_or_default();
        if let Some(z) = sw(s, 'Z').and_then(|z| z.parse::<u8>().ok()) {
            d.level = z.min(9);
        }
        if sw(s, 'G').is_some() {
            match self.pack_go(&d, false) {
                Ok(()) => return,
                Err(e) => d.note = e,
            }
        }
        if matches!(self.dlg, Dlg::None) {
            self.dlg = Dlg::Pack(d);
        }
    }

    /// Ends the program and starts it again with the folders it shows; `admin`: with administrator rights.
    fn restart(&mut self, admin: bool) {
        self.save_conf();
        // tests and pictures never start another copy
        if self.shot.is_some() {
            return;
        }
        let Ok(exe) = std::env::current_exe() else { return };
        let mut args = vec!["--N".to_string()];
        for (i, k) in ["L", "R"].iter().enumerate() {
            args.push(format!("--{k}={}", self.panels[i].dir.display()));
        }
        args.push(format!("--P={}", if self.active == 0 { "L" } else { "R" }));
        if let Some(p) = super::startargs::SETTINGS.get() {
            args.push(format!("--I={}", std::path::absolute(p).unwrap_or(p.clone()).display()));
        }
        let started = if admin {
            // quotes keep a folder one argument, a backslash before the closing one is doubled; no shell reads the line
            let line: Vec<String> =
                args.iter().map(|a| format!("\"{a}{}\"", if a.ends_with('\\') { "\\" } else { "" })).collect();
            let line = format!("*\"{}\" {}", exe.display(), line.join(" "));
            super::runas::start(&home().unwrap_or_default(), &line, self.de)
        } else {
            std::process::Command::new(exe).args(args).spawn().map(|_| ())
        };
        match started {
            Ok(()) => self.todo.push(Cmd::Exit),
            Err(e) => self.error(e),
        }
    }

    /// Puts the commands of a line at the front of those that wait.
    pub fn chain_add(&mut self, parts: Vec<String>) {
        for p in parts.into_iter().rev() {
            self.x.chain.push_front(p);
        }
    }

    /// The next waiting command, once the one before is through: no job, no window, no pause, no folder change left, and
    /// no list of the active side on its way.
    pub fn chain_next(&mut self, ctx: &egui::Context) {
        if self.x.chain.is_empty() {
            (self.x.chain_n, self.x.chain_at) = (0, None);
            return;
        }
        let busy = self.job.is_some() || self.busy.is_some() || self.go.is_some() || self.drive_to.is_some();
        if busy || !self.todo.is_empty() || !matches!(self.dlg, Dlg::None) {
            return;
        }
        // the person went elsewhere, or the folder is gone: the rest was not meant for what is shown now
        let here = (self.active, self.panels[self.active].spot());
        if self.x.chain_at.take().is_some_and(|at| at != here) {
            return self.x.chain.clear();
        }
        if self.x.watch.reads(self.active) {
            self.x.chain_at = Some(here);
            return;
        }
        if let Some(rest) = self.x.wake.map(|w| w.saturating_duration_since(Instant::now())).filter(|d| !d.is_zero()) {
            return ctx.request_repaint_after(rest);
        }
        self.x.wake = None;
        // commands of one's own that call each other would never end
        self.x.chain_n += 1;
        if self.x.chain_n > 500 {
            self.x.chain.clear();
            return self.error(tr(self.de, "Der Befehl ruft sich selbst auf.", "The command calls itself."));
        }
        if let Some(line) = self.x.chain.pop_front() {
            self.run_line(&line);
            ctx.request_repaint();
        }
    }

    /// `cm_Wait`: the next command of the line comes after so many milliseconds, an hour at most.
    pub fn chain_wait(&mut self, ms: &str) {
        let ms = ms.parse::<u64>().unwrap_or(0).min(3_600_000);
        self.x.wake = Some(Instant::now() + Duration::from_millis(ms));
    }
}

/// Makes the file `p`, from a template of the folder `like` if there is one; a file that is there is never emptied.
fn make_file(p: &Path, like: Option<&str>) -> std::io::Result<()> {
    if p.exists() {
        return Ok(());
    }
    let body = like.map(|t| template(Path::new(t), p)).unwrap_or_default();
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(p)?;
    std::io::Write::write_all(&mut f, &body)
}

/// The content for the new file `p`: the first file with its ending in `dir`, or in the system's folder for
/// templates when none is named. Nothing when there is none.
fn template(dir: &Path, p: &Path) -> Vec<u8> {
    let ext = p.extension().unwrap_or_default().to_ascii_lowercase();
    if dir.as_os_str().is_empty() {
        let dotted = format!(".{}", ext.to_string_lossy());
        return sys::new_kinds()
            .into_iter()
            .find(|k| k.1.eq_ignore_ascii_case(&dotted))
            .map(|k| k.2)
            .unwrap_or_default();
    }
    let mut all: Vec<PathBuf> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).collect();
    all.sort();
    let like = |f: &PathBuf| f.is_file() && f.extension().unwrap_or_default().to_ascii_lowercase() == ext;
    all.iter().find(|f| like(f)).and_then(|f| std::fs::read(f).ok()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chains_switches_and_places() {
        let known = |p: &str| p.starts_with("cm_") || p.starts_with("cd ");
        assert_eq!(chain("cm_A 1, cd \"x,y\",cm_B", known).unwrap(), ["cm_A 1", "cd \"x,y\"", "cm_B"]);
        assert!(chain("cm_A,del x", known).is_none() && chain("cm_A", known).is_none());
        let s = switches("/V0H1T=\"c:\\a b\\\"W=\"\"\"x y\"\" z\"G", "VHTWG").unwrap();
        assert_eq!((sw(&s, 'V'), sw(&s, 'T'), sw(&s, 'W')), (Some("0"), Some("c:\\a b\\"), Some("\"x y\" z")));
        assert!(sw(&s, 'G').is_some() && switches("/home/me", "NGL").is_none() && switches("x", "x").is_none());
        let s = switches("/N=<\"a b\" \"c\">L2", "NL").unwrap();
        assert_eq!((names(sw(&s, 'N').unwrap()), sw(&s, 'L')), (vec!["a b".into(), "c".into()], Some("2")));
        assert_eq!(names("x| \"y z\""), ["x", "y z"]);
        let s = switches("/N=<<1-3>a[\" (\"C\")\"]>L2", "NL").unwrap();
        assert_eq!((names(sw(&s, 'N').unwrap()), sw(&s, 'L')), (vec!["<1-3>a[\" (\"C\")\"]".into()], Some("2")));
        let s = switches("/N=<<b[C]>G", "NG").unwrap();
        assert_eq!((sw(&s, 'N'), sw(&s, 'G')), (Some("<b[C]"), Some("")));
        assert_eq!(
            [nth(1, 3), nth(-1, 3), nth(102, 3), nth(-103, 3), nth(4, 3)],
            [Some(0), Some(2), Some(1), Some(0), None]
        );
    }
}
