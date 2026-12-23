//! Thumbnails: who makes the small picture of a file, the store that keeps the pictures, the
//! lines below them, and the buttons of their settings pages.
use super::{
    cmds, cmpdlg, conf, conf_path, confx, egui, fsops, hash, mech, modes, sys, tr, viewer, views, wire, Duration,
    Instant, Opts, Path, PathBuf,
};
use crate::raw::{self, Raw};
use image::DynamicImage;
use std::fs;
use std::io;
use std::process::{Command, Stdio};
use std::time::SystemTime;

/// Lines below a picture, at most.
const MAX_LINES: usize = 4;
/// The store's list of what each picture belongs to: file name, tab, path of the file.
const INDEX: &str = "index.txt";
/// Tick box and file types of each source, in the order they are tried: the preview inside a picture
/// file, the viewer programs, the system's method, the picture program, text.
const SRC: [(&str, &str); 5] = [
    ("miniatur.interne_vorschaubilder_aus", "miniatur.intern_fuer"),
    ("miniatur.laden_via_lister", "miniatur.plugins_fuer"),
    ("miniatur.benutze_explorer_methode", "miniatur.explorer_fuer"),
    ("miniatur.laden_via_irfan", "miniatur.irfan_fuer"),
    ("miniatur.textvorschau_fuer", "miniatur.text_fuer"),
];
// estimated: the command lines of the two picture programs, from their own help texts
const IRFAN: &str = "\"%F\" /resize=(%S,%S) /aspectratio /convert=\"%T\"";
const NCONVERT: &str = "-quiet -overwrite -out png -ratio -resize %S %S -o \"%T\" \"%F\"";
/// A program that makes a picture gets this long.
const WAIT: Duration = Duration::from_secs(15);

/// Settings page "Vorschaubilder", as the lists need it.
#[derive(Clone, Default, PartialEq)]
pub struct Conf {
    /// file types per source (see `SRC`); None = switched off
    pub src: [Option<String>; 5],
    /// the picture program named in the viewer's settings
    pub prog: String,
    /// viewer programs that can make a picture: endings, program, parameters
    pub makers: Vec<[String; 3]>,
    /// the lines below a picture, by file type; the first entry that fits counts
    pub fields: Vec<(String, String)>,
    /// the folder that keeps finished pictures, and whether they follow their files
    pub store: Option<(PathBuf, bool)>,
}

pub fn conf(s: &conf::Settings) -> Conf {
    let mut fields = Vec::new();
    if s.on("miniatur.zeige_benutzerdefinierte_fel") {
        fields.extend(
            s.recs("thumbfields")
                .into_iter()
                .filter(|r| r.len() > 1 && !r[0].trim().is_empty())
                .map(|r| (r[0].clone(), r[1].clone())),
        );
        let all = s.get("miniatur.felder").trim();
        if !all.is_empty() {
            fields.push(("*.*".to_string(), all.to_string()));
        }
    }
    let maker = |r: Vec<String>| {
        (r.len() > 3 && !r[1].trim().is_empty() && !r[3].trim().is_empty())
            .then(|| [r[0].clone(), r[1].trim().to_string(), r[3].clone()])
    };
    Conf {
        src: SRC.map(|(on, pat)| s.on(on).then(|| s.get(pat).to_string())),
        prog: viewer::val(s, "view.ext").trim().to_string(),
        makers: s.recs("viewers").into_iter().filter_map(maker).collect(),
        fields,
        store: db_of(s).map(|d| (d, s.on("miniatur.kopieren_loeschen_von"))),
    }
}

/// The folder of the store: beside the settings when its name is no whole path; "%$LOCAL_APPDATA%" is where the system
/// keeps what programs can make anew.
fn db_of(s: &conf::Settings) -> Option<PathBuf> {
    let text = s.get("miniatur.datenbank").trim();
    let local = || {
        let home = fsops::home().unwrap_or_default();
        let var = |k: &str| std::env::var_os(k).map(PathBuf::from);
        if cfg!(windows) {
            var("LOCALAPPDATA").unwrap_or(home)
        } else if cfg!(target_os = "macos") {
            home.join("Library/Caches")
        } else {
            var("XDG_CACHE_HOME").unwrap_or_else(|| home.join(".cache"))
        }
    };
    let dir = match text.strip_prefix("%$LOCAL_APPDATA%") {
        // the usual folder of the versions before 0.4.0
        Some("\\TwinPanel") if cfg!(windows) => conf_path()?.with_file_name("Thumbnails"),
        Some("\\TwinPanel") => local().join("twin-panel"),
        Some(rest) => local().join(rest.trim_start_matches(['\\', '/'])),
        None => conf_path()?.with_file_name(wire::expand(text)),
    };
    (!text.is_empty() && dir.is_absolute()).then_some(dir)
}

/// Takes the store out of a folder it is no longer kept in: only what the store made, and the folder once it is empty.
pub fn clear_store(dir: &Path) {
    for e in fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = e.file_name();
        if own_name(&name.to_string_lossy()) || name == INDEX {
            let _ = fs::remove_file(e.path());
        }
    }
    let _ = fs::remove_dir(dir);
}

/// "pdf ps" or "*.pdf": the endings of a table row against a file name.
pub fn ends(list: &str, name: &str) -> bool {
    let ext = mech::split_name(name).1;
    let one = |t: &str| match t.contains(['*', '?']) {
        true => mech::wild_one(t, name),
        false => t.trim_start_matches('.').eq_ignore_ascii_case(ext),
    };
    !ext.is_empty() && list.split([' ', ',', ';']).filter(|t| !t.is_empty()).any(one)
}

fn maker<'a>(c: &'a Conf, name: &str) -> Option<&'a [String; 3]> {
    let pat = c.src[1].as_deref()?;
    c.makers.iter().find(|m| mech::wild(pat, name) && ends(&m[0], name))
}

/// Whether anything might make a picture of the file at all.
pub fn wanted(c: &Conf, name: &str) -> bool {
    let ext = mech::split_name(name).1.to_lowercase();
    let on = |n: usize| c.src[n].as_deref().is_some_and(|p| mech::wild(p, name));
    views::PIC_EXT.contains(&ext.as_str())
        || on(0)
        || on(2)
        || (on(3) && !c.prog.is_empty())
        || on(4)
        || maker(c, name).is_some()
}

/// The program a table row of viewer programs names for the file, as a command line (F3).
pub fn viewer_line(s: &conf::Settings, name: &str, path: &Path) -> Option<String> {
    // a name with $( ) or % would change the command line; such a file opens in the built-in viewer
    if !crate::extra::shell_safe(&path.to_string_lossy()) {
        return None;
    }
    let r = s.recs("viewers").into_iter().find(|r| r.len() > 1 && !r[1].trim().is_empty() && ends(&r[0], name))?;
    let (file, params) = (format!("\"{}\"", path.display()), r.get(2).map_or("", |p| p.trim()));
    let args = if params.contains("%F") { params.replace("%F", &file) } else { format!("{params} {file}") };
    Some(format!("\"{}\" {}", r[1].trim(), args.trim()))
}

/// The longer side of a picture in the list, which is what the store and the makers count in.
pub fn size(o: &Opts) -> u32 {
    o.thumb.0.max(o.thumb.1) as u32
}

/// How many lines the settings put below every picture.
pub fn rows(c: &Conf) -> usize {
    c.fields.iter().map(|f| f.1.split("\\n").count().min(MAX_LINES)).max().unwrap_or(0)
}

/// The lines below a file's picture: "[Größe]\n[Datum]" names fields of the columns' list (`field`
/// tells their values), "\n" begins a new line.
pub fn lines(c: &Conf, name: &str, dims: Option<(u32, u32)>, field: impl Fn(u8) -> String) -> Vec<String> {
    let Some((_, text)) = c.fields.iter().find(|f| mech::wild(&f.0, name)) else {
        return Vec::new();
    };
    let value = |f: u8| match f {
        modes::DIMS => dims.map(|d| format!("{} x {}", d.0, d.1)).unwrap_or_default(),
        f => field(f),
    };
    text.split("\\n").take(MAX_LINES).map(|l| modes::fill(l, value)).collect()
}

/// What the worker found for a file.
pub enum Got {
    /// the small picture, and the size of the whole one when the lines below ask for it
    Pic(egui::ColorImage, Option<(u32, u32)>),
    /// the first lines of a text
    Text(String),
    None,
}

fn secs(t: SystemTime) -> u64 {
    t.duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// The store's file for the picture of `src` at this size.
fn slot(db: &Path, src: &Path, size: u32) -> PathBuf {
    let p = src.text();
    let mut h = hash::Hasher::new(hash::Algo::Md5);
    h.update(if cfg!(windows) { p.to_lowercase() } else { p }.as_bytes());
    db.join(format!("{}_{size}.png", h.finish()))
}

/// A name the store gave: 32 hex digits, the size, ".png". Nothing else in its folder is ever removed.
fn own_name(file: &str) -> bool {
    let hex = |s: &str| s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit());
    let num = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    file.strip_suffix(".png").and_then(|f| f.split_once('_')).is_some_and(|(a, b)| hex(a) && num(b))
}

fn index(pic: &Path, src: &Path) {
    use io::Write;
    let (Some(dir), Some(name)) = (pic.parent(), pic.file_name()) else {
        return;
    };
    if let Ok(mut f) = fs::File::options().create(true).append(true).open(dir.join(INDEX)) {
        let _ = writeln!(f, "{}\t{}", name.to_string_lossy(), src.text());
    }
}

/// A file was copied, moved or deleted: its stored picture does the same. A stored picture counts
/// while it is as old as its file, so the copy gets the time of the new file.
pub fn follow(store: &(PathBuf, u32), src: &Path, dst: Option<&Path>, gone: bool) {
    let from = slot(&store.0, src, store.1);
    if !from.is_file() {
        return;
    }
    if let Some(d) = dst {
        let to = slot(&store.0, d, store.1);
        let new = !to.exists();
        if fs::copy(&from, &to).is_ok() {
            if let Ok(t) = fs::metadata(d).and_then(|m| m.modified()) {
                let _ = fsops::set_mtime(&to, t);
            }
            if new {
                index(&to, d);
            }
        }
    }
    if gone {
        let _ = fs::remove_file(&from);
    }
}

/// The stored pictures of these files are dropped, so that they are made anew.
pub fn forget(c: &Conf, paths: &[PathBuf], size: u32) {
    for p in paths {
        if let Some((db, _)) = &c.store {
            let _ = fs::remove_file(slot(db, p, size));
        }
    }
}

/// The store's clean-up: pictures of files that are gone (`deleted`), of discs that are not in their
/// drive (`discs`) and of drives that cannot be reached (`away`). Returns how many went and how many stay.
/// ponytail: only Windows tells a drive that is away from a file that is gone; elsewhere both read as "gone"
pub fn clean(db: &Path, deleted: bool, discs: bool, away: bool) -> io::Result<(usize, usize)> {
    let list = db.join(INDEX);
    let text = match fs::read_to_string(&list) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok((0, 0)),
        r => r?,
    };
    let (mut keep, mut went) = (Vec::new(), 0);
    for line in text.lines() {
        let Some((file, src)) = line.split_once('\t') else {
            continue;
        };
        let (pic, src) = (db.join(file), &raw::path(src));
        // a line whose picture went another way is just dropped
        if !own_name(file) || !pic.is_file() || keep.contains(&line) {
            continue;
        }
        let root = src.ancestors().last().unwrap_or(src);
        let drop = match root.exists() {
            false if sys::optical(root) => discs,
            false => away,
            true => deleted && fs::symlink_metadata(src).is_err(),
        };
        if drop && fs::remove_file(&pic).is_ok() {
            went += 1;
        } else {
            keep.push(line);
        }
    }
    let part = db.join("index.new");
    fs::write(&part, keep.iter().map(|l| format!("{l}\n")).collect::<String>())?;
    fs::rename(&part, &list)?;
    Ok((went, keep.len()))
}

/// Runs a program unseen, to its end or for `WAIT`. True = it ended well.
fn run(prog: &str, args: &[String]) -> bool {
    let mut c = Command::new(prog);
    c.args(args.iter().map(|a| raw::path(a))).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    let Ok(mut child) = sys::quiet(&mut c).spawn() else {
        return false;
    };
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(s)) => return s.success(),
            Ok(None) if start.elapsed() < WAIT => std::thread::sleep(Duration::from_millis(30)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
        }
    }
}

/// A program makes the picture: %F is the file, %T the PNG file it is to write, %S the size.
/// ponytail: a path with spaces reaches the program quoted as one whole argument; Irfanview may want
/// its own quoting then
fn by_program(prog: &str, params: &str, path: &Path, size: u32) -> Option<DynamicImage> {
    by_words(prog, cmds::split_args(params), ["%T", "%S", "%F"], path, size)
}

/// The same with the parameters one by one; `marks` stand for the PNG file, the size and the file.
fn by_words(prog: &str, words: Vec<String>, marks: [&str; 3], path: &Path, size: u32) -> Option<DynamicImage> {
    let id: String = format!("{:?}", std::thread::current().id()).chars().filter(char::is_ascii_digit).collect();
    let out = std::env::temp_dir().join(format!("twin-panel-thumb-{}-{id}.png", std::process::id()));
    let (file, to, s) = (path.text(), out.text(), size.to_string());
    // the file comes last: its name may hold a mark itself
    let args: Vec<String> =
        words.into_iter().map(|a| a.replace(marks[0], &to).replace(marks[1], &s).replace(marks[2], &file)).collect();
    let im = run(prog, &args).then(|| image::open(&out).ok()).flatten();
    let _ = fs::remove_file(&out);
    im
}

/// The preview a camera puts into its picture files: the biggest JPEG picture found inside the file.
/// ponytail: the first eight JPEG starts in the first 50 MB are tried, the file's own directory is not read
fn embedded(path: &Path, size: u32) -> Option<DynamicImage> {
    let b = fsops::read_head(path, None, 50 << 20).ok()?;
    let side = |im: &DynamicImage| im.width().max(im.height());
    let (mut best, mut at, mut tries) = (None::<DynamicImage>, 1, 0);
    while let Some(i) = b.get(at..).and_then(|r| r.windows(3).position(|w| w == [0xFF, 0xD8, 0xFF])) {
        at += i;
        if let Ok(im) = image::load_from_memory_with_format(&b[at..], image::ImageFormat::Jpeg) {
            if best.as_ref().is_none_or(|x| side(&im) > side(x)) {
                best = Some(im);
            }
        }
        (at, tries) = (at + 3, tries + 1);
        if tries == 8 || best.as_ref().is_some_and(|x| side(x) >= size) {
            break;
        }
    }
    // a preview much smaller than what is asked for would only blur
    best.filter(|im| side(im) * 2 >= size)
}

/// The system's own way to a small picture: on Windows what the Explorer shows, on macOS Quick Look,
/// elsewhere the shared thumbnail folder of the desktop and its thumbnail makers.
pub fn system(path: &Path, size: u32) -> Option<DynamicImage> {
    #[cfg(windows)]
    {
        let (w, h, px) = sys::shell_thumb(path, size)?;
        image::RgbaImage::from_raw(w, h, px).map(DynamicImage::ImageRgba8)
    }
    #[cfg(target_os = "macos")]
    {
        let dir = std::env::temp_dir().join(format!("twin-panel-ql-{}", std::process::id()));
        fs::create_dir_all(&dir).ok()?;
        let out = dir.join(format!("{}.png", path.file_name()?.to_string_lossy()));
        let args = [
            "-t".to_string(),
            "-s".into(),
            size.to_string(),
            "-o".into(),
            dir.display().to_string(),
            path.display().to_string(),
        ];
        let im = run("qlmanage", &args).then(|| image::open(&out).ok()).flatten();
        let _ = fs::remove_file(&out);
        im
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        // the name is the MD5 sum of the file's address, written the way the desktops do
        let mut uri = String::from("file://");
        for &b in path.as_os_str().as_encoded_bytes() {
            match b {
                b'A'..=b'Z'
                | b'a'..=b'z'
                | b'0'..=b'9'
                | b'-'
                | b'.'
                | b'_'
                | b'~'
                | b'/'
                | b'!'
                | b'$'
                | b'&'
                | b'\''
                | b'('
                | b')'
                | b'*'
                | b'+'
                | b','
                | b';'
                | b'='
                | b':'
                | b'@' => uri.push(b as char),
                _ => uri += &format!("%{b:02X}"),
            }
        }
        let mut h = hash::Hasher::new(hash::Algo::Md5);
        h.update(uri.as_bytes());
        let name = format!("{}.png", h.finish());
        let cache =
            std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from).or_else(|| Some(fsops::home()?.join(".cache")))?;
        let age = |p: &Path| fs::metadata(p).and_then(|m| m.modified()).ok();
        let kinds: &[&str] = if size > 128 { &["large", "x-large", "normal"] } else { &["normal", "large"] };
        // one that is older than its file shows what the file was
        let pic = kinds
            .iter()
            .map(|k| cache.join("thumbnails").join(k).join(&name))
            .find(|p| age(p).is_some_and(|t| Some(t) >= age(path)));
        // no other program has looked at the file yet: the desktop's own maker for its type does it
        pic.and_then(|p| image::open(p).ok())
            .or_else(|| by_maker(&crate::apps::Env::system(), &crate::apps::mime_of(path), path, size))
    }
}

/// A small picture by the desktop's own maker for the type.
#[cfg(all(unix, not(target_os = "macos")))]
pub fn by_maker(env: &crate::apps::Env, mime: &str, path: &Path, size: u32) -> Option<DynamicImage> {
    let mut words = env.thumbnailer(mime)?;
    words.iter_mut().filter(|w| *w == "%u").for_each(|w| *w = crate::clip::uri(path));
    let prog = words.remove(0);
    by_words(&prog, words, ["%o", "%s", "%i"], path, size)
}

fn head_text(path: &Path) -> Option<String> {
    let b = fsops::read_head(path, None, 1024).ok()?;
    let text = cmpdlg::head_text(&b)?;
    let line = |l: &str| l.chars().take(40).collect::<String>().replace('\t', "    ");
    Some(text.lines().take(14).map(line).collect::<Vec<_>>().join("\n"))
}

fn color(im: image::RgbaImage) -> egui::ColorImage {
    egui::ColorImage::from_rgba_unmultiplied([im.width() as usize, im.height() as usize], im.as_raw())
}

/// Whether source `n` of the settings is on for a file called `name`.
fn src_on(conf: Option<&Conf>, n: usize, name: &str) -> bool {
    conf.and_then(|c| c.src[n].as_deref()).is_some_and(|p| mech::wild(p, name))
}

/// The stored picture at `k`, when it is as old as the file it is made from.
fn stored(k: &Path, md: &fs::Metadata) -> Option<image::DynamicImage> {
    let same = fs::metadata(k).and_then(|m| m.modified()).ok().map(secs) == md.modified().ok().map(secs);
    same.then(|| image::open(k).ok()).flatten()
}

/// The picture of `path` from the first source that gives one: the file itself, the program of its extension,
/// the system's thumbnails, then the settings' program.
fn source_pic(
    conf: Option<&Conf>,
    path: &Path,
    name: &str,
    ext: &str,
    len: u64,
    size: u32,
) -> Option<image::DynamicImage> {
    let mut pic = if src_on(conf, 0, name) { embedded(path, size) } else { None };
    if pic.is_none() && len <= 50 << 20 && views::PIC_EXT.contains(&ext) {
        pic = image::open(path).ok();
    }
    if let (None, Some(m)) = (&pic, conf.and_then(|c| maker(c, name))) {
        pic = by_program(&m[1], &m[2], path, size);
    }
    if pic.is_none() && src_on(conf, 2, name) {
        pic = system(path, size);
    }
    if let (None, true, Some(c)) = (&pic, src_on(conf, 3, name), conf.filter(|c| !c.prog.is_empty())) {
        let nconvert =
            Path::new(&c.prog).file_stem().is_some_and(|s| s.to_string_lossy().to_lowercase().contains("nconvert"));
        pic = by_program(&c.prog, if nconvert { NCONVERT } else { IRFAN }, path, size);
    }
    pic
}

/// Keeps the made picture `im` at `k` in the store, dated like the file `path` (its time `t`); a new one goes into the index.
fn keep(k: &Path, im: &image::RgbaImage, t: std::time::SystemTime, path: &Path) {
    let new = !k.exists();
    if k.parent().is_some_and(|d| fs::create_dir_all(d).is_ok()) && im.save(k).is_ok() {
        let _ = fsops::set_mtime(k, t);
        if new {
            index(k, path);
        }
    }
}

/// The small picture of `path`, at most `size` points wide and high. With `conf` the settings' sources
/// and the store take part (the thumbnail list); without it only the picture formats read here count
/// (the quick view).
pub fn make(path: &Path, size: u32, conf: Option<&Conf>) -> Got {
    let (Some(name), Ok(md)) = (path.file_name().and_then(|n| n.to_str()), fs::metadata(path)) else {
        return Got::None;
    };
    let ext = mech::split_name(name).1.to_lowercase();
    let asks = |c: &Conf| c.fields.iter().any(|f| modes::names(&f.1, modes::DIMS));
    let dims = || conf.is_some_and(asks).then(|| image::image_dimensions(path).ok()).flatten();
    let kept = conf.and_then(|c| c.store.as_ref()).map(|s| slot(&s.0, path, size));
    if let Some(im) = kept.as_deref().and_then(|k| stored(k, &md)) {
        return Got::Pic(color(im.to_rgba8()), dims());
    }
    let pic = source_pic(conf, path, name, &ext, md.len(), size);
    match pic {
        Some(im) => {
            let im = im.thumbnail(size, size).to_rgba8();
            if let (Some(k), Ok(t)) = (kept.as_deref(), md.modified()) {
                keep(k, &im, t, path);
            }
            Got::Pic(color(im), dims())
        }
        None if src_on(conf, 4, name) => head_text(path).map_or(Got::None, Got::Text),
        None => Got::None,
    }
}

fn add_field(win: &mut conf::Win, n: usize, de: bool) {
    let name = modes::FIELDS.get(n).map(|f| format!("[{}]", tr(de, f.0, f.1)));
    let text = format!("{}{}", win.set.get("miniatur.felder"), name.as_deref().unwrap_or("\\n"));
    win.set.set("miniatur.felder", &text);
}

/// The buttons of the pages "Vorschaubilder" and "Erweiterungen". False = the button is not one of them.
/// `rig`: a test or a picture run, which keeps away from the person's own folders.
pub fn conf_push(win: &mut conf::Win, key: &str, de: bool, rig: bool) -> bool {
    let names = || -> Vec<String> { modes::FIELDS.iter().map(|f| tr(de, f.0, f.1).to_string()).collect() };
    let text = (
        tr(de, "Endungen", "Endings"),
        tr(de, "Programm", "Program"),
        tr(de, "Parameter", "Parameters"),
        tr(de, "Vorschaubild", "Thumbnail"),
    );
    match key {
        "miniatur.felder_anfuegen" => {
            let mut items = names();
            items.push(tr(de, "Neue Zeile", "New line").into());
            let then: fn(&mut conf::Win, usize) =
                if de { |w, n| add_field(w, n, true) } else { |w, n| add_field(w, n, false) };
            win.front =
                Some(confx::Front::Pick { title: tr(de, "Feld anfügen", "Append a field").into(), items, then });
        }
        "miniatur.felder_typ" => {
            let heads = [
                (tr(de, "Dateitypen (z. B. *.jpg *.png)", "File types (e.g. *.jpg *.png)"), 0),
                (tr(de, "Felder", "Fields"), 0),
            ];
            win.table("thumbfields", tr(de, "Felder nach Dateityp", "Fields by file type"), &heads);
            win.note = tr(
                de,
                "Felder wie oben, z. B. [Größe]\\n[Bildgröße]; die erste passende Zeile gilt.",
                "Fields as above, e.g. [Size]\\n[Image size]; the first line that fits counts.",
            )
            .into();
        }
        "miniatur.packen_start" => {
            let on = |k: &str| win.set.on(k);
            let (deleted, discs, away) = (
                on("miniatur.entferne_vorschaubilder_fuer_3"),
                on("miniatur.entferne_vorschaubilder_fuer"),
                on("miniatur.entferne_vorschaubilder_fuer_2"),
            );
            let db = db_of(&win.set).filter(|d| !rig || d.starts_with(std::env::temp_dir()));
            win.note = match db.map(|d| clean(&d, deleted, discs, away)) {
                _ if !(deleted || discs || away) => {
                    tr(de, "Erst ankreuzen, was entfernt werden soll.", "Tick first what is to be removed.").into()
                }
                None => tr(de, "Es ist kein Ort für die Datenbank eingetragen.", "No place is named for the database.")
                    .into(),
                Some(Ok((went, stay))) if de => format!("{went} Vorschaubilder entfernt, {stay} behalten."),
                Some(Ok((went, stay))) => format!("{went} thumbnails removed, {stay} kept."),
                Some(Err(e)) => e.to_string(),
            };
        }
        "plugins.wlx" => {
            win.table(
                "viewers",
                tr(de, "Betrachter-Programme", "Viewer programs"),
                &[(text.0, 0), (text.1, 0), (text.2, 0), (text.3, 0)],
            );
            win.note = tr(
                de,
                "F3 startet das Programm (%F = Datei). \"Vorschaubild\": Parameter, mit denen es ein Bild liefert (%F, %T = PNG-Datei, %S = Größe).",
                "F3 starts the program (%F = file). \"Thumbnail\": parameters that make it write a picture (%F, %T = PNG file, %S = size).",
            )
            .into();
        }
        "plugins.wdx" => {
            let title = tr(de, "Eingebaute Dateidetails", "Built-in file details");
            win.front = Some(confx::Front::Pick { title: title.into(), items: names(), then: |_, _| {} });
            win.note = tr(
                de,
                "Für eigene Spalten, Tipps und die Vorschaubilder; Plugins fügen keine hinzu.",
                "For columns of your own, tips and thumbnails; plugins add none.",
            )
            .into();
        }
        "plugins.wfx" => {
            win.note = tr(
                de,
                "Dateisystem-Plugins lädt Twin Panel nicht; Server erreicht man über FTP (Strg+F).",
                "Twin Panel loads no file system plugins; servers are reached by FTP (Ctrl+F).",
            )
            .into()
        }
        "plugins.laden" => {
            win.note = tr(
                de,
                "Twin Panel lädt nichts aus dem Netz nach; Programme lassen sich unten eintragen.",
                "Twin Panel downloads nothing; programs can be listed below.",
            )
            .into()
        }
        _ => return false,
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn jpeg(w: u32, h: u32) -> Vec<u8> {
        let mut out = io::Cursor::new(Vec::new());
        DynamicImage::new_rgb8(w, h).write_to(&mut out, image::ImageFormat::Jpeg).unwrap();
        out.into_inner()
    }

    #[test]
    fn lines_patterns_and_names() {
        let c = Conf {
            fields: vec![("*.png".into(), "[Bildgröße]".into()), ("*.*".into(), "[größe] [nix]\\n[Extension]".into())],
            ..Default::default()
        };
        let field = |f: u8| format!("<{f}>");
        assert_eq!(rows(&c), 2);
        assert_eq!(lines(&c, "a.png", Some((640, 480)), field), ["640 x 480"]);
        assert_eq!(lines(&c, "a.txt", None, field), ["<0> [nix]", "<11>"]);
        assert!(lines(&Conf::default(), "a.txt", None, field).is_empty() && rows(&Conf::default()) == 0);
        assert!(
            ends("pdf, .PS;*.x?z", "a.ps")
                && ends("pdf *.x?z", "b.xyz")
                && !ends("pdf", "pdf")
                && !ends("pdf", "a.pdfx")
        );
        assert!(
            own_name("0123456789abcdef0123456789ABCDEF_96.png") && !own_name("..\\x_96.png") && !own_name("index.txt")
        );
        let s = conf::Settings::default();
        assert!(
            db_of(&s).is_some_and(|d| d.ends_with(if cfg!(windows) { "TwinPanel/Thumbnails" } else { "twin-panel" }))
                && viewer_line(&s, "a.pdf", Path::new("a.pdf")).is_none()
        );
    }

    #[test]
    fn a_name_the_shell_acts_on_never_reaches_the_viewer_line() {
        let mut s = conf::Settings::default();
        s.set_recs("viewers", &[vec!["*.txt".into(), "prog".into(), String::new()]]);
        assert_eq!(viewer_line(&s, "a b.txt", Path::new("a b.txt")).as_deref(), Some("\"prog\" \"a b.txt\""));
        for bad in ["$(id).txt", "`id`.txt", "%PATH%.txt", "a\";id;\".txt"] {
            assert_eq!(viewer_line(&s, bad, Path::new(bad)), None, "{bad}");
        }
    }

    #[test]
    fn previews_store_and_clean_up() {
        let base = std::env::temp_dir().join(format!("twin-panel-thumbs-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("to")).unwrap();
        let (raw, pic, txt, db) = (base.join("shot.dng"), base.join("pic.png"), base.join("note.txt"), base.join("db"));
        // a camera file: something no reader here knows, with a small and a big preview inside
        let bytes = [b"II*\0junk".to_vec(), jpeg(16, 8), vec![7; 100], jpeg(200, 100), vec![7; 100]].concat();
        fs::write(&raw, bytes).unwrap();
        DynamicImage::new_rgb8(40, 20).save(&pic).unwrap();
        fs::write(&txt, "hello\nworld\n").unwrap();
        let mut s = conf::Settings::default();
        s.set("miniatur.datenbank", db.display().to_string());
        s.set("miniatur.benutze_explorer_methode", "0");
        s.set("miniatur.zeige_benutzerdefinierte_fel", "1");
        s.set("miniatur.felder", "[Bildgröße]");
        let c = conf(&s);
        assert!(wanted(&c, "shot.dng") && wanted(&c, "note.txt") && !wanted(&c, "x.bin"));
        assert!(matches!(make(&raw, 96, Some(&c)), Got::Pic(im, None) if im.size == [96, 48]));
        assert!(matches!(make(&pic, 96, Some(&c)), Got::Pic(_, Some((40, 20)))));
        assert!(matches!(make(&txt, 96, Some(&c)), Got::Text(t) if t == "hello\nworld"));
        // letters of two bytes, with the mark in front and without; zeros all over are no text
        for (mark, text) in [("\u{feff}", "grün\nВаня"), ("", "plain\ntext")] {
            let wide: Vec<u8> = format!("{mark}{text}\n").encode_utf16().flat_map(u16::to_le_bytes).collect();
            fs::write(base.join("wide.txt"), wide).unwrap();
            assert!(matches!(make(&base.join("wide.txt"), 96, Some(&c)), Got::Text(t) if t == text));
        }
        fs::write(base.join("wide.txt"), b"a\0\0\0b\0\0\0").unwrap();
        assert!(matches!(make(&base.join("wide.txt"), 96, Some(&c)), Got::None));
        // the quick view knows the picture formats only
        assert!(matches!(make(&raw, 96, None), Got::None) && matches!(make(&txt, 96, None), Got::None));
        s.set("miniatur.interne_vorschaubilder_aus", "0");
        s.set("miniatur.textvorschau_fuer", "0");
        let off = Conf { store: None, ..conf(&s) };
        assert!(matches!(make(&raw, 96, Some(&off)), Got::None) && matches!(make(&txt, 96, Some(&off)), Got::None));

        // both pictures are in the store now, and a stored one is used as long as its file is as old
        let kept = slot(&db, &pic, 96);
        assert!(
            kept.is_file()
                && slot(&db, &raw, 96).is_file()
                && fs::read_to_string(db.join(INDEX)).unwrap().lines().count() == 2
        );
        DynamicImage::new_rgb8(7, 7).save(&kept).unwrap();
        fsops::set_mtime(&kept, fs::metadata(&pic).unwrap().modified().unwrap()).unwrap();
        assert!(matches!(make(&pic, 96, Some(&c)), Got::Pic(im, _) if im.size == [7, 7]));
        fsops::set_mtime(&kept, SystemTime::UNIX_EPOCH + Duration::from_secs(86400)).unwrap();
        assert!(matches!(make(&pic, 96, Some(&c)), Got::Pic(im, _) if im.size == [96, 48]));

        // it follows its file, and the clean-up finds what was left behind
        let (copy, store) = (base.join("to/pic.png"), (db.clone(), 96));
        fs::copy(&pic, &copy).unwrap();
        follow(&store, &pic, Some(&copy), false);
        assert!(kept.is_file() && slot(&db, &copy, 96).is_file());
        follow(&store, &copy, None, true);
        assert!(!slot(&db, &copy, 96).exists());
        fs::remove_file(&raw).unwrap();
        fs::write(db.join("own.png"), "not the store's").unwrap();
        assert_eq!(clean(&db, false, true, true).unwrap(), (0, 2));
        assert_eq!(clean(&db, true, false, false).unwrap(), (1, 1));
        assert!(kept.is_file() && !slot(&db, &raw, 96).exists() && db.join("own.png").is_file());
        forget(&c, std::slice::from_ref(&pic), 96);
        assert!(!kept.exists() && clean(&db, true, false, false).unwrap() == (0, 0));

        // a program makes the picture: here one that hands out a copy of another picture
        #[cfg(windows)]
        {
            let cmd = std::env::var("ComSpec").unwrap();
            let row = |thumb: &str| vec!["xyz".to_string(), cmd.clone(), "/c echo %F".to_string(), thumb.to_string()];
            s.set_recs("viewers", &[row(&format!("/c copy /y {} %T", pic.display()))]);
            let c = conf(&s);
            let odd = base.join("odd.xyz");
            fs::write(&odd, "x").unwrap();
            assert!(
                wanted(&c, "odd.xyz") && matches!(make(&odd, 96, Some(&c)), Got::Pic(im, _) if im.size == [96, 48])
            );
            assert_eq!(viewer_line(&s, "odd.xyz", &odd), Some(format!("\"{cmd}\" /c echo \"{}\"", odd.display())));
            // what the Explorer shows for a picture file
            assert!(system(&pic, 96).is_some_and(|im| im.width() <= 96 && im.width() > 0));
        }
        let _ = fs::remove_dir_all(&base);
    }
}
