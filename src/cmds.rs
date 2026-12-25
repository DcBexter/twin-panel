//! Every built-in command under its name (command line, start menu, buttons), the commands that have
//! no menu entry of their own, and their keys.
#[cfg(all(unix, not(target_os = "macos")))]
use super::trashwin;
use super::{
    address, arcedit, bars, cmd_id, complete, conf_path, copydlg, drive_index, drive_name, egui, find, foldersizes,
    fsops, ftpcopy, ftpget, ftplink, ftptemp, mech, more, pack, params, picks, sys, thumbs, tools, tr, usermenu, watch,
    work, App, Arc, Ask, Busy, Cmd, Dlg, Duration, Entry, HashMap, Instant, Job, Key, Out, Panel, Path, PathBuf, Rect,
    Tree, CMDS_DE, CMDS_EN, KEYS_DE, KEYS_EN,
};
use crate::raw::{At, Raw};
use std::collections::HashSet;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::OnceLock;
use std::{fs, io};
use Cmd::X as C;

/// Commands without a menu entry of their own. Numbers are spelled out at each variant.
#[derive(Clone, Copy, PartialEq)]
pub enum X {
    /// the next command is for: 1 left, 2 right, 3 the other panel; 0 = back to where the focus was
    Side(u8),
    /// 0 mark, 1 unmark, 2 flip; of: 0 as the settings say, 1 files, 2 folders, 3 both
    MarkAll(u8, u8),
    /// asks for a pattern; mark or unmark; of what (as above)
    MarkAsk(bool, u8),
    /// the pattern question, filled with the cursor file's ending
    MarkAskExt(bool),
    /// like the cursor file: 0 ending, 1 name, 2 name and ending, 3 folder; mark or unmark
    Like(u8, bool),
    /// cursor file: 0 unmark, 1 mark, 2 flip; then one row down
    CurSel(u8),
    /// 0 cut, 1 copy, 2 paste
    Clip(u8),
    /// names to the clipboard: 0 plain, 1 with path, 2 with network path; the sum of the columns (1 name, 2 size,
    /// 4 date, 8 attributes); with a header row
    Names(u8, u8, bool),
    /// path to the clipboard: 0 source, 1 target, 2 the folders of the marked files
    PathClip(u8),
    SelFromClip,
    /// marked names to a file: with details, with header, 0 UTF-8 / 1 ANSI / 2 UTF-16
    ToFile(bool, bool, u8),
    /// cursor: 0 first row, 1 first file, 2 last, 3 next, 4 previous, 5 next marked, 6 previous marked;
    /// 7 next drive, 8 previous drive, 9 visited folders, 10 the same unthinned,
    /// 11 folder under the cursor to the left panel, 12 to the right, 13 in a new tab, 14 in a new tab opposite
    Go(u8),
    Drive(u8),
    DriveIdx(u8),
    /// 0 control panel, 1 fonts, 2 network, 3 printers, 4 recycle bin, 5 list of drives, 6 computer management, 7 files open over the network
    Place(u8),
    /// switches one yes/no setting
    Vis(&'static str),
    /// settings window on this page
    Conf(&'static str),
    ColsEdit,
    /// 0 all files, 1 programs, 2 last own filter, 3 ask for a filter, 4 only the marked, 5 quick filter, 6 last quick filter
    Filter(u8),
    /// command line: 0 clear, 1 next, 2 previous command, 3 add path, 4 add name, 5 add both, 6 list of commands
    Line(u8),
    /// 0 left, 1 right, 2 source, 3 target, 4 command line, 5 menu, 6 button bar, 7 vertical bar, 8-11 tree left/right/source/target
    Focus(u8),
    /// 0 minimize, 1 maximize, 2 restore
    Win(u8),
    /// ten per cent more or less (1, -1), or from 50 on the per cent themselves
    Zoom(i16),
    /// width of the left panel in percent
    Split(u8),
    /// trees beside the panels, see `App::sep_cmd`
    Sep(u8),
    WatchOff,
    /// reads the panels and the pictures of the files again
    Icons,
    /// see `App::ftp_cmd`
    FtpDo(u8),
    /// the search box of the list; true = the quick filter goes first
    Find(bool),
    CopySame,
    MkDirOther,
    PackMove,
    Shortcut,
    OpenAs,
    /// 0 the cursor file, 1 the list, 2 the list with subfolders
    Print(u8),
    CountAll,
    /// the pictures of the marked files are made anew
    Thumbs,
    /// the window that changes the buttons between the panels
    Bar2,
    /// the window that changes the commands of the user's own
    Own,
    /// takes over the settings of Total Commander
    Import,
    BranchSel,
    /// the menu of the files: 0 the program's own, 1 the system's, 2 the system's for the folder
    Context(u8),
    /// the system's menu of the drive
    DriveMenu,
    /// the system's window that hands a file to other programs and people
    Modern,
    /// the kinds of new files the system knows
    NewMenu,
    /// the quick view in a window of its own
    SepQuick,
    /// the code page the names of the panel's archive are read in
    ArcEnc,
    SyncCd,
    Help,
    /// what may stand behind commands, and the marks for the panels' names
    HelpCmds,
    /// a command with text by its name; the text is asked for
    Text(&'static str),
    Browser,
    SearchAlone,
    /// the search in the folder under the cursor
    SearchHere,
    QuickOff,
    ConfFile,
    SaveAll,
    /// 0 switch, 1 on, 2 off
    Dark(u8),
    CmpSub,
    /// 0 rights, 1 auditing, 2 owner
    Security(u8),
    Version,
    /// run the command line in a window that stays open
    Keep,
    /// 0 look for an update, 1 all versions, 2 what is new in them
    Update(u8),
    /// says why something does not apply here; see `note_text`
    Note(u8),
    /// 0 new in background, 1 new opposite, 2 new opposite in background, 3 move left, 4 move right,
    /// 5 close duplicates, 6 rename, 7 lock on/off, 8 lock with folder changes on/off, 9 normal, 10 locked,
    /// 11 locked with folder changes, 12-14 the same three for all tabs, 15 swap panels with tabs,
    /// 16 back to the locked folder, 17 menu
    TabDo(u8),
    TabN(u8),
    TabList,
    /// columns of the user's own: 0 menu, 1-9 that set, 100 next, 101 previous, 102/103 the left/right side takes the active side's
    View(u8),
    /// view mode 0-9; 100 menu, 101 switching by folder on/off
    VMode(u8),
    /// order by column n of the list; 99 = the last one
    SortCol(u8),
    /// a further order by this column where the ones before leave names equal; 99 = none any more
    SortMore(u8),
    /// the left edge of a column of that side moves by so many steps; see `modes::edge`
    Widen(u8, u8, i16),
    /// values that cost a look at each file: 0 read all, 1 for the marked files, 2 stop
    Fields(u8),
}

/// Questions of these commands.
#[derive(Clone, Copy)]
pub enum Q {
    Mark(bool, u8),
    ToFile(bool, bool, u8),
    MkDirOther,
    TabName,
    /// the text the drive list shows for the drive in `AppX::ask_word`
    DriveText,
    /// the parameters of a button that asks for them
    BarPar,
    /// the text behind the command in `AppX::ask_word`
    Text,
    /// the user who opens the file in `AppX::as_user`
    #[cfg(all(unix, not(target_os = "macos")))]
    AsUser,
}

/// A column to sort by, and whether downwards.
pub type Order = (u8, bool);

/// What a panel remembers for these commands.
#[derive(Clone, Default)]
pub struct PanelX {
    /// when the list was read from the disk
    pub read_at: Option<std::time::SystemTime>,
    /// the place in the history that a step back or forward is on its way to
    pub step: Option<usize>,
    /// the name the cursor was on when the rows went; it goes back there once new ones are read
    pub under: Option<String>,
    /// the marked names and the first row in view, when they are to come back with the new rows of the same folder
    pub held: Option<(HashSet<String>, usize)>,
    /// only files fitting this pattern are listed
    pub filter: String,
    /// only programs are listed
    pub execs: bool,
    /// quick filter: only names containing this
    pub quick: String,
    /// what is typed goes to the quick filter; and every row of the folder while it is on
    pub live: bool,
    pub all: Option<Vec<Entry>>,
    /// only these names (show only the marked files)
    pub only: Option<HashSet<String>>,
    /// branch view of these files and folders only
    pub branch_of: Vec<String>,
    /// the branch view shows only the first files so far
    pub cut: bool,
    /// the same until they are read, also when that was cancelled
    pub part: bool,
    /// a list of files from elsewhere (the hits of a search): only these are listed, as a branch
    pub feed: Vec<String>,
    /// further orders where the panel's own leaves names equal: column, downwards; and the orders to come back to
    pub more: Vec<Order>,
    pub sort_kept: Option<(Order, Vec<Order>)>,
    /// the file filter to come back to
    pub filter_kept: Option<(String, bool)>,
    /// the text of some files is still being read for the filter, and for the rules that pick a view mode
    pub looking: bool,
    pub mode_open: bool,
    /// the folder `quick`, `only` and `branch_of` belong to
    pub at: PathBuf,
    /// tab: 0 free, 1 locked, 2 locked but folder changes allowed
    pub lock: u8,
    /// the folder a locked tab belongs to
    pub base: PathBuf,
    /// own tab title
    pub title: String,
    /// the server folder a restored tab stands for; it is connected when the tab comes to the front
    pub far: Option<String>,
    /// the view mode put on last (see `modes`)
    pub vmode: usize,
    /// the set of columns shown while the list style is 4
    pub cols: usize,
    /// created and last access per name, read when a column asks for them
    pub times: HashMap<String, [i64; 4]>,
    /// width and height of pictures and the versions of programs, the same way
    pub dims: HashMap<String, (u32, u32)>,
    pub versions: HashMap<String, String>,
    /// bytes, files and folders the status line still shows after the list changed by itself
    pub totals: Option<(u64, u64, u64)>,
}

impl PanelX {
    pub fn visibility<'a>(&'a self, dir: &'a Path, branch: bool) -> impl Fn(&Entry) -> bool + 'a {
        let here = self.at == dir;
        let restrict_branch = branch && here && !self.branch_of.is_empty();
        let quick = if here { self.quick.clone() } else { String::new() };
        move |e| {
            if restrict_branch && !self.in_branch(&e.name) {
                return false;
            }
            if here && self.only.as_ref().is_some_and(|o| !o.contains(&e.name)) {
                return false;
            }
            if e.is_dir {
                return quick.is_empty() || mech::quick_match(&e.name, &quick, false, false);
            }
            self.file_fits(dir, &e.name, &quick)
        }
    }

    /// Whether a name is one of the branch's files or lies inside one of its folders.
    fn in_branch(&self, name: &str) -> bool {
        let below = |d: &str| name.strip_prefix(d).is_some_and(|r| r.starts_with(std::path::is_separator));
        self.branch_of.iter().any(|d| name == *d || below(d))
    }

    /// Whether a file passes the pattern, the programs-only switch and the quick filter.
    fn file_fits(&self, dir: &Path, name: &str, quick: &str) -> bool {
        (self.filter.is_empty() || find::special(&self.filter) || mech::wild(&self.filter, name))
            && (!self.execs || sys::is_program(&dir.at(name)))
            && (quick.is_empty() || mech::quick_match(name, quick, false, false))
    }
}

/// A server file open in an editor: the local copy, the connection, the path there, the copy's time and size.
pub struct FtpEdit {
    pub kept: ftptemp::Kept,
    pub link: Arc<ftplink::Link>,
    /// the path there
    pub remote: String,
    /// the copy when it was last looked at
    pub seen: crate::watch::Stamp,
}

/// What follows a job.
pub type JobEnd = Box<dyn FnOnce(&mut App, bool)>;

/// What the program remembers for these commands.
#[derive(Default)]
pub struct AppX {
    pub clip: crate::clip::State,
    #[cfg(all(unix, not(target_os = "macos")))]
    pub bus: Option<std::sync::mpsc::Receiver<(Vec<String>, bool)>>,
    pub update: crate::update::State,
    pub import_asked: bool,
    /// transfers from and to a server that run beside the window's work
    pub ftp_bg: Vec<Busy>,
    /// Independent checksum workers keep their result until no dialog is active.
    pub checks_bg: Vec<Busy>,
    /// server files open in an editor
    pub ftp_edits: Vec<FtpEdit>,
    pub ftp_look: Option<Instant>,
    /// when the work in `busy` began, if it is work on a server
    pub ftp_since: Option<Instant>,
    /// what copies from and to servers want to know
    pub ftp_asks: ftpcopy::Asks,
    /// their speed limit in kB/s (0 = none), as the settings have it now
    pub ftp_rate: Arc<std::sync::atomic::AtomicU32>,
    pub watch: watch::Watch,
    pub side_back: Option<usize>,
    /// what follows the job in front; it is told whether all of it was done, without an error or a file left out
    pub then: Option<JobEnd>,
    /// the packing runs still to do (the last one first)
    pub packq: Vec<pack::Req>,
    /// a move from one archive into another: what goes from the first (its folder, the names) once all is packed
    pub arc_gone: super::arch::Gone,
    /// what follows the work in front needs nothing of the panels: it can go on behind them
    pub free: bool,
    /// the step in front belongs to work behind the panels, beside the queue (true) or in it; there it goes back to
    pub behind: Option<bool>,
    /// the question whether to quit although jobs are running is open
    pub quit: bool,
    /// a dialog was open already at the end of the last drawn frame, so Enter is meant for it
    pub had_dlg: bool,
    /// how names beyond ASCII go into ZIP files, once asked
    pub pack_names: Option<u8>,
    /// windows waiting behind the one they opened (the pack window behind the settings), the last on top
    pub back: Vec<Dlg>,
    /// finds that lay in archives or on servers, copied for the panel or a program; they go with this one
    pub unpacked: Vec<ftptemp::CopyDir>,
    pub sync_cd: bool,
    pub drives: super::drivelist::Drives,
    /// a folder change that must not open a tab or pull the other panel along
    pub plain_move: bool,
    /// the next pasted text is a list of names to mark
    pub paste_sel: bool,
    /// the first button of the menu bar
    pub menu: Option<egui::Id>,
    pub last_filter: String,
    pub last_quick: String,
    /// the trees beside the panels, each with the folder of its panel it last showed
    pub trees: [Option<(Tree, PathBuf)>; 2],
    /// the tree that has the keyboard
    pub tree_focus: Option<usize>,
    /// folders are not watched until this is switched back or the program ends
    pub watch_off: bool,
    /// place in the list of old commands
    pub hist_at: Option<usize>,
    /// the tab shown before the open one, per side
    pub last_tab: [usize; 2],
    /// when view modes last ran commands of theirs, and how often since
    pub mode_runs: Option<(std::time::Instant, u8)>,
    /// the fonts in use: file, name, size of the list, main window and dialog fonts
    pub fonts: [Option<(String, String, f32)>; 7],
    /// when answers about the text in files go into the lists again
    pub look_next: Option<Instant>,
    /// switches set for this run alone, by their key: how they stand, and what the settings file keeps
    pub unsaved: HashMap<&'static str, (bool, bool)>,
    pub icon_lib: String,
    /// the list of folders open under a part of a path line
    pub crumb: Option<more::Crumb>,
    /// the menu bar from the user's menu file
    pub own_menu: Option<Arc<Vec<usermenu::MenuItem>>>,
    /// redefined keys ("CTRL+F5") and aliases of the command line, each with the line it runs
    pub keys: Vec<(String, String)>,
    pub alias: Vec<(String, String)>,
    /// the folders visited and how often
    pub often: Vec<(PathBuf, u32)>,
    /// the history list has just opened and looks for its place
    pub hist_scroll: bool,
    /// where the panels and the F8 button are, for what the mouse drops there
    pub rects: [Option<Rect>; 2],
    pub f8: Option<Rect>,
    /// per side: the first row shown, and the rows as `views::rows_take` gives them
    pub rows: [(usize, Vec<(Rect, f32)>); 2],
    pub drag: Option<super::dnd::Drag>,
    /// how files leave the window, and those that left it last
    pub osdrag: Option<super::osdrag::Sys>,
    pub typed: super::dialogs::Typed,
    pub out: Option<super::osdrag::Out>,
    pub comp: complete::Comp,
    pub sizes: [Option<foldersizes::Sizes>; 2],
    /// where the search program's tool was found, once it was looked for
    pub es: Option<Option<PathBuf>>,
    /// the button whose parameters are being asked for
    pub bar_wait: Option<bars::Btn>,
    /// a button cut or copied on a bar, and per bar the ones it showed before, each with its file
    pub bar_clip: Option<bars::Btn>,
    pub bar_back: [Vec<(String, Vec<bars::Btn>)>; 2],
    /// commands that wait for the one before them, until when, and how many ran in this row
    pub chain: std::collections::VecDeque<String>,
    pub wake: Option<Instant>,
    pub chain_n: u16,
    /// the command whose text is being asked for
    pub ask_word: String,
    #[cfg(all(unix, not(target_os = "macos")))]
    pub as_user: Option<PathBuf>,
    /// the window fills the screen when it opens
    pub maxed: bool,
    /// the first frame has looked whether the window is on a screen
    pub placed: bool,
    /// pixels per point of the main window, known from the first frame on
    pub scale: f32,
    /// from the settings file: the order each panel had, and the name its cursor stood on
    pub start_sort: [String; 2],
    pub start_at: [Option<String>; 2],
    /// the first copy that runs: it saves what the panels show when it ends
    pub first: bool,
    /// started for one window alone: the program ends with it
    pub alone: bool,
    /// connections of the usual settings file while another one holds those in use
    pub servers_kept: Vec<String>,
    /// the keys held down in this frame: Shift, Ctrl, Alt
    pub mods: egui::Modifiers,
    /// how many commands of the user's own are running one inside the other
    pub own_deep: u8,
    /// pictures of buttons by the file they come from
    pub bar_pics: HashMap<String, super::bars::FilePic>,
    /// what was typed behind a command that opens a window, until that window takes it
    pub arg: Option<String>,
    /// the quick view shows in a window of its own
    pub sepq: bool,
    /// the quick view beside the list has the keyboard
    pub qfocus: bool,
    /// the windows of the viewer
    pub wins: super::viewer::Wins,
    /// the right button was held long enough for the menu; nothing more until it is let go
    pub menu_held: bool,
}

pub struct Row {
    pub name: String,
    pub side: u8,
    pub cmd: Cmd,
    /// b'j' works, b't' works in part, b'n' only says why not
    pub state: u8,
}

/// All columns of `X::Names`.
pub const DETAILS: u8 = 15;

const J: u8 = b'j';
const T: u8 = b't';
const N: u8 = b'n';

/// One command per panel: the names start with cm_Src, cm_Left and cm_Right.
const VIEWS: &[(&str, Cmd, u8)] = &[
    ("Comments", Cmd::Mode(2), J),
    ("Short", Cmd::Mode(1), J),
    ("Long", Cmd::Mode(0), J),
    ("Tree", Cmd::Tree, J),
    ("QuickView", Cmd::Quick, J),
    ("QuickInternalOnly", Cmd::Quick, J),
    ("HideQuickView", C(X::QuickOff), J),
    ("Execs", C(X::Filter(1)), J),
    ("AllFiles", C(X::Filter(0)), J),
    ("UserSpec", C(X::Filter(2)), J),
    ("UserDef", C(X::Filter(3)), J),
    ("ByName", Cmd::Sort(0), J),
    ("ByExt", Cmd::Sort(1), J),
    ("BySize", Cmd::Sort(2), J),
    ("ByDateTime", Cmd::Sort(3), J),
    ("Unsorted", Cmd::Sort(4), J),
    ("NegOrder", Cmd::Reverse, J),
    ("OpenDrives", C(X::Place(5)), J),
    ("Thumbs", Cmd::Mode(3), J),
    ("CustomViewMenu", C(X::View(0)), J),
    ("PathFocus", Cmd::Cd, J),
    ("ViewModeList", C(X::VMode(100)), J),
];

/// The same with cm_Src, cm_Trg, cm_Left and cm_Right.
const FOUR: &[(&str, Cmd, u8)] =
    &[("TabsList", C(X::TabList), J), ("NextCustomView", C(X::View(100)), J), ("PrevCustomView", C(X::View(101)), J)];

const BASE: &[(&str, u8, Cmd, u8)] = &[
    ("cm_LeftDirBranch", 1, Cmd::Branch, J),
    ("cm_LeftDirBranchSel", 1, C(X::BranchSel), J),
    ("cm_RightDirBranch", 2, Cmd::Branch, J),
    ("cm_RightDirBranchSel", 2, C(X::BranchSel), J),
    // file operations
    ("cm_List", 0, Cmd::View, J),
    ("cm_ListInternalOnly", 0, Cmd::ViewCur, J),
    ("cm_ListInternalMulti", 0, Cmd::View, J),
    ("cm_ListOnly", 0, Cmd::ViewCur, J),
    ("cm_ListMulti", 0, Cmd::View, J),
    ("cm_ListExternal", 0, Cmd::ViewExt, J),
    ("cm_Edit", 0, Cmd::Edit, J),
    ("cm_EditNewFile", 0, Cmd::NewFile, J),
    ("cm_EditFileMenu", 0, C(X::NewMenu), J),
    ("cm_EditExistingFile", 0, Cmd::Edit, J),
    ("cm_Copy", 0, Cmd::Copy, J),
    ("cm_CopySamePanel", 0, C(X::CopySame), J),
    ("cm_CopyOtherPanel", 0, Cmd::Copy, J),
    ("cm_RenMov", 0, Cmd::Move, J),
    ("cm_MkDir", 0, Cmd::MkDir, J),
    ("cm_MkDirOther", 0, C(X::MkDirOther), J),
    ("cm_Delete", 0, Cmd::Delete, J),
    ("cm_TestArchive", 0, Cmd::TestZip, J),
    ("cm_PackFiles", 0, Cmd::Pack, J),
    ("cm_CopyToArchive", 0, Cmd::Pack, J),
    ("cm_MoveToArchive", 0, C(X::PackMove), J),
    ("cm_UnpackFiles", 0, Cmd::Unpack, J),
    ("cm_RenameOnly", 0, Cmd::Rename, J),
    ("cm_RenameSingleFile", 0, Cmd::Rename, J),
    ("cm_MoveOnly", 0, Cmd::Move, J),
    ("cm_Properties", 0, Cmd::Props, J),
    ("cm_ModernShare", 0, C(X::Modern), T),
    ("cm_CreateShortcut", 0, C(X::Shortcut), J),
    ("cm_Return", 0, Cmd::Open, J),
    ("cm_OpenAsUser", 0, C(X::OpenAs), J),
    ("cm_Split", 0, Cmd::Split, J),
    ("cm_Combine", 0, Cmd::Combine, J),
    ("cm_Encode", 0, Cmd::Encode, J),
    ("cm_Decode", 0, Cmd::Decode, J),
    ("cm_CRCcreate", 0, Cmd::SumMake, J),
    ("cm_CRCcheck", 0, Cmd::SumCheck, J),
    ("cm_SetAttrib", 0, Cmd::Attr, J),
    // configuration
    ("cm_Config", 0, Cmd::Options, J),
    ("cm_LayoutConfig", 0, C(X::Conf("layout")), J),
    ("cm_DisplayConfig", 0, C(X::Conf("ansicht")), J),
    ("cm_IconConfig", 0, C(X::Conf("symbole")), J),
    ("cm_FontConfig", 0, C(X::Conf("schrift")), J),
    ("cm_ColorConfig", 0, C(X::Conf("farben")), J),
    ("cm_ConfTabChange", 0, C(X::Conf("format")), J),
    ("cm_DirTabsConfig", 0, C(X::Conf("tabs")), J),
    ("cm_CustomColumnConfig", 0, C(X::Conf("spalten")), J),
    ("cm_CustomColumnDlg", 0, C(X::ColsEdit), J),
    ("cm_ConfigViewModes", 0, C(X::Conf("modus")), J),
    ("cm_ConfigViewModeSwitch", 0, C(X::Conf("automodus")), J),
    ("cm_LanguageConfig", 0, C(X::Conf("sprache")), J),
    ("cm_Config2", 0, C(X::Conf("operation")), J),
    ("cm_EditConfig", 0, C(X::Conf("viewer")), J),
    ("cm_ConfigLister", 0, C(X::Conf("viewer")), J),
    ("cm_CopyConfig", 0, C(X::Conf("kopieren")), J),
    ("cm_RefreshConfig", 0, C(X::Conf("refresh")), J),
    ("cm_QuickSearchConfig", 0, C(X::Conf("schnellsuche")), J),
    ("cm_FtpConfig", 0, C(X::Conf("ftp")), J),
    ("cm_PluginsConfig", 0, C(X::Conf("plugins")), J),
    ("cm_ThumbnailsConfig", 0, C(X::Conf("miniatur")), J),
    ("cm_LogConfig", 0, C(X::Conf("log")), J),
    ("cm_IgnoreConfig", 0, C(X::Conf("ignorier")), J),
    ("cm_HistoryConfig", 0, C(X::Conf("verlauf")), J),
    ("cm_PackerConfig", 0, C(X::Conf("packer")), J),
    ("cm_ZipPackerConfig", 0, C(X::Conf("zip")), J),
    ("cm_7ZipPackerConfig", 0, C(X::Conf("7zip")), J),
    ("cm_Confirmation", 0, C(X::Conf("diverses")), J),
    ("cm_ConfigSavePos", 0, Cmd::SavePos, J),
    ("cm_ButtonConfig", 0, Cmd::EditBar, J),
    ("cm_ButtonConfig2", 0, C(X::Bar2), J),
    ("cm_ConfigSaveSettings", 0, C(X::SaveAll), J),
    ("cm_ConfigChangeIniFiles", 0, C(X::ConfFile), J),
    ("cm_ConfigSaveDirHistory", 0, C(X::SaveAll), J),
    ("cm_ChangeStartMenu", 0, Cmd::EditStart, J),
    // network
    ("cm_NetConnect", 0, Cmd::NetMap, J),
    ("cm_NetDisconnect", 0, Cmd::NetUnmap, J),
    ("cm_NetShareDir", 0, Cmd::Share, J),
    ("cm_NetUnshareDir", 0, Cmd::Unshare, J),
    ("cm_AdministerServer", 0, C(X::Place(6)), J),
    ("cm_ShowFileUser", 0, C(X::Place(7)), T),
    // misc
    ("cm_GetFileSpace", 0, Cmd::CalcSpace, J),
    ("cm_VolumeId", 0, Cmd::VolLabel, J),
    ("cm_VersionInfo", 0, C(X::Version), J),
    ("cm_ExecuteDOS", 0, Cmd::Shell, J),
    ("cm_CompareDirs", 0, Cmd::CmpDirs, J),
    ("cm_CompareDirsWithSubdirs", 0, C(X::CmpSub), J),
    ("cm_ContextMenu", 0, C(X::Context(1)), J),
    ("cm_DriveContextMenu", 0, C(X::DriveMenu), J),
    ("cm_ContextMenuInternal", 0, C(X::Context(0)), J),
    ("cm_ContextMenuInternalCursor", 0, C(X::Context(0)), J),
    ("cm_ShowRemoteMenu", 0, C(X::Context(1)), J),
    ("cm_SyncChangeDir", 0, C(X::SyncCd), J),
    ("cm_EditComment", 0, Cmd::Note, J),
    ("cm_FocusLeft", 0, C(X::Focus(0)), J),
    ("cm_FocusRight", 0, C(X::Focus(1)), J),
    ("cm_FocusSrc", 0, C(X::Focus(2)), J),
    ("cm_FocusTrg", 0, C(X::Focus(3)), J),
    ("cm_FocusCmdLine", 0, C(X::Focus(4)), J),
    ("cm_FocusButtonBar", 0, C(X::Focus(6)), J),
    ("cm_FocusLeftTree", 0, C(X::Focus(8)), J),
    ("cm_FocusRightTree", 0, C(X::Focus(9)), J),
    ("cm_FocusSrcTree", 0, C(X::Focus(10)), J),
    ("cm_FocusTrgTree", 0, C(X::Focus(11)), J),
    ("cm_FocusMainMenu", 0, C(X::Focus(5)), J),
    ("cm_FocusButtonBarVertical", 0, C(X::Focus(7)), J),
    ("cm_CountDirContent", 0, C(X::CountAll), J),
    ("cm_UnloadPlugins", 0, C(X::Note(0)), N),
    ("cm_DirMatch", 0, Cmd::CmpHide, J),
    ("cm_Exchange", 0, Cmd::Swap, J),
    ("cm_MatchSrc", 0, Cmd::Match, J),
    ("cm_ReloadSelThumbs", 0, C(X::Thumbs), J),
    ("cm_ReloadBarIcons", 0, Cmd::Reread, J),
    ("cm_ReloadFileIcons", 0, C(X::Icons), J),
    // parallel port
    ("cm_DirectCableConnect", 0, C(X::Note(1)), N),
    ("cm_NTinstallDriver", 0, C(X::Note(1)), N),
    ("cm_NTremoveDriver", 0, C(X::Note(1)), N),
    // print
    ("cm_PrintDir", 0, C(X::Print(1)), J),
    ("cm_PrintDirSub", 0, C(X::Print(2)), J),
    ("cm_PrintFile", 0, C(X::Print(0)), J),
    // mark
    ("cm_SpreadSelection", 0, Cmd::SelGroup, J),
    ("cm_SpreadSelectionCurrentExt", 0, C(X::MarkAskExt(true)), J),
    ("cm_SelectBoth", 0, C(X::MarkAsk(true, 3)), J),
    ("cm_SelectFiles", 0, C(X::MarkAsk(true, 1)), J),
    ("cm_SelectFolders", 0, C(X::MarkAsk(true, 2)), J),
    ("cm_ShrinkSelection", 0, Cmd::UnselGroup, J),
    ("cm_ShrinkSelectionCurrentExt", 0, C(X::MarkAskExt(false)), J),
    ("cm_ClearFiles", 0, C(X::MarkAsk(false, 1)), J),
    ("cm_ClearFolders", 0, C(X::MarkAsk(false, 2)), J),
    ("cm_ClearSelCfg", 0, C(X::MarkAsk(false, 0)), J),
    ("cm_SelectAll", 0, Cmd::SelAll, J),
    ("cm_SelectAllBoth", 0, C(X::MarkAll(0, 3)), J),
    ("cm_SelectAllFiles", 0, C(X::MarkAll(0, 1)), J),
    ("cm_SelectAllFolders", 0, C(X::MarkAll(0, 2)), J),
    ("cm_ClearAll", 0, Cmd::UnselAll, J),
    ("cm_ClearAllFiles", 0, C(X::MarkAll(1, 1)), J),
    ("cm_ClearAllFolders", 0, C(X::MarkAll(1, 2)), J),
    ("cm_ClearAllCfg", 0, C(X::MarkAll(1, 0)), J),
    ("cm_ExchangeSelection", 0, Cmd::Invert, J),
    ("cm_ExchangeSelBoth", 0, C(X::MarkAll(2, 3)), J),
    ("cm_ExchangeSelFiles", 0, C(X::MarkAll(2, 1)), J),
    ("cm_ExchangeSelFolders", 0, C(X::MarkAll(2, 2)), J),
    ("cm_SelectCurrentExtension", 0, Cmd::SelExt, J),
    ("cm_UnselectCurrentExtension", 0, C(X::Like(0, false)), J),
    ("cm_SelectCurrentName", 0, C(X::Like(1, true)), J),
    ("cm_UnselectCurrentName", 0, C(X::Like(1, false)), J),
    ("cm_SelectCurrentNameExt", 0, C(X::Like(2, true)), J),
    ("cm_UnselectCurrentNameExt", 0, C(X::Like(2, false)), J),
    ("cm_SelectCurrentPath", 0, C(X::Like(3, true)), J),
    ("cm_UnselectCurrentPath", 0, C(X::Like(3, false)), J),
    ("cm_RestoreSelection", 0, Cmd::SelRestore, J),
    ("cm_SaveSelection", 0, Cmd::SelSave, J),
    ("cm_SaveSelectionToFile", 0, Cmd::SelToFile, J),
    ("cm_SaveSelectionToFileA", 0, C(X::ToFile(false, false, 1)), J),
    ("cm_SaveSelectionToFileW", 0, C(X::ToFile(false, false, 2)), J),
    ("cm_SaveDetailsToFile", 0, C(X::ToFile(true, false, 0)), J),
    ("cm_SaveDetailsToFileA", 0, C(X::ToFile(true, false, 1)), J),
    ("cm_SaveDetailsToFileW", 0, C(X::ToFile(true, false, 2)), J),
    ("cm_SaveHdrDetailsToFile", 0, C(X::ToFile(true, true, 0)), J),
    ("cm_SaveHdrDetailsToFileA", 0, C(X::ToFile(true, true, 1)), J),
    ("cm_SaveHdrDetailsToFileW", 0, C(X::ToFile(true, true, 2)), J),
    ("cm_LoadSelectionFromFile", 0, Cmd::SelFromFile, J),
    ("cm_LoadSelectionFromClip", 0, C(X::SelFromClip), J),
    ("cm_Select", 0, C(X::CurSel(1)), J),
    ("cm_UnSelect", 0, C(X::CurSel(0)), J),
    ("cm_Reverse", 0, C(X::CurSel(2)), J),
    // security
    ("cm_EditPermissionInfo", 0, C(X::Security(0)), T),
    ("cm_EditAuditInfo", 0, C(X::Security(1)), T),
    ("cm_EditOwnerInfo", 0, C(X::Security(2)), T),
    // clipboard
    ("cm_CutToClipboard", 0, C(X::Clip(0)), J),
    ("cm_CopyToClipboard", 0, C(X::Clip(1)), J),
    ("cm_PasteFromClipboard", 0, C(X::Clip(2)), J),
    ("cm_CopyNamesToClip", 0, Cmd::CopyNames, J),
    ("cm_CopyFullNamesToClip", 0, Cmd::CopyPaths, J),
    ("cm_CopyNetNamesToClip", 0, C(X::Names(2, 1, false)), J),
    ("cm_CopyPathOfFilesToClip", 0, C(X::PathClip(2)), J),
    ("cm_CopySrcPathToClip", 0, C(X::PathClip(0)), J),
    ("cm_CopyTrgPathToClip", 0, C(X::PathClip(1)), J),
    ("cm_CopyFileDetailsToClip", 0, Cmd::CopyDetails, J),
    ("cm_CopyFpFileDetailsToClip", 0, C(X::Names(1, DETAILS, false)), J),
    ("cm_CopyNetFileDetailsToClip", 0, C(X::Names(2, DETAILS, false)), J),
    ("cm_CopyHdrFileDetailsToClip", 0, C(X::Names(0, DETAILS, true)), J),
    ("cm_CopyHdrFpFileDetailsToClip", 0, C(X::Names(1, DETAILS, true)), J),
    ("cm_CopyHdrNetFileDetailsToClip", 0, C(X::Names(2, DETAILS, true)), J),
    // FTP
    ("cm_FtpConnect", 0, Cmd::FtpList, J),
    ("cm_FtpNew", 0, Cmd::FtpNew, J),
    ("cm_FtpDisconnect", 0, Cmd::FtpOff, J),
    ("cm_FtpHiddenFiles", 0, C(X::FtpDo(0)), J),
    ("cm_FtpAbort", 0, C(X::FtpDo(1)), J),
    ("cm_FtpResumeDownload", 0, C(X::FtpDo(2)), J),
    ("cm_FtpSelectTransferMode", 0, C(X::FtpDo(3)), J),
    ("cm_FtpAddToList", 0, C(X::FtpDo(4)), J),
    ("cm_FtpDownloadList", 0, C(X::FtpDo(5)), J),
    ("cm_FtpChmod", 0, C(X::FtpDo(6)), J),
    ("cm_FtpRawCommand", 0, C(X::FtpDo(7)), J),
    ("cm_FtpDownloadUrl", 0, C(X::FtpDo(8)), J),
    // navigation
    ("cm_GoToPreviousDir", 0, Cmd::Back, J),
    ("cm_GoToNextDir", 0, Cmd::Forward, J),
    ("cm_DirectoryHistory", 0, C(X::Go(9)), J),
    ("cm_DirectoryHistoryNoThinning", 0, C(X::Go(10)), J),
    ("cm_GoToPreviousLocalDir", 0, Cmd::Back, J),
    ("cm_GoToNextLocalDir", 0, Cmd::Forward, J),
    ("cm_DirectoryHotlist", 0, Cmd::Hotlist, J),
    ("cm_GoToRoot", 0, Cmd::Root, J),
    ("cm_GoToParent", 0, Cmd::Parent, J),
    ("cm_GoToDir", 0, Cmd::Open, J),
    ("cm_OpenDesktop", 0, Cmd::Desktop, J),
    ("cm_OpenDrives", 0, C(X::Place(5)), J),
    ("cm_OpenControls", 0, C(X::Place(0)), J),
    ("cm_OpenFonts", 0, C(X::Place(1)), J),
    ("cm_OpenNetwork", 0, C(X::Place(2)), J),
    ("cm_OpenPrinters", 0, C(X::Place(3)), J),
    ("cm_OpenRecycled", 0, C(X::Place(4)), J),
    ("cm_CDtree", 0, Cmd::CdTree, J),
    ("cm_TransferLeft", 0, C(X::Go(11)), J),
    ("cm_TransferRight", 0, C(X::Go(12)), J),
    ("cm_EditPath", 0, Cmd::Cd, J),
    ("cm_GoToFirstEntry", 0, C(X::Go(0)), J),
    ("cm_GoToFirstFile", 0, C(X::Go(1)), J),
    ("cm_GoToNextDrive", 0, C(X::Go(7)), J),
    ("cm_GoToPreviousDrive", 0, C(X::Go(8)), J),
    ("cm_GoToNextSelected", 0, C(X::Go(5)), J),
    ("cm_GoToPrevSelected", 0, C(X::Go(6)), J),
    ("cm_GoToNext", 0, C(X::Go(3)), J),
    ("cm_GoToPrev", 0, C(X::Go(4)), J),
    ("cm_GoToLast", 0, C(X::Go(2)), J),
    ("cm_GoToDriveA", 0, C(X::Drive(b'a')), J),
    ("cm_GoToDriveC", 0, C(X::Drive(b'c')), J),
    ("cm_GoToDriveD", 0, C(X::Drive(b'd')), J),
    ("cm_GoToDriveE", 0, C(X::Drive(b'e')), J),
    ("cm_GoToDriveF", 0, C(X::Drive(b'f')), J),
    ("cm_GoToDriveZ", 0, C(X::Drive(b'z')), J),
    ("cm_OpenDriveByIndex", 0, C(X::DriveIdx(1)), J),
    // help
    ("cm_HelpIndex", 0, C(X::Help), J),
    ("cm_Keyboard", 0, Cmd::Keys, J),
    ("cm_Register", 0, C(X::Note(2)), N),
    ("cm_VisitHomepage", 0, C(X::Update(2)), J),
    ("cm_CheckForUpdates", 0, C(X::Update(0)), J),
    ("cm_OwnCommands", 0, C(X::Own), J),
    ("cm_ImportSettings", 0, C(X::Import), J),
    ("cm_OtherVersion", 0, C(X::Update(1)), J),
    ("cm_About", 0, Cmd::About, J),
    // window
    ("cm_Exit", 0, Cmd::Exit, J),
    ("cm_Minimize", 0, C(X::Win(0)), J),
    ("cm_Maximize", 0, C(X::Win(1)), J),
    ("cm_Restore", 0, C(X::Win(2)), J),
    // command line
    ("cm_ClearCmdLine", 0, C(X::Line(0)), J),
    ("cm_NextCommand", 0, C(X::Line(1)), J),
    ("cm_PrevCommand", 0, C(X::Line(2)), J),
    ("cm_AddPathToCmdline", 0, C(X::Line(3)), J),
    ("cm_AddFileNameToCmdline", 0, C(X::Line(4)), J),
    ("cm_AddPathAndFileNameToCmdline", 0, C(X::Line(5)), J),
    ("cm_ShowCmdLineHistory", 0, C(X::Line(6)), J),
    // tools
    ("cm_MultiRenameFiles", 0, Cmd::MultiRename, J),
    ("cm_SysInfo", 0, Cmd::SysInfo, J),
    ("cm_OpenTransferManager", 0, Cmd::Transfers, J),
    ("cm_SearchFor", 0, Cmd::Search, J),
    ("cm_SearchForInCurDir", 0, C(X::SearchHere), J),
    ("cm_SearchStandalone", 0, C(X::SearchAlone), J),
    ("cm_FileSync", 0, Cmd::Sync, J),
    ("cm_Associate", 0, Cmd::Assoc, J),
    ("cm_InternalAssociate", 0, Cmd::InternalAssoc, J),
    ("cm_CompareFilesByContent", 0, Cmd::Diff, J),
    ("cm_IntCompareFilesByContent", 0, Cmd::Diff, J),
    ("cm_CommandBrowser", 0, C(X::Browser), J),
    ("cm_SeparateQuickView", 0, C(X::SepQuick), J),
    ("cm_SeparateQuickInternalOnly", 0, C(X::SepQuick), J),
    ("cm_UpdateQuickView", 0, Cmd::Reread, J),
    // view
    ("cm_VisButtonBar", 0, C(X::Vis("layout.buttonbar")), J),
    ("cm_VisButtonBar2", 0, C(X::Vis("layout.buttonbar_2_vertikal")), J),
    ("cm_VisDriveButtons", 0, C(X::Vis("layout.laufwerksbuttons")), J),
    ("cm_VisTwoDriveButtons", 0, C(X::Vis("layout.zwei_laufwerksbuttonbars_fes")), J),
    ("cm_VisFlatDriveButtons", 0, C(X::Vis("layout.flache_icons")), J),
    ("cm_VisFlatInterface", 0, C(X::Vis("layout.flache_benutzeroberflaeche_b")), J),
    ("cm_VisDriveCombo", 0, C(X::Vis("layout.laufwerksliste_herunterklapp")), J),
    ("cm_VisCurDir", 0, C(X::Vis("layout.aktuellen_pfad")), J),
    ("cm_VisBreadCrumbs", 0, C(X::Vis("layout.anklickbare_pfadteile_brotkr")), J),
    ("cm_VisTabHeader", 0, C(X::Vis("layout.tabulatorenzeile")), J),
    ("cm_VisStatusBar", 0, C(X::Vis("layout.statusinformationen")), J),
    ("cm_VisCmdLine", 0, C(X::Vis("layout.kommandozeile")), J),
    ("cm_VisKeyButtons", 0, C(X::Vis("layout.funktionstastenknoepfe")), J),
    ("cm_ShowHint", 0, C(X::Vis("ansicht.hilfstexte_zu_knoepfen")), J),
    ("cm_ShowQuickSearch", 0, C(X::Find(false)), J),
    ("cm_QuickSearch", 0, C(X::Find(true)), J),
    ("cm_QuickFilter", 0, C(X::Filter(5)), J),
    ("cm_VerticalPanels", 0, Cmd::Vertical, J),
    ("cm_SwitchLongNames", 0, C(X::Vis("ansicht.lange_dateinamen_verwenden")), J),
    ("cm_RereadSource", 0, Cmd::Reread, J),
    ("cm_ShowOnlySelected", 0, C(X::Filter(4)), J),
    ("cm_SwitchHidSys", 0, Cmd::Hidden, J),
    ("cm_SwitchHid", 0, Cmd::Hidden, J),
    ("cm_SwitchSys", 0, C(X::Vis("ansicht.systemdateien_anzeigen")), J),
    ("cm_Switch83Names", 0, C(X::Vis("ansicht.alte_8_3")), J),
    ("cm_SwitchDirSort", 0, C(X::Vis("ansicht.sortieren_von_verzeichnissen")), J),
    ("cm_DirBranch", 0, Cmd::Branch, J),
    ("cm_DirBranchSel", 0, C(X::BranchSel), J),
    ("cm_50Percent", 0, C(X::Split(50)), J),
    ("cm_100Percent", 0, C(X::Split(100)), J),
    ("cm_VisDirTabs", 0, C(X::Vis("layout.ordner_tabs")), J),
    ("cm_VisXPthemeBackground", 0, C(X::Vis("layout.windows_xp_themen")), J),
    ("cm_SwitchOverlayIcons", 0, C(X::Vis("symbole.zeige_overlay_symbole")), J),
    ("cm_VisHistHotButtons", 0, C(X::Vis("layout.buttons_fuer_verzeichnislist")), J),
    ("cm_SwitchWatchDirs", 0, C(X::WatchOff), J),
    ("cm_SwitchIgnoreList", 0, C(X::Vis("ignorier.folgende_dateien_und")), J),
    ("cm_SwitchX64Redirection", 0, C(X::Note(4)), N),
    ("cm_SeparateTreeOff", 0, C(X::Sep(0)), J),
    ("cm_SeparateTree1", 0, C(X::Sep(1)), J),
    ("cm_SeparateTree2", 0, C(X::Sep(2)), J),
    ("cm_SwitchSeparateTree", 0, C(X::Sep(3)), J),
    ("cm_ToggleSeparateTree1", 0, C(X::Sep(4)), J),
    ("cm_ToggleSeparateTree2", 0, C(X::Sep(5)), J),
    ("cm_ChangeArchiveEncoding", 0, C(X::ArcEnc), J),
    ("cm_SwitchDarkMode", 0, C(X::Dark(0)), J),
    ("cm_EnableDarkMode", 0, C(X::Dark(1)), J),
    ("cm_DisableDarkMode", 0, C(X::Dark(2)), J),
    ("cm_SwitchColorsByFileType", 0, C(X::Vis("farben.nach_typ")), J),
    ("cm_SwitchFileTipWindows", 0, C(X::Vis("ansicht.zeige_vollen_dateinamen")), J),
    ("cm_ZoomIn", 0, C(X::Zoom(1)), J),
    ("cm_ZoomOut", 0, C(X::Zoom(-1)), J),
    // tabs
    ("cm_OpenNewTab", 0, Cmd::NewTab, J),
    ("cm_OpenNewTabBg", 0, C(X::TabDo(0)), J),
    ("cm_OpenNewTabOther", 0, C(X::TabDo(1)), J),
    ("cm_OpenNewTabBgOther", 0, C(X::TabDo(2)), J),
    ("cm_OpenDirInNewTab", 0, C(X::Go(13)), J),
    ("cm_OpenDirInNewTabOther", 0, C(X::Go(14)), J),
    ("cm_SwitchToNextTab", 0, Cmd::Tab(1), J),
    ("cm_SwitchToPreviousTab", 0, Cmd::Tab(-1), J),
    ("cm_MoveTabLeft", 0, C(X::TabDo(3)), J),
    ("cm_MoveTabRight", 0, C(X::TabDo(4)), J),
    ("cm_CloseCurrentTab", 0, Cmd::CloseTab, J),
    ("cm_CloseAllTabs", 0, Cmd::CloseTabs, J),
    ("cm_CloseDuplicateTabs", 0, C(X::TabDo(5)), J),
    ("cm_DirTabsShowMenu", 0, C(X::TabDo(17)), J),
    ("cm_RenameTab", 0, C(X::TabDo(6)), J),
    ("cm_ToggleLockCurrentTab", 0, C(X::TabDo(7)), J),
    ("cm_ToggleLockDcaCurrentTab", 0, C(X::TabDo(8)), J),
    ("cm_SetTabOptionNormal", 0, C(X::TabDo(9)), J),
    ("cm_SetTabOptionPathLocked", 0, C(X::TabDo(10)), J),
    ("cm_SetTabOptionPathResets", 0, C(X::TabDo(11)), J),
    ("cm_SetAllTabsOptionNormal", 0, C(X::TabDo(12)), J),
    ("cm_SetAllTabsOptionPathLocked", 0, C(X::TabDo(13)), J),
    ("cm_SetAllTabsOptionPathResets", 0, C(X::TabDo(14)), J),
    ("cm_ExchangeWithTabs", 0, C(X::TabDo(15)), J),
    ("cm_GoToLockedDir", 0, C(X::TabDo(16)), J),
    // custom columns, view modes
    ("cm_LoadAllOnDemandFields", 0, C(X::Fields(0)), J),
    ("cm_LoadSelOnDemandFields", 0, C(X::Fields(1)), J),
    ("cm_ContentStopLoadFields", 0, C(X::Fields(2)), J),
    ("cm_LeftSwitchToThisCustomView", 0, C(X::View(102)), J),
    ("cm_RightSwitchToThisCustomView", 0, C(X::View(103)), J),
    ("cm_ToggleAutoViewModeSwitch", 0, C(X::VMode(101)), J),
];

/// Commands that take text after their name.
const PARAMS: &[(&str, u8)] = &[
    ("CD", J),
    ("OPENTABS", J),
    ("APPENDTABS", J),
    ("FTPOPEN", J),
    ("SYNCOPEN", J),
    ("LOADSEARCH", J),
    ("OPENBAR", J),
    ("MULTIRENAME", J),
    ("OPENCUSTOMVIEW", J),
    ("SELECTFILES", J),
    ("CM_WAIT", J),
    ("SAVETABS", J),
    ("SAVETABSL", J),
    ("SAVETABSR", J),
    ("SAVETABS2", J),
    ("SAVETABS2L", J),
    ("SAVETABS2R", J),
    ("OPENLANGUAGEFILE", J),
    ("OPENBAR1", J),
    ("OPENBAR2", J),
    ("SAVESELECTION", J),
    ("SAVEDETAILS", J),
    ("LOADSELECTION", J),
    ("LOADLIST", J),
    ("LOADLIST0", J),
    ("ZIPFROMLIST", J),
    ("OPENATTRIBUTES", J),
    ("OPENBARMENU", J),
];

pub const CONTEXT: &[(&str, &str, Cmd)] = &[
    ("Öffnen", "Open", Cmd::Open),
    ("Anzeigen", "View", Cmd::View),
    ("Bearbeiten", "Edit", Cmd::Edit),
    ("Kopieren...", "Copy...", Cmd::Copy),
    ("Umbenennen/Bewegen...", "Rename/Move...", Cmd::Move),
    ("Umbenennen", "Rename", Cmd::Rename),
    ("Löschen", "Delete", Cmd::Delete),
    ("Packen...", "Pack...", Cmd::Pack),
    ("Entpacken...", "Unpack...", Cmd::Unpack),
    ("Ausschneiden", "Cut", C(X::Clip(0))),
    ("In die Zwischenablage kopieren", "Copy to clipboard", C(X::Clip(1))),
    ("Einfügen", "Paste", C(X::Clip(2))),
    ("Verknüpfung erstellen", "Create shortcut", C(X::Shortcut)),
    ("Öffnen mit...", "Open with...", Cmd::OpenWith),
    ("Eigenschaften", "Properties", Cmd::Props),
];

/// `CONTEXT` for the files of a server.
pub const CONTEXT_FTP: &[(&str, &str, Cmd)] = &[
    ("Öffnen", "Open", Cmd::Open),
    ("Anzeigen", "View", Cmd::View),
    ("Bearbeiten", "Edit", Cmd::Edit),
    ("Kopieren...", "Copy...", Cmd::Copy),
    ("Download fortsetzen", "Resume download", C(X::FtpDo(2))),
    ("In die Download-Liste", "Add to download list", C(X::FtpDo(4))),
    ("Auf dem Server bewegen...", "Move on the server...", Cmd::Move),
    ("Umbenennen", "Rename", Cmd::Rename),
    ("Löschen", "Delete", Cmd::Delete),
    ("Rechte ändern...", "Change rights...", C(X::FtpDo(6))),
    ("Speicherbedarf", "Occupied space", Cmd::CalcSpace),
    ("Eigenschaften", "Properties", Cmd::Props),
];

pub const TAB_MENU: &[(&str, &str, Cmd)] = &[
    ("Neuer Tab", "New tab", Cmd::NewTab),
    ("Tab umbenennen", "Rename tab", C(X::TabDo(6))),
    ("Tab sperren", "Lock tab", C(X::TabDo(7))),
    ("Sperren, Verzeichniswechsel erlaubt", "Lock, folder changes allowed", C(X::TabDo(8))),
    ("Tab nach links", "Move tab left", C(X::TabDo(3))),
    ("Tab nach rechts", "Move tab right", C(X::TabDo(4))),
    ("Tab schließen", "Close tab", Cmd::CloseTab),
    ("Alle anderen Tabs schließen", "Close all other tabs", Cmd::CloseTabs),
    ("Doppelte Tabs schließen", "Close duplicate tabs", C(X::TabDo(5))),
    ("Liste aller Tabs", "List of all tabs", C(X::TabList)),
    ("Tabs laden...", "Load tabs...", C(X::Text("OPENTABS"))),
    ("Tabs speichern...", "Save tabs...", C(X::Text("SAVETABS"))),
];

fn row(name: String, side: u8, cmd: Cmd, state: u8) -> Row {
    Row { name, side, cmd, state }
}

/// The rows that a side with the prefix `pre` has for the list views and the tabs.
fn push_side_rows(v: &mut Vec<Row>, pre: &str, side: u8) {
    v.extend(FOUR.iter().map(|f| row(format!("cm_{pre}{}", f.0), side, f.1, f.2)));
    for n in 1..=10u8 {
        v.push(row(format!("cm_{pre}ActivateTab{n}"), side, C(X::TabN(n)), J));
        // the list has four columns: name, ending, size, date; with columns of the user's own, theirs
        v.push(row(format!("cm_{pre}SortByCol{n}"), side, C(X::SortCol(n)), J));
    }
    v.push(row(format!("cm_{pre}SortByCol99"), side, C(X::SortCol(99)), J));
    for n in 0..=9 {
        v.push(row(format!("cm_{pre}ViewMode{n}"), side, C(X::VMode(n)), J));
        if n > 0 {
            v.push(row(format!("cm_{pre}CustomView{n}"), side, C(X::View(n)), J));
        }
    }
}

pub fn table() -> &'static [Row] {
    static TABLE: OnceLock<Vec<Row>> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut v: Vec<Row> = BASE.iter().map(|r| row(r.0.into(), r.1, r.2, r.3)).collect();
        let three = [("Src", 0), ("Left", 1), ("Right", 2)];
        let four = [("Src", 0), ("Trg", 3), ("Left", 1), ("Right", 2)];
        for (pre, side) in three {
            v.extend(VIEWS.iter().map(|f| row(format!("cm_{pre}{}", f.0), side, f.1, f.2)));
        }
        for (pre, side) in four {
            push_side_rows(&mut v, pre, side);
        }
        for n in 1..=10 {
            v.push(row(format!("cm_UserMenu{n}"), 0, Cmd::Start(n - 1), J));
        }
        v
    })
}

/// The name a command for the active side goes by.
pub fn name_of(cmd: Cmd) -> Option<&'static str> {
    match cmd {
        C(X::Text(word)) => Some(word),
        _ => table().iter().find(|r| r.side == 0 && r.cmd == cmd).map(|r| r.name.as_str()),
    }
}

fn find(name: &str) -> Option<&'static Row> {
    table().iter().find(|r| r.name.eq_ignore_ascii_case(name))
}

/// The command for the active side that goes by this name.
pub fn cmd_of(name: &str) -> Option<Cmd> {
    find(name).filter(|r| r.side == 0).map(|r| r.cmd)
}

/// Is there a command of this name, for whichever side?
pub fn known(name: &str) -> bool {
    find(name).is_some()
}

/// Keys of the commands in this file: the side they are for and the command.
pub fn key(key: Key, m: egui::Modifiers) -> Option<(u8, Cmd)> {
    let (c, s, alt) = (m.ctrl || m.command, m.shift, m.alt);
    let x = match (key, c, s, alt) {
        (Key::F9 | Key::F10, false, false, false) => X::Focus(5),
        (Key::F3, false, true, true) => return Some((0, Cmd::ViewCur)),
        (Key::F5, false, true, true) => X::PackMove,
        (Key::F7, false, true, true) => X::SearchAlone,
        (Key::F8, false, false, true) | (Key::ArrowDown, true, false, false) => X::Line(6),
        (Key::F11, false, false, true) => return Some((1, Cmd::Cd)),
        (Key::F12, false, false, true) => return Some((2, Cmd::Cd)),
        (Key::F11, false, true, true) => X::Focus(6),
        (Key::F12, false, true, true) => X::Focus(7),
        (Key::ArrowDown, false, false, true) => X::Go(9),
        (Key::ArrowDown, false, true, true) => X::Go(10),
        (Key::F1, false, true, false) => X::Conf("spalten"),
        (Key::F5, false, true, false) => X::CopySame,
        (Key::F5, true, true, false) => X::Shortcut,
        (Key::F7, false, true, false) => X::MkDirOther,
        (Key::F10, false, true, false) => X::Context(1),
        (Key::Escape, false, true, false) => X::Win(0),
        (Key::Plus, true, true, false) => X::MarkAll(0, 3),
        (Key::Minus, true, true, false) => X::MarkAll(1, 1),
        (Key::Minus, false, false, true) => X::Like(0, false),
        (Key::ArrowLeft, true, false, false) => X::Go(11),
        (Key::ArrowRight, true, false, false) => X::Go(12),
        (Key::F8, true, true, false) => X::Sep(3),
        (Key::F9, true, false, false) => X::Print(0),
        (Key::F10, true, false, false) => X::Filter(0),
        (Key::F11, true, false, false) => X::Filter(1),
        (Key::F12, true, false, false) => X::Filter(3),
        (Key::Enter, false, true, false) => X::Keep,
        (Key::Enter, false, true, true) => X::CountAll,
        (Key::A, true, true, false) => X::TabList,
        (Key::B, true, true, false) => X::BranchSel,
        (Key::I, true, false, false) => X::Focus(3),
        (Key::M, true, true, false) => X::FtpDo(3),
        (Key::Q, true, true, false) => X::SepQuick,
        (Key::S, true, false, false) => X::Filter(5),
        (Key::S, true, true, false) => X::Filter(6),
        (Key::T, true, true, false) => X::TabDo(0),
        (Key::U, true, true, false) => X::TabDo(15),
        (Key::ArrowUp, true, false, false) => X::Go(13),
        (Key::ArrowUp, true, true, false) => X::Go(14),
        _ => return None,
    };
    Some((0, C(x)))
}

/// Commands that need no local folder under the panel.
pub fn remote_ok(c: Cmd) -> bool {
    let Cmd::X(x) = c else { return false };
    matches!(
        x,
        X::Side(_)
            | X::MarkAll(..)
            | X::MarkAsk(..)
            | X::MarkAskExt(_)
            | X::Like(..)
            | X::CurSel(_)
            | X::Go(0..=10)
            | X::Drive(_)
            | X::DriveIdx(_)
            | X::Place(5)
            | X::Vis(_)
            | X::Conf(_)
            | X::ColsEdit
            | X::Filter(_)
            | X::Line(0..=2 | 6)
            | X::Focus(_)
            | X::Win(_)
            | X::Zoom(_)
            | X::Split(_)
            | X::Sep(_)
            | X::WatchOff
            | X::Find(_)
            | X::FtpDo(_)
            | X::Help
            | X::HelpCmds
            | X::Text(_)
            | X::Browser
            | X::QuickOff
            | X::SepQuick
            | X::ArcEnc
            | X::ConfFile
            | X::SaveAll
            | X::Dark(_)
            | X::SortMore(_)
            | X::Widen(..)
            | X::Note(_)
            | X::Update(_)
            | X::Import
            | X::TabN(_)
            | X::TabList
    )
}

pub fn fits(what: u8, is_dir: bool, cfg: bool) -> bool {
    match what {
        0 => !is_dir || cfg,
        1 => !is_dir,
        2 => is_dir,
        _ => true,
    }
}

pub fn with_sep(mut s: String) -> String {
    if !s.ends_with(['/', '\\']) {
        s.push(if s.starts_with("ftp://") || s.starts_with("ftps://") { '/' } else { std::path::MAIN_SEPARATOR });
    }
    s
}

/// A name for the command line: in quotes unless every character is plain, so that "&" or ";" in it start nothing.
fn quoted(s: String) -> String {
    if s.contains(|c: char| !c.is_alphanumeric() && !"._-:/\\~".contains(c)) {
        format!("\"{s}\"")
    } else {
        s
    }
}

/// Splits at blanks; text in quotes stays together.
pub fn split_args(s: &str) -> Vec<String> {
    let (mut out, mut cur, mut quote) = (Vec::new(), String::new(), false);
    for ch in s.chars() {
        match ch {
            '"' => quote = !quote,
            c if c.is_whitespace() && !quote => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn note_text(kind: u8, de: bool) -> &'static str {
    match kind {
        0 => tr(
            de,
            "Zusatzmodule (Plugins) anderer Programme lassen sich hier nicht laden.",
            "Plugins of other programs cannot be loaded here.",
        ),
        1 => tr(
            de,
            "Die Verbindung über ein paralleles Kabel gibt es hier nicht.",
            "There is no link over a parallel cable here.",
        ),
        2 => tr(de, "Dieses Programm braucht keine Registrierung.", "This program needs no registration."),
        4 => tr(
            de,
            "Diese Umschaltung hat auf diesem System keine Wirkung.",
            "This switch has no effect on this system.",
        ),
        _ => tr(
            de,
            "Knopfleisten-Dateien anderer Programme lassen sich hier nicht laden.",
            "Toolbar files of other programs cannot be loaded here.",
        ),
    }
}

/// What the commands on the active side need to know: the sides, the language, whether the folder
/// is local, its path and the question for file types.
struct Here {
    a: usize,
    o: usize,
    de: bool,
    local: bool,
    dir: PathBuf,
    ask_pat: &'static str,
}

/// Minimizes (0), maximizes (1) or restores (2) the window.
fn win_cmd(ctx: &egui::Context, k: u8) {
    if k == 2 {
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
    }
    ctx.send_viewport_cmd(match k {
        0 => egui::ViewportCommand::Minimized(true),
        k => egui::ViewportCommand::Maximized(k == 1),
    });
}

/// The top folders of the differing files per side: a file is marked where it is newer or the only one.
/// Of equal age and unequal size it is both. `how`: 0 so, 1 only those the other side does not have, 2 those and the
/// ones of another size.
fn differing_tops(rows: Vec<tools::SyncRow>, how: u8) -> [HashSet<String>; 2] {
    let mut sets: [HashSet<String>; 2] = Default::default();
    for row in rows {
        // in a subfolder, its top folder
        let top = row.rel.split(['/', '\\']).next().unwrap_or_default().to_string();
        let (l, r) = match (row.l, row.r) {
            (Some(x), Some(y)) if how == 0 && x.1 != y.1 => (x.1 > y.1, x.1 < y.1),
            (Some(x), Some(y)) => (how != 1 && x.0 != y.0, how != 1 && x.0 != y.0),
            (l, r) => (l.is_some(), r.is_some()),
        };
        for (set, _) in sets.iter_mut().zip([l, r]).filter(|s| s.1) {
            set.insert(top.clone());
        }
    }
    sets
}

/// A command with text after its name: the upper-case name, the letters behind it, the text, the file the text names,
/// the folder and side it runs on, and the language.
struct TextCmd<'a> {
    up: &'a str,
    mods: &'a str,
    arg: &'a str,
    file: &'a Path,
    dir: &'a Path,
    a: usize,
    de: bool,
}

/// Letters a command with text takes right behind its name: L R T the side, S either the source or Shift, B both,
/// D folders, U unmark, A W the letters of the file, H a header row.
const MODS: &[(&str, &str)] = &[
    ("SELECTFILES", "DBULRTS"),
    ("OPENTABS", "LR"),
    ("APPENDTABS", "LR"),
    ("OPENCUSTOMVIEW", "LRSTB"),
    ("SAVESELECTION", "AW"),
    ("SAVEDETAILS", "AWH"),
];

/// The command with text that `up` names, and the letters behind it.
fn text_word(up: &str) -> Option<(&'static str, &str)> {
    let whole = PARAMS.iter().find(|p| p.0 == up).map(|p| (p.0, ""));
    whole.or_else(|| {
        MODS.iter().find_map(|(base, letters)| {
            let rest = up.strip_prefix(base)?;
            rest.chars().all(|c| letters.contains(c)).then_some((*base, rest))
        })
    })
}

/// A line that begins with a command of this program.
fn ours(line: &str) -> bool {
    let word = line.split_whitespace().next().unwrap_or("").to_ascii_uppercase();
    word.starts_with("CM_") || word.starts_with("EM_") || text_word(&word).is_some()
}

/// A list file as text: UTF-16 with its mark, UTF-8, or the letters of the system.
pub fn list_text(b: &[u8]) -> String {
    if b.starts_with(&[0xFF, 0xFE]) || b.starts_with(&[0xFE, 0xFF]) {
        return find::utf16(b);
    }
    let b = b.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(b);
    match std::str::from_utf8(b) {
        Ok(s) => s.to_string(),
        Err(_) => sys::decode(0, b).unwrap_or_else(|| String::from_utf8_lossy(b).into_owned()),
    }
}

/// The text of a list in the letters asked for: 0 UTF-8, 1 the system's, 2 UTF-16.
fn list_bytes(s: &str, enc: u8) -> Vec<u8> {
    match enc {
        1 => sys::ansi(s),
        2 => sys::utf16(s),
        _ => s.as_bytes().to_vec(),
    }
}

/// The files and folders a list names, one a line; the last part of a line may have wildcards.
fn list_paths(b: &[u8], dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for l in list_text(b).lines().map(|l| l.trim().trim_matches('"')).filter(|l| !l.is_empty()) {
        let p = dir.at(l);
        let mask = p.file_name().map(|n| n.text()).filter(|n| n.contains(['*', '?']));
        match (mask, p.parent()) {
            (Some(mask), Some(from)) => {
                let found = fs::read_dir(from).into_iter().flatten().flatten();
                out.extend(found.filter(|e| mech::wild_one(&mask, &e.file_name().to_string_lossy())).map(|e| e.path()));
            }
            _ if p.exists() => out.push(p),
            _ => {}
        }
    }
    out
}

/// Puts `bytes` in the place of a file in one step: a break in between leaves the old one.
pub fn replace_file(file: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut part = file.as_os_str().to_owned();
    part.push(".part");
    fs::write(&part, bytes)?;
    fs::rename(&part, file)
}

/// The tabs of both sides, each with the tab to open.
type SideTabs = [(Vec<Panel>, usize); 2];

/// Sets the lock of a tab (1 or 2, 0 frees it) and remembers its folder as the locked one.
fn lock_panel(p: &mut Panel, l: u8) {
    p.x.lock = l;
    p.x.base = p.dir.clone();
}

/// The sizes of the folders `dirs` in `dir`, counted one after the other; a stop leaves the rest out.
fn count_dirs(
    dirs: Vec<String>,
    dir: &Path,
    stop: &tools::Stop,
    note: &std::sync::Mutex<String>,
) -> Vec<(String, u64)> {
    let mut sizes = Vec::new();
    for n in dirs.into_iter().take_while(|_| !stop.load(Relaxed)) {
        if let Ok(mut t) = note.lock() {
            t.clone_from(&n);
        }
        // half a folder is no size
        if let Some(c) = fsops::count_until(&dir.at(&n), stop) {
            sizes.push((n, c.2));
        }
    }
    sizes
}

/// Puts the counted sizes into panel `a`, as long as it still shows the folder `dir`.
fn apply_sizes(app: &mut App, a: usize, dir: &Path, sizes: Vec<(String, u64)>) {
    let p = &mut app.panels[a];
    if p.dir.as_path() != dir {
        return;
    }
    let sizes: HashMap<String, u64> = sizes.into_iter().collect();
    for e in &mut p.entries {
        if let Some(s) = sizes.get(&e.name) {
            (e.size, e.sized) = (*s, true);
        }
    }
}

/// Whether an item to pack is not in the archive `zip` yet, or (`newer`) only older than the one on the disk.
fn newcomer<'a>(zip: &'a Path, dir: &'a Path, newer: bool) -> impl FnMut(&(PathBuf, String, bool)) -> bool + 'a {
    let mut dirs: HashMap<String, Vec<Entry>> = HashMap::new();
    move |(path, name, is_dir)| {
        let (pre, leaf) = name.rfind('/').map_or(("", name.as_str()), |i| name.split_at(i + 1));
        let there = dirs.entry(pre.into()).or_insert_with(|| fsops::list_zip(zip, pre).unwrap_or_default());
        let old = there.iter().find(|e| e.name.eq_ignore_ascii_case(leaf));
        let time = |p: &Path| fsops::list_paths(dir, &[p.text()]).first().map_or(0, |e| e.mtime);
        *is_dir || old.is_none_or(|o| newer && o.mtime < time(path))
    }
}

impl App {
    /// Counts the folder that was just marked. A small one is done at once, for a big one the wait window comes.
    pub fn count_one(&mut self, name: &str) {
        let (a, dir, n) = (self.active, self.panels[self.active].dir.clone(), name.to_string());
        let (tx, rx) = std::sync::mpsc::channel();
        let halt = tools::Stop::default();
        let (path, stop) = (dir.at(name), halt.clone());
        std::thread::spawn(move || {
            let _ = tx.send(fsops::count_until(&path, &stop));
        });
        if let Ok(c) = rx.recv_timeout(Duration::from_millis(60)) {
            return apply_sizes(self, a, &dir, c.map(|c| (n, c.2)).into_iter().collect());
        }
        self.spawn_reading(tr(self.de, "Speicherbedarf", "Occupied space"), move |stop, note| {
            crate::work::say(note, &n);
            let count = loop {
                match rx.recv_timeout(Duration::from_millis(50)) {
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => halt.store(stop.load(Relaxed), Relaxed),
                    got => break got.ok().flatten(),
                }
            };
            let sizes = count.map(|c| (n, c.2)).into_iter().collect();
            Out::Then(Box::new(move |app: &mut App| apply_sizes(app, a, &dir, sizes)))
        });
    }

    /// Queues a command for a side: 0 the active one, 1 left, 2 right, 3 the other one.
    pub fn fire(&mut self, side: u8, cmd: Cmd) {
        let to = match side {
            1 => 0,
            2 => 1,
            3 => 1 - self.active,
            _ => self.active,
        };
        if to == self.active {
            return self.todo.push(cmd);
        }
        self.todo.push(C(X::Side(side)));
        self.todo.push(cmd);
        // a command that asks first keeps the side: its answer belongs there
        // the quick view shows in the other window: the named side stays the one worked in
        if !matches!(cmd, Cmd::Cd | Cmd::Quick | Cmd::X(X::Filter(3 | 5))) {
            self.todo.push(C(X::Side(0)));
        }
    }

    /// The local file under the cursor.
    pub fn file_at(&self) -> Option<PathBuf> {
        let p = &self.panels[self.active];
        if p.remote.is_some() || p.zip.is_some() {
            return None;
        }
        p.cur().filter(|e| e.name != "..").map(|e| p.dir.at(&e.name))
    }

    /// The marked names as text rows: 0 plain, 1 with path, 2 with network path; `cols` as in `X::Names`; with a header.
    fn rows_text(&self, path: u8, cols: u8, header: bool) -> String {
        let p = &self.panels[self.active];
        let base = match path {
            0 => String::new(),
            1 => with_sep(p.shown()),
            _ => with_sep(sys::net_name(&p.dir)),
        };
        let line = |cells: [&str; 4]| {
            let on = cells.iter().enumerate().filter(|c| cols >> c.0 & 1 == 1).map(|c| *c.1);
            on.collect::<Vec<_>>().join("\t")
        };
        let mut out = Vec::new();
        if header {
            let (de, en) = (["Name", "Größe", "Datum", "Attribute"], ["Name", "Size", "Date", "Attributes"]);
            out.push(line(if self.de { de } else { en }));
        }
        let rows: HashMap<&str, &Entry> = p.entries.iter().map(|e| (e.name.as_str(), e)).collect();
        for n in p.targets() {
            let row = rows.get(n.as_str());
            let size = row.map_or(String::new(), |e| e.size.to_string());
            let (date, attr) = row.map_or(("", ""), |e| (&e.date, &e.attr));
            out.push(line([&format!("{base}{n}"), &size, date, attr]));
        }
        out.join("\r\n")
    }

    fn mark_what(&mut self, pat: &str, on: bool, what: u8) {
        let cfg = self.opts.num_dirs;
        for e in self.panels[self.active].entries.iter_mut().filter(|e| e.name != "..") {
            if fits(what, e.is_dir, cfg) && mech::wild(pat, &e.name) {
                e.selected = on;
            }
        }
    }

    pub fn choose(&mut self, title: &str, options: Vec<String>, then: impl FnOnce(&mut App, usize) + 'static) {
        if options.is_empty() {
            return;
        }
        self.dlg = Dlg::Choice { title: title.into(), options, then: Some(Box::new(then)) };
    }

    pub fn choose_cmd(&mut self, title: &str, items: &'static [(&'static str, &'static str, Cmd)]) {
        let de = self.de;
        let options = items.iter().map(|i| tr(de, i.0, i.1).to_string()).collect();
        self.choose(title, options, move |app, n| app.todo.push(items[n].2));
    }

    /// A further tab on side `i`, next to the open one or at the end.
    pub fn tab_add(&mut self, i: usize, mut p: Panel, front: bool) {
        if self.tabs[i].is_empty() {
            // the open tab's slot is only a stand-in
            self.tabs[i].push(Panel::default());
            self.tab[i] = 0;
        }
        p.x.lock = 0;
        p.x.title.clear();
        let t = if self.opts.tab_next { self.tab[i] + 1 } else { self.tabs[i].len() };
        self.tabs[i].insert(t, p);
        if front {
            self.tab_switch(i, t);
        } else {
            self.save_conf();
        }
    }

    /// A copy of side `from`'s panel that shows `dir`, for a new tab.
    pub fn tab_for(&self, from: usize, dir: PathBuf) -> Panel {
        let mut p = self.panels[from].clone();
        p.hist = vec![dir.clone()];
        p.hist_pos = 0;
        if p.dir != dir {
            // rows of another folder: they would stay while one on the network does not answer
            p.entries = Default::default();
            (p.cursor, p.top) = (0, 0);
        }
        p.dir = dir;
        (p.zip, p.remote, p.tree, p.branch) = (None, None, None, false);
        p.x = PanelX::default();
        p
    }

    /// A locked tab keeps its folder: going elsewhere opens a new tab first.
    pub fn goto_hook(&mut self, i: usize, dir: &Path) {
        if self.panels[i].x.lock == 1 && !self.x.plain_move && self.panels[i].dir != dir {
            let copy = self.panels[i].clone();
            self.tab_add(i, copy, true);
        }
    }

    /// Side `i` has changed its folder.
    pub fn went(&mut self, i: usize, old: &Path) {
        let new = self.panels[i].dir.clone();
        if new == old {
            return;
        }
        let px = &mut self.panels[i].x;
        px.quick.clear();
        px.only = None;
        px.branch_of.clear();
        px.feed.clear();
        self.often_went(i);
        self.mode_auto(i);
        if !self.x.sync_cd || self.x.plain_move {
            return;
        }
        // the other panel follows into the folder of the same name, or up
        let o = 1 - i;
        let od = self.panels[o].dir.clone();
        let to = if new.parent() == Some(old) {
            new.file_name().map(|n| od.join(n))
        } else if old.parent() == Some(new.as_path()) {
            od.parent().map(Path::to_path_buf)
        } else {
            None
        };
        match to {
            Some(t) => self.follow(o, t),
            None => self.x.sync_cd = false,
        }
    }

    /// Panel `o` goes along with the other one. Without such a folder there they no longer move together.
    fn follow(&mut self, o: usize, to: PathBuf) {
        let again = to.clone();
        if self.waits_for(&to, move |app| app.follow(o, again)) {
            return;
        }
        if to.is_dir() {
            self.plain_goto(o, to);
        } else {
            self.x.sync_cd = false;
        }
    }

    /// Goes to `dir` without a new tab for a locked one, and without taking the other panel along.
    fn plain_goto(&mut self, i: usize, dir: PathBuf) {
        let again = dir.clone();
        if self.waits_for(&dir, move |app| app.plain_goto(i, again)) {
            return;
        }
        self.x.plain_move = true;
        self.goto(i, dir, None, None);
        self.x.plain_move = false;
    }

    /// The foreground job is done: what waits for it runs, or the next packing run starts.
    /// A failure drops the runs that wait.
    pub fn job_after(&mut self, ok: bool, whole: bool) {
        match self.x.then.take() {
            Some(f) => f(self, whole),
            None if ok => self.pack_next(),
            None => self.x.packq.clear(),
        }
    }

    /// Pasted text: a list of names to mark, when that was asked for.
    pub fn paste_text(&mut self, s: &str) -> bool {
        if std::mem::take(&mut self.x.paste_sel) {
            // the list may come from another system: both separators end a folder here
            let names: HashSet<&str> = s.lines().filter_map(|l| l.trim().rsplit(['/', '\\']).next()).collect();
            for e in &mut self.panels[self.active].entries {
                if names.contains(e.name.as_str()) {
                    e.selected = true;
                }
            }
            return true;
        }
        false
    }

    pub fn x_checked(&self, x: X) -> bool {
        let px = &self.panels[self.active].x;
        match x {
            X::Vis(k) => self.set.on(k),
            X::SyncCd => self.x.sync_cd,
            X::WatchOff => !self.x.watch_off,
            X::FtpDo(0) => self.set.free("ftp_hidden") == "1",
            X::Sep(n @ 0..=2) => self.sep() == n,
            X::Sep(3) => self.sep() > 0,
            X::Sep(4) => self.sep() == 1,
            X::Sep(5) => self.sep() == 2,
            X::Filter(0) => px.filter.is_empty() && !px.execs,
            X::Filter(1) => px.execs,
            X::Filter(2 | 3) => !px.filter.is_empty(),
            X::Filter(4) => px.only.is_some(),
            X::Dark(0) => self.set.on("farben.dunkel"),
            X::TabDo(9) => px.lock == 0,
            X::TabDo(7 | 10) => px.lock == 1,
            X::TabDo(8 | 11) => px.lock == 2,
            X::VMode(101) => self.set.on("automodus.bei_verzeichniswechsel_autom"),
            X::VMode(n) => px.vmode == n as usize,
            X::SepQuick => self.x.sepq,
            X::BranchSel => self.panels[self.active].branch && !px.branch_of.is_empty(),
            X::View(n @ 1..=9) => self.panels[self.active].mode == 4 && px.cols + 1 == n as usize,
            _ => false,
        }
    }

    /// The tabs of side `first`, with `both` those of the other side too, as the text of a tab file. The options are
    /// written the way other programs read them, with the lock in the sixth place.
    pub fn tabs_text(&self, first: usize, both: bool) -> String {
        let mut s = String::new();
        for (sec, i) in [("activetabs", first), ("inactivetabs", 1 - first)].into_iter().take(1 + both as usize) {
            s += &format!("[{sec}]\r\n");
            for k in 0..self.tabs[i].len().max(1) {
                let p = self.tab_panel(i, k);
                let far = p.far().unwrap_or_else(|| with_sep(p.dir.text()));
                s += &format!("{k}_path={far}\r\n");
                if !p.x.title.is_empty() {
                    s += &format!("{k}_caption={}\r\n", p.x.title.replace(['\r', '\n'], " "));
                }
                if !p.x.filter.is_empty() {
                    s += &format!("{k}_filter={}\r\n", p.x.filter);
                }
                s += &format!("{k}_options=1|0|0|0|0|{}|0\r\n", p.x.lock);
            }
            s += &format!("activetab={}\r\n", self.tab[i]);
        }
        s
    }

    /// Tabs from a file, of this program or another one: they replace the open ones or are added. The tabs of the
    /// active side go to side `a`.
    pub fn tabs_open(&mut self, file: &Path, a: usize, append: bool) -> io::Result<()> {
        let short = !file.exists() && file.extension().is_none();
        let file = &if short { file.with_extension("tab") } else { file.into() };
        let text = list_text(&fsops::read_head(file, None, 1 << 20)?);
        let got = self.read_tab_file(&text, a);
        if got.iter().all(|g| g.0.is_empty()) {
            return Err(io::Error::other(format!(
                "{}: {}",
                file.display(),
                tr(self.de, "keine Tabs mit vorhandenen Verzeichnissen darin", "no tabs with folders that exist in it")
            )));
        }
        for (i, (new, open)) in got.into_iter().enumerate() {
            if !new.is_empty() {
                self.adopt_tabs(i, new, open, append);
            }
        }
        self.reload();
        self.save_conf();
        self.open_far(a);
        Ok(())
    }

    /// The tabs of both sides as a tab file names them; the sections say which side is the active one.
    fn read_tab_file(&self, text: &str, a: usize) -> SideTabs {
        let mut side = a;
        let mut got: SideTabs = Default::default();
        for line in text.lines().map(str::trim) {
            match line {
                "[activetabs]" => side = a,
                "[inactivetabs]" => side = 1 - a,
                _ => {
                    let Some((k, v)) = line.split_once('=') else { continue };
                    self.tab_key(&mut got, side, k, v);
                }
            }
        }
        got
    }

    /// One `key=value` line of a tab file, for the tabs of `side`.
    fn tab_key(&self, got: &mut SideTabs, side: usize, k: &str, v: &str) {
        if k == "activetab" {
            got[side].1 = v.parse().unwrap_or(0);
        } else if k.ends_with("_path") {
            // only folders that exist, and no endless list
            let room = got[side].0.len() < 100;
            if address::is_address(v) && room {
                let mut p = self.tab_for(side, self.panels[side].dir.clone());
                p.x.far = Some(ftpget::clean(v));
                got[side].0.push(p);
            } else if fsops::worth_a_try(Path::new(v)) && room {
                let p = self.tab_for(side, v.into());
                got[side].0.push(p);
            }
        } else if let Some(p) = got[side].0.last_mut() {
            // the lock stands alone, or as the sixth of the options
            let lock = |n| v.split('|').nth(n).and_then(|l| l.trim().parse::<u8>().ok()).unwrap_or(0).min(2);
            match k.rsplit('_').next() {
                Some("caption") => p.x.title = v.chars().take(100).collect(),
                Some("filter") => p.x.filter = v.into(),
                Some("locked") => lock_panel(p, lock(0)),
                Some("options") => lock_panel(p, lock(5)),
                _ => {}
            }
        }
    }

    /// Puts the tabs read from a file on side `i`: added to its tabs, or replacing them.
    fn adopt_tabs(&mut self, i: usize, new: Vec<Panel>, open: usize, append: bool) {
        if append {
            if self.tabs[i].is_empty() {
                self.tabs[i].push(Panel::default());
                self.tab[i] = 0;
            }
            self.tabs[i].extend(new);
        } else {
            let t = open.min(new.len() - 1);
            self.tabs[i] = new;
            self.tab[i] = t;
            // the open tab lives in `panels`, its slot is a stand-in
            std::mem::swap(&mut self.panels[i], &mut self.tabs[i][t]);
            if self.tabs[i].len() == 1 {
                self.tabs[i].clear();
                self.tab[i] = 0;
            }
        }
    }

    /// A command by its name, or one of the commands with text after the name. False: not one of ours.
    /// "cm_A,cm_B" queues the commands one after the other.
    pub fn command(&mut self, line: &str) -> bool {
        let line = line.trim();
        if let Some(parts) = params::chain(line, ours) {
            self.chain_add(parts);
            return true;
        }
        let (word, arg) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        let arg = arg.trim();
        let up = word.to_ascii_uppercase();
        if up.starts_with("CM_") && up != "CM_WAIT" {
            self.cm_command(word, arg);
            return true;
        }
        if up.starts_with("EM_") {
            if !self.own_command(word, arg) {
                self.cm_command(word, arg);
            }
            return true;
        }
        let Some((base, mods)) = text_word(&up).filter(|w| w.0 != "CD") else {
            return false;
        };
        let alone = matches!(
            base,
            "CM_WAIT" | "FTPOPEN" | "SYNCOPEN" | "LOADSEARCH" | "MULTIRENAME" | "OPENATTRIBUTES" | "OPENLANGUAGEFILE"
        );
        if !alone && arg.is_empty() {
            self.ask_text(word);
            return true;
        }
        let de = self.de;
        let a = match mods.chars().find(|c| "LRT".contains(*c)) {
            Some('L') => 0,
            Some('R') => 1,
            Some(_) => 1 - self.active,
            None => self.active,
        };
        let dir = self.panels[self.active].dir.clone();
        let file = dir.at(arg.trim_matches('"'));
        let t = TextCmd { up: base, mods, arg, file: &file, dir: &dir, a, de };
        match self.text_cmd(&t) {
            Ok(()) => self.after_text_cmd(),
            Err(e) => self.error(e),
        }
        true
    }

    /// Asks for the text a command needs; the answer runs it.
    fn ask_text(&mut self, word: &str) {
        self.x.ask_word = word.to_string();
        let label = match text_word(&word.to_ascii_uppercase()).map_or("", |w| w.0) {
            "SELECTFILES" => tr(self.de, "Dateityp auswählen:", "Choose file type:"),
            "OPENCUSTOMVIEW" => tr(self.de, "Titel oder Nummer der Spalten:", "Title or number of the columns:"),
            "ZIPFROMLIST" => tr(self.de, "Archivname und Listendatei:", "Archive name and list file:"),
            _ => tr(self.de, "Dateiname:", "File name:"),
        };
        self.input(Ask::X(Q::Text), &word.to_ascii_uppercase(), label.into(), String::new());
    }

    /// A `CM_` command by its name: it runs, or the error says there is no such command.
    fn cm_command(&mut self, word: &str, arg: &str) {
        match find(word) {
            Some(r) if !arg.is_empty() && self.cm_param(r, arg) => {}
            Some(r) => self.fire(r.side, r.cmd),
            None => {
                let text = tr(self.de, "Diesen Befehl gibt es nicht.", "There is no such command.");
                self.error(format!("{word}\n{text}"))
            }
        }
    }

    /// The commands with text after their name, by their upper-case name.
    fn text_cmd(&mut self, t: &TextCmd) -> io::Result<()> {
        let has = |c: char| t.mods.contains(c);
        match t.up {
            "SELECTFILES" => {
                self.select_files(t);
                Ok(())
            }
            "SAVESELECTION" | "SAVEDETAILS" => {
                let cols = if t.up == "SAVEDETAILS" { DETAILS } else { 1 };
                let body = self.rows_text(0, cols, has('H')) + "\r\n";
                let enc = if has('A') { 1 } else { 2 * u8::from(has('W')) };
                self.write_asked(t.file, list_bytes(&body, enc));
                Ok(())
            }
            "LOADSELECTION" => {
                self.input_more(Ask::SelFromFile, t.arg.trim_matches('"'));
                Ok(())
            }
            "CM_WAIT" => {
                self.chain_wait(t.arg);
                Ok(())
            }
            "ZIPFROMLIST" => self.zip_from_list(t),
            "OPENTABS" | "APPENDTABS" => self.tabs_open(t.file, t.a, t.up == "APPENDTABS"),
            // no file named: the language the program was written in
            "OPENLANGUAGEFILE" => {
                let low = t.arg.to_lowercase();
                self.de = low.contains("deu") || low.contains("ger");
                crate::update::set_german(self.de);
                self.save_conf();
                Ok(())
            }
            "FTPOPEN" => {
                self.ftp_open_named(t.arg);
                Ok(())
            }
            "SYNCOPEN" => {
                self.x.arg = Some(t.arg.into());
                self.todo.push(Cmd::Sync);
                Ok(())
            }
            "LOADSEARCH" => {
                if self.panels[self.active].remote.is_some() || !self.in_zip() {
                    let f = find::Find::load(self, t.arg);
                    self.tool(f);
                }
                Ok(())
            }
            "MULTIRENAME" | "OPENATTRIBUTES" => {
                self.x.arg = Some(t.arg.into());
                self.todo.push(if t.up == "MULTIRENAME" { Cmd::MultiRename } else { Cmd::Attr });
                Ok(())
            }
            // the set of columns by its title or its number
            "OPENCUSTOMVIEW" => {
                self.open_custom_view(t);
                Ok(())
            }
            // one file or folder a line; the panel lists them
            // with the 0 a list that is missing or names nothing is passed over in silence
            "LOADLIST" | "LOADLIST0" => self.load_list(t),
            "OPENBAR" | "OPENBAR1" => self.bar_open(0, t.arg),
            "OPENBAR2" => self.bar_open(1, t.arg),
            "OPENBARMENU" => self.bar_menu(t.arg),
            // what is left: SAVETABS, with 2 for both sides, with L or R for one side first
            _ => {
                self.save_tabs(t);
                Ok(())
            }
        }
    }

    /// SELECTFILES: marks, or with U unmarks, the files, folders or both that match.
    fn select_files(&mut self, t: &TextCmd) {
        let has = |c: char| t.mods.contains(c);
        let shift = has('S') && self.x.mods.shift;
        let what = match (has('B') || shift, has('D')) {
            (true, _) => 3,
            (_, true) => 2,
            _ => 1,
        };
        self.on_side(t.a, |app| app.mark_of(t.arg, !has('U'), what));
    }

    /// OPENCUSTOMVIEW: the set of columns named, for one side or with B for both.
    fn open_custom_view(&mut self, t: &TextCmd) {
        let sides = if t.mods.contains('B') { vec![0, 1] } else { vec![t.a] };
        for a in sides {
            let sets = &self.panels[a].list.views.sets;
            let k = sets
                .iter()
                .position(|s| s.0.eq_ignore_ascii_case(t.arg))
                .or_else(|| t.arg.parse::<usize>().ok().map(|n| n.wrapping_sub(1)));
            self.cols_set(a, k.unwrap_or(usize::MAX));
        }
    }

    /// SAVETABS: the tabs of the panels, written to a file.
    fn save_tabs(&mut self, t: &TextCmd) {
        let first = match t.up.as_bytes()[t.up.len() - 1] {
            b'L' => 0,
            b'R' => 1,
            _ => t.a,
        };
        let text = self.tabs_text(first, t.up.contains('2'));
        let bytes = if text.is_ascii() { text.into_bytes() } else { sys::utf16(&text) };
        // the ending is what the start of the program knows such a file by
        let named = t.file.extension().is_some();
        self.write_asked(&if named { t.file.into() } else { t.file.with_extension("tab") }, bytes);
    }

    /// Writes a list for the user; a file that is there is only replaced after a question.
    pub fn write_asked(&mut self, file: &Path, bytes: Vec<u8>) {
        if !file.exists() {
            return match fs::write(file, bytes) {
                Ok(()) => self.reload_keep(),
                Err(e) => self.error(e),
            };
        }
        let file = file.to_path_buf();
        let ask = tr(self.de, "Die Datei gibt es schon. Ersetzen?", "The file exists already. Replace it?");
        self.dlg = Dlg::Confirm {
            title: tr(self.de, "Speichern", "Save").into(),
            text: format!("{}\n{ask}", file.display()),
            yes: Some(Box::new(move |app: &mut App| match replace_file(&file, &bytes) {
                Ok(()) => app.reload_keep(),
                Err(e) => app.error(e),
            })),
        };
    }

    /// ZIPFROMLIST: options, the archive and the list file of its files; the packing starts as a job.
    /// `-m` moves, `-o` replaces what the archive has already, `-os` leaves it, `-on` replaces only what is older,
    /// `-0` to `-9` the rate, `-c1`password locks it.
    fn zip_from_list(&mut self, t: &TextCmd) -> io::Result<()> {
        let fail = |de, en| Err(io::Error::other(tr(t.de, de, en)));
        let words = split_args(t.arg);
        let (opts, names): (Vec<&String>, Vec<&String>) = words.iter().partition(|w| w.starts_with('-'));
        let [zip, list] = names[..] else {
            return fail("Erwartet: Archivname und Listendatei.", "Expected: archive name and list file.");
        };
        let zip = t.dir.at(zip);
        let mut opt = fsops::ZipOpt::default();
        let (mut mv, mut over) = (false, None);
        for o in opts {
            match o.as_bytes() {
                b"-m" => mv = true,
                b"-o" | b"-os" | b"-on" => over = o.chars().nth(2).or(Some('o')),
                [b'-', n @ b'0'..=b'9'] => opt.level = Some(i64::from(n - b'0')),
                [b'-', b'c', b'0'..=b'3', _, ..] => opt.pass = o[3..].to_string(),
                _ => {
                    return fail(
                        "Diese Option gibt es nicht oder das Passwort fehlt.",
                        "There is no such option, or the password is missing.",
                    )
                }
            }
        }
        let srcs = list_paths(&fs::read(t.dir.at(list))?, t.dir);
        let mut items = pack::items(&srcs, true, true, false, false)?;
        let all = items.len();
        match (zip.exists(), over) {
            (true, None) => {
                return fail(
                    "Das Archiv gibt es schon. -o fügt hinzu und ersetzt.",
                    "The archive exists already. -o adds and replaces.",
                )
            }
            (true, Some(how @ ('s' | 'n'))) => items.retain(newcomer(&zip, t.dir, how == 'n')),
            _ => {}
        }
        if items.is_empty() {
            return fail("Die Liste nennt keine Datei zum Packen.", "The list names no file to pack.");
        }
        // what stayed out of the archive stays on the disk too
        let gone = match (mv, items.len() == all) {
            (false, _) => vec![],
            (_, true) => srcs,
            _ => items.iter().filter(|i| !i.2).map(|i| i.0.clone()).collect(),
        };
        let (conf, trash) = (self.pack_conf(), self.opts.trash);
        self.spawn(tr(t.de, "Packen", "Pack"), move |stop, note| {
            let c = arcedit::Change { add: items, clash: arcedit::Clash::Replace, ..Default::default() };
            match arcedit::change((&zip, pack::Kind::Zip), &conf, &c, &opt, stop, note) {
                Err(e) if e.kind() != io::ErrorKind::Interrupted => Out::Err(e.to_string()),
                res => Out::Then(Box::new(move |app: &mut App| {
                    app.reload();
                    if res.is_ok() && !gone.is_empty() {
                        app.job = Some(Job::delete(tr(app.de, "Löschen", "Delete"), gone, trash));
                    }
                })),
            }
        });
        Ok(())
    }

    /// FTPOPEN: a saved connection by its name, "|" and the folder on the server behind it.
    pub fn ftp_open_named(&mut self, arg: &str) {
        let (name, sub) = arg.split_once('|').unwrap_or((arg, ""));
        let sub = sub.trim().trim_start_matches('*');
        match self.ftps.iter().find(|e| !e.dir && e.name.eq_ignore_ascii_case(name.trim())).cloned() {
            // the connection is open already: only the folder changes
            Some(mut e) => {
                let open = self.link_to(&e.endpoint()).filter(|_| !sub.is_empty());
                if let Some(link) = open {
                    return self.ftp_show(self.ftp_panel(), link, sub, None);
                }
                if !sub.is_empty() {
                    e.remote = sub.into();
                }
                self.ftp_with_pass(e);
            }
            None => self.ftp_list_window(Some(arg)),
        }
    }

    /// LOADLIST and LOADLIST0: the files named by the list, shown as a feed of the panel.
    fn load_list(&mut self, t: &TextCmd) -> io::Result<()> {
        let quiet = t.up.ends_with('0');
        match fsops::read_head(t.file, None, 4 << 20) {
            Ok(b) => {
                let paths = list_paths(&b, t.dir);
                match (paths.is_empty(), quiet) {
                    (false, _) => {
                        self.feed(t.a, paths);
                        Ok(())
                    }
                    (true, true) => Ok(()),
                    (true, false) => Err(io::Error::other(tr(
                        t.de,
                        "Die Liste nennt keine vorhandene Datei.",
                        "The list names no file that exists.",
                    ))),
                }
            }
            Err(_) if quiet => Ok(()),
            Err(e) => Err(e),
        }
    }

    /// After a command with text: the panels are read again, unless a job or a window holds them now.
    fn after_text_cmd(&mut self) {
        if self.job.is_none() && matches!(self.dlg, Dlg::None) {
            self.reload_keep();
        }
    }

    /// Shift+Enter: the command line, or the program under the cursor, in a window that stays open.
    pub fn exec_keep(&mut self) {
        let mut line = std::mem::take(&mut self.cmdline).trim().to_string();
        if line.is_empty() {
            let Some(p) = self.file_at().filter(|p| p.is_file()) else {
                return;
            };
            line = match sys::quoted(&p) {
                Some(q) => q,
                None => return self.error(tr(
                    self.de,
                    "Der Name enthält Zeichen, die in einer Befehlszeile etwas anderes bedeuten. Der Befehl wurde nicht gestartet.",
                    "The name contains characters that mean something else on a command line. The command was not started.",
                )),
            };
        }
        let dir = self.panels[self.active].dir.clone();
        if let Err(e) = sys::run_keep(&dir, &line) {
            self.error(e);
        }
    }

    /// Answers to the questions of these commands.
    pub fn input_cmds(&mut self, ask: Ask, text: &str) {
        let Ask::X(q) = ask else { return };
        let a = self.active;
        let o = 1 - a;
        let dir = self.panels[a].dir.clone();
        match q {
            Q::Mark(on, what) => {
                self.last_pat = text.to_string();
                self.mark_what(text, on, what);
            }
            Q::ToFile(details, header, enc) => self.write_selection(&dir, text, details, header, enc),
            Q::MkDirOther => {
                if text.is_empty() {
                    return;
                }
                if let Some((arc, pre)) = self.panels[o].zip.clone() {
                    return self.arc_folder(arc, &pre, text);
                }
                match fs::create_dir_all(self.panels[o].dir.at(text)) {
                    Ok(()) => self.reload(),
                    Err(e) => self.error(e),
                }
            }
            Q::TabName => {
                self.panels[a].x.title = text.chars().take(100).collect();
                self.save_conf();
            }
            Q::DriveText => self.drive_text(text),
            Q::Text => {
                let word = std::mem::take(&mut self.x.ask_word);
                if !text.is_empty() {
                    self.command(&format!("{word} {text}"));
                }
            }
            #[cfg(all(unix, not(target_os = "macos")))]
            Q::AsUser => {
                let Some(path) = self.x.as_user.take().filter(|_| !text.is_empty()) else { return };
                match crate::runas::linux::open_as(&path, text, self.de) {
                    Ok(()) => crate::form::remember(&mut self.set, "asuser", text),
                    Err(e) => self.error(e),
                }
            }
            Q::BarPar => {
                if let Some(b) = self.x.bar_wait.take() {
                    self.bar_go(&b, text);
                }
            }
        }
    }

    /// The selection written to the file of the name typed, in the folder `dir`.
    fn write_selection(&mut self, dir: &Path, text: &str, details: bool, header: bool, enc: u8) {
        if text.is_empty() {
            return;
        }
        let body = self.rows_text(0, if details { DETAILS } else { 1 }, header) + "\r\n";
        self.write_asked(&dir.at(text), list_bytes(&body, enc));
    }

    /// The filter typed for the panel `a`: the quick filter, or the file pattern.
    /// Side `a` lists only the files that fit: wildcards, a regular expression or a saved search.
    pub fn filter_set(&mut self, a: usize, pat: &str) {
        if let Err(e) = find::Filter::new(&self.set, pat, self.de) {
            return self.error(e);
        }
        let p = &mut self.panels[a];
        p.x.filter = if pat == "*.*" || pat == "*" { String::new() } else { pat.to_string() };
        p.x.execs = false;
        p.top = 0;
        if !p.x.filter.is_empty() {
            self.x.last_filter = pat.to_string();
        }
        self.reload();
    }

    /// The commands of this file.
    pub fn run_cmds(&mut self, c: Cmd, ctx: &egui::Context) {
        let Cmd::X(x) = c else { return };
        let (a, de) = (self.active, self.de);
        let o = 1 - a;
        let dir = self.panels[a].dir.clone();
        let local = self.panels[a].remote.is_none() && self.panels[a].zip.is_none();
        let ask_pat = tr(de, "Dateityp auswählen:", "Choose file type:");
        let h = Here { a, o, de, local, dir, ask_pat };
        match x {
            X::Side(s) => self.side_cmd(&h, s),
            X::MarkAll(op, what) => self.mark_all_here(a, op, what),
            X::MarkAsk(on, what) => self.mark_ask(&h, on, what),
            X::MarkAskExt(on) => self.mark_ext(a, on),
            X::Like(kind, on) => self.mark_like(a, kind, on),
            X::CurSel(k) => self.cur_sel(a, k),
            X::Clip(0) => self.clip_set(ctx, true),
            X::Clip(1) => self.clip_set(ctx, false),
            X::Clip(_) => {
                if !self.paste_files() {
                    ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaste)
                }
            }
            X::Names(path, details, header) => ctx.copy_text(self.rows_text(path, details, header)),
            X::PathClip(k) => self.path_clip(ctx, &h, k),
            X::SelFromClip => {
                self.x.paste_sel = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaste);
            }
            X::ToFile(details, header, enc) => self.save_selection_ask(&h, details, header, enc),
            X::Go(k @ 0..=6) => self.go_cursor(a, k),
            X::Go(k @ (7 | 8)) => self.go_drive(&h, k),
            X::Go(k @ (9 | 10)) => self.go_history(&h, k),
            X::Go(k) => self.go_tree(&h, k),
            X::Drive(letter) => self.drive_letter(&h, letter),
            X::DriveIdx(n) => self.drive_nth(&h, n),
            X::Place(5) => self.pop_drives = Some(a),
            X::DriveMenu => self.drive_menu_cmd(&h),
            X::Modern => self.modern_share(),
            X::NewMenu => self.new_menu(),
            X::ArcEnc => self.arc_enc(),
            X::SepQuick => {
                self.x.sepq = !self.x.sepq;
                self.quick = None;
                self.qcache = None;
            }
            X::Place(7) => self.open_files_list(de),
            X::Place(k) => self.place_at(&h, k),
            X::Vis(key) => self.toggle_vis(key),
            X::Conf(page) => self.conf_open(page),
            X::ColsEdit => self.cols_edit(de),
            X::Filter(k) => self.filter_cmd(&h, k),
            X::Line(k) => self.line_cmd(&h, k),
            X::Focus(k) => self.focus_cmd(ctx, &h, k),
            X::Win(k) => win_cmd(ctx, k),
            X::Zoom(d) => {
                let z = if d >= 50 { d as f32 / 100.0 } else { ctx.zoom_factor() + 0.1 * d as f32 };
                ctx.set_zoom_factor(z.clamp(0.5, 3.0));
            }
            X::Split(p) => {
                self.split_set(p as f32);
                self.save_conf();
            }
            X::Sep(k) => self.sep_cmd(k),
            X::FtpDo(k) => self.ftp_cmd(k),
            X::Icons => {
                #[cfg(all(unix, not(target_os = "macos")))]
                crate::theme::forget();
                self.todo.push(Cmd::Reread);
            }
            X::WatchOff => self.x.watch_off = !self.x.watch_off,
            X::Find(clear) => self.find_cmd(&h, clear),
            X::CopySame => self.copy_same(&h),
            X::MkDirOther => self.mk_dir_other(&h),
            X::PackMove => self.pack_open(true),
            X::Shortcut => self.shortcut(&h),
            X::OpenAs => self.open_as(),
            X::Print(0) => self.print_file(),
            X::Print(k) => self.print_listing(&h, k),
            X::Thumbs => self.forget_thumbs(a),
            X::CountAll => self.count_all(&h),
            X::BranchSel => self.branch_sel(&h),
            X::Context(k) => self.context(k),
            X::SyncCd => self.x.sync_cd = !self.x.sync_cd,
            X::Help => self.show_help(de),
            X::Text(word) => self.run_typed(word),
            X::HelpCmds => self.info(tr(de, "Befehle und Platzhalter", "Commands and marks"), tr(de, CMDS_DE, CMDS_EN)),
            X::Browser => picks::pick_command(self, |app, n| app.cmdline = n.to_string()),
            X::SearchAlone => self.search_alone(&h),
            X::SearchHere => match self.file_at() {
                Some(p) if p.is_dir() => self.search_in(p.text()),
                _ => self.search(),
            },
            X::QuickOff => {
                self.quick = None;
                self.qcache = None;
            }
            X::ConfFile => self.conf_file(),
            X::SaveAll => self.save_conf(),
            X::Dark(k) => self.dark(k),
            X::CmpSub => self.cmp_sub(0),
            X::Security(_) => self.security(&h),
            X::Version => self.version_cmd(),
            X::Keep => self.exec_keep(),
            X::Bar2 => self.bar_edit(1),
            X::Own => self.bar_edit(2),
            X::Import => self.import_open(),
            X::Update(k) => self.update_cmd(ctx, k),
            X::Note(k) => self.info(tr(de, "Hinweis", "Note"), note_text(k, de)),
            X::View(_) | X::VMode(_) | X::SortCol(_) | X::Fields(_) => self.view_cmd(x),
            X::SortMore(m) => self.sort_more(a, m, None),
            X::Widen(side, col, by) => self.widen(side as usize, col, by),
            X::TabDo(k) => self.tab_do(k),
            X::TabN(n) => self.tab_activate(a, n),
            X::TabList => self.list_tabs(h.a),
        }
    }

    /// The name of the cursor file; empty on the `..` row.
    pub fn cursor_name(&self, a: usize) -> String {
        self.panels[a].cur().filter(|e| e.name != "..").map(|e| e.name.clone()).unwrap_or_default()
    }

    fn side_cmd(&mut self, h: &Here, s: u8) {
        if s == 0 {
            if let Some(b) = self.x.side_back.take() {
                self.active = b;
            }
            return;
        }
        let to = match s {
            1 => 0,
            2 => 1,
            _ => h.o,
        };
        if to != h.a {
            self.x.side_back = Some(h.a);
            self.active = to;
        }
    }

    fn mark_all_here(&mut self, a: usize, op: u8, what: u8) {
        let cfg = self.opts.num_dirs;
        for e in self.panels[a].entries.iter_mut().filter(|e| e.name != "..") {
            if fits(what, e.is_dir, cfg) {
                e.selected = match op {
                    0 => true,
                    1 => false,
                    _ => !e.selected,
                };
            }
        }
    }

    fn mark_ask(&mut self, h: &Here, on: bool, what: u8) {
        let title = if on { tr(h.de, "Markieren", "Select") } else { tr(h.de, "Markierung aufheben", "Unselect") };
        let pat = if self.last_pat.is_empty() { "*.*".to_string() } else { self.last_pat.clone() };
        self.input(Ask::X(Q::Mark(on, what)), title, h.ask_pat.into(), pat);
    }

    fn mark_ext(&mut self, a: usize, on: bool) {
        let ext = self.panels[a]
            .cur()
            .map(|e| mech::split_name(super::names::leaf(&e.name)).1.to_string())
            .unwrap_or_default();
        let ext = ext.trim_start_matches('.');
        self.tool(find::Group::new(Some(on), format!("*.{}", if ext.is_empty() { "*" } else { ext })));
    }

    fn mark_like(&mut self, a: usize, kind: u8, on: bool) {
        let parts = |n: &str| {
            let (path, leaf) = n.rsplit_once(std::path::is_separator).unwrap_or(("", n));
            let (stem, ext) = mech::split_name(leaf);
            [path.to_lowercase(), stem.to_lowercase(), ext.to_lowercase()]
        };
        let Some(want) = self.panels[a].cur().filter(|e| e.name != "..").map(|e| parts(&e.name)) else {
            return;
        };
        let dirs = !on || self.opts.num_dirs;
        for e in self.panels[a].entries.iter_mut().filter(|e| e.name != ".." && (dirs || !e.is_dir)) {
            let p = parts(&e.name);
            let fit = match kind {
                0 => p[2] == want[2],
                1 => p[1] == want[1],
                2 => p[1] == want[1] && p[2] == want[2],
                _ => p[0] == want[0],
            };
            if fit {
                e.selected = on;
            }
        }
    }

    pub fn cur_sel(&mut self, a: usize, k: u8) {
        let p = &mut self.panels[a];
        let cur = p.cursor;
        if let Some(e) = p.entries.get_mut(cur).filter(|e| e.name != "..") {
            e.selected = match k {
                0 => false,
                1 => true,
                _ => !e.selected,
            };
        }
        if cur + 1 < p.entries.len() {
            p.cursor = cur + 1;
            p.reveal();
        }
    }

    fn path_clip(&self, ctx: &egui::Context, h: &Here, k: u8) {
        let text = match k {
            0 => self.panels[h.a].shown(),
            1 => self.panels[h.o].shown(),
            _ => {
                // in a branch view the marked files sit in different folders
                let mut dirs: Vec<String> = Vec::new();
                for n in self.panels[h.a].targets() {
                    let d = h.dir.at(&n).parent().unwrap_or(&h.dir).text();
                    if !dirs.contains(&d) {
                        dirs.push(d);
                    }
                }
                dirs.join("\r\n")
            }
        };
        ctx.copy_text(text);
    }

    fn save_selection_ask(&mut self, h: &Here, details: bool, header: bool, enc: u8) {
        let title = tr(h.de, "Auswahl in Datei speichern", "Save selection to file");
        self.input(
            Ask::X(Q::ToFile(details, header, enc)),
            title,
            tr(h.de, "Dateiname:", "File name:").into(),
            String::new(),
        );
    }

    fn go_cursor(&mut self, a: usize, k: u8) {
        let p = &mut self.panels[a];
        let (n, cur) = (p.entries.len(), p.cursor);
        let to = match k {
            0 => Some(0),
            1 => p.entries.iter().position(|e| !e.is_dir),
            2 => n.checked_sub(1),
            3 => (cur + 1 < n).then_some(cur + 1),
            4 => cur.checked_sub(1),
            5 => (cur + 1..n).find(|i| p.entries[*i].selected),
            _ => (0..cur.min(n)).rev().find(|i| p.entries[*i].selected),
        };
        if let Some(t) = to.filter(|t| *t < n) {
            p.cursor = t;
            p.reveal();
        }
    }

    fn go_drive(&mut self, h: &Here, k: u8) {
        let n = self.drives.len();
        if n > 0 {
            let at = drive_index(&h.dir, &self.drives).unwrap_or(0);
            let to = if k == 7 { (at + 1) % n } else { (at + n - 1) % n };
            self.drive_to = Some((h.a, self.drives[to].clone()));
        }
    }

    fn go_history(&mut self, h: &Here, k: u8) {
        let a = h.a;
        // the whole history, or thinned out as the settings ask
        let thin = k == 9 && self.set.on("verlauf.verzeichnisverlauf_ausduenne");
        self.list_folders(a, thin);
    }

    fn go_tree(&mut self, h: &Here, k: u8) {
        if !h.local {
            return;
        }
        let (a, o) = (h.a, h.o);
        let under = self.panels[a].cur().filter(|e| e.is_dir && e.name != "..").map(|e| h.dir.at(&e.name));
        match k {
            11 | 12 => {
                // into the panel on that side; from that panel itself: the folder of the other one
                let to = (k - 11) as usize;
                let d = if to == a { self.panels[o].dir.clone() } else { under.unwrap_or_else(|| h.dir.clone()) };
                self.goto(to, d, None, None);
            }
            _ => {
                let i = if k == 13 { a } else { o };
                let p = self.tab_for(a, under.unwrap_or_else(|| h.dir.clone()));
                let front = self.set.on("tabs.strg_auf_oeffnet");
                self.tab_add(i, p, front);
            }
        }
    }

    fn drive_letter(&mut self, h: &Here, letter: u8) {
        let want = (letter as char).to_string();
        match self.drives.iter().find(|d| drive_name(d) == want) {
            Some(d) => self.drive_to = Some((h.a, d.clone())),
            None => self.error(tr(h.de, "Laufwerk nicht gefunden!", "Drive not found!")),
        }
    }

    fn drive_nth(&mut self, h: &Here, n: u8) {
        match self.drives.get((n as usize).wrapping_sub(1)) {
            Some(d) => self.drive_to = Some((h.a, d.clone())),
            None => self.error(tr(h.de, "Laufwerk nicht gefunden!", "Drive not found!")),
        }
    }

    fn drive_menu_cmd(&mut self, h: &Here) {
        let root = h.dir.ancestors().last().map(Path::to_path_buf).unwrap_or_default();
        if !(h.local && self.system_menu(&[root])) {
            self.pop_drives = Some(h.a);
        }
    }

    fn modern_share(&mut self) {
        // the system's entry by its name; where there is none, the sharing of folders
        let file = self.file_at().filter(|_| self.live());
        if !file.is_some_and(|f| sys::shell_menu(&[f], Some("Windows.ModernShare"), false).is_ok()) {
            self.todo.push(Cmd::Share);
        }
    }

    fn open_files_list(&mut self, de: bool) {
        let title = tr(de, "Über das Netz geöffnete Dateien", "Files opened over the network");
        let t = title.to_string();
        self.spawn_reading(title, move |_, _| match sys::open_files() {
            Ok(text) => Out::Msg(t, text, false),
            Err(e) => work::fail(e),
        });
    }

    fn place_at(&mut self, h: &Here, k: u8) {
        // Linux: the trash is a window of its own (restore and empty need the trash spec's files)
        #[cfg(all(unix, not(target_os = "macos")))]
        if k == 4 {
            return trashwin::open(self);
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        if k == 2 {
            return self.net_browse("network:///".into());
        }
        match sys::place(k) {
            Ok(Some(d)) => self.goto(h.a, d, None, None),
            Ok(None) => {}
            Err(e) => self.error(e),
        }
    }

    pub fn toggle_vis(&mut self, key: &'static str) {
        self.x.unsaved.remove(key);
        let on = self.set.on(key);
        self.set.set(key, if on { "0" } else { "1" });
        self.opts_changed();
        self.reload();
        self.save_conf();
    }

    fn cols_edit(&mut self, de: bool) {
        // the set of columns in use, opened for changing
        self.conf_open("spalten");
        if let Dlg::Options(w) = &mut self.dlg {
            w.push("spalten.bearbeiten", de);
        }
    }

    fn filter_cmd(&mut self, h: &Here, k: u8) {
        let last = (self.x.last_filter.clone(), self.x.last_quick.clone());
        let p = &mut self.panels[h.a];
        match k {
            0 => {
                p.x.filter.clear();
                p.x.execs = false;
                p.x.quick.clear();
                p.x.live = false;
                p.x.only = None;
            }
            1 => {
                p.x.execs = !p.x.execs;
                p.x.filter.clear();
            }
            2 if !last.0.is_empty() => {
                p.x.filter = last.0;
                p.x.execs = false;
            }
            2 | 3 => {
                let pat = if last.0.is_empty() { "*.*".to_string() } else { last.0 };
                return self.tool(find::Group::new(None, pat));
            }
            4 => {
                let names: HashSet<String> = p.entries.iter().filter(|e| e.selected).map(|e| e.name.clone()).collect();
                if names.is_empty() {
                    return;
                }
                p.x.only = Some(names);
                p.x.at = h.dir.clone();
            }
            5 => return self.quick_start(h.a),
            7 => return self.quick_end(h.a),
            _ => {
                p.x.quick = last.1;
                p.x.at = h.dir.clone();
            }
        }
        p.top = 0;
        self.reload();
    }

    fn line_cmd(&mut self, h: &Here, k: u8) {
        match k {
            0 => self.cmdline.clear(),
            1 | 2 => self.history_step_cmd(k),
            3 => {
                let here = with_sep(self.panels[h.a].shown());
                self.cmdline += &quoted(here);
            }
            4 => {
                let name = self.cursor_name(h.a);
                self.cmdline += &(quoted(name) + " ");
            }
            5 => {
                let here = with_sep(self.panels[h.a].shown());
                let name = self.cursor_name(h.a);
                self.cmdline += &(quoted(here + &name) + " ");
            }
            _ => self.list_lines(),
        }
    }

    /// Steps through the old command lines: 1 towards older, 2 towards newer.
    fn history_step_cmd(&mut self, k: u8) {
        // the newest command is the first of the list
        let to = match (k, self.x.hist_at) {
            (2, None) => Some(0),
            (2, Some(i)) => Some(i + 1),
            (_, Some(i)) => i.checked_sub(1),
            _ => None,
        };
        match to.and_then(|i| Some((i, self.cmd_hist.get(i)?.clone()))) {
            Some((i, h)) => {
                self.cmdline = h;
                self.x.hist_at = Some(i);
            }
            None if k == 1 => {
                self.cmdline.clear();
                self.x.hist_at = None;
            }
            None => {}
        }
    }

    fn focus_cmd(&mut self, ctx: &egui::Context, h: &Here, k: u8) {
        self.rename = None;
        self.x.tree_focus = None;
        match k {
            0 => self.active = 0,
            1 => self.active = 1,
            3 => self.active = h.o,
            8 | 9 => self.tree_focus(k as usize - 8),
            10 => self.tree_focus(h.a),
            11 => self.tree_focus(h.o),
            4 => ctx.memory_mut(|m| m.request_focus(cmd_id())),
            5 => {
                if let Some(id) = self.x.menu {
                    egui::Popup::open_id(ctx, id.with("popup"));
                }
            }
            6 | 7 => self.bar_list(k as usize - 6),
            _ => {}
        }
    }

    fn find_cmd(&mut self, h: &Here, clear: bool) {
        let p = &mut self.panels[h.a];
        if clear && !p.x.quick.is_empty() {
            p.x.quick.clear();
            p.x.at = h.dir.clone();
            self.reload();
        }
        self.panels[h.a].find = Some(String::new());
        self.panels[h.a].x.live = false;
    }

    fn copy_same(&mut self, h: &Here) {
        let names = self.panels[h.a].targets();
        if !h.local {
            return;
        }
        // the same folder: one file gets a new name, several need a pattern
        let text = if names.len() == 1 { names[0].clone() } else { with_sep(h.dir.text()) + "*.*" };
        let label = if names.len() == 1 {
            format!("\"{}\" {}", names[0], tr(h.de, "kopieren nach:", "copy to:"))
        } else {
            format!("{} {}", names.len(), tr(h.de, "Dateien/Verzeichnisse kopieren nach:", "files/folders copy to:"))
        };
        self.input(Ask::Copy, tr(h.de, "Kopieren", "Copy"), label, text);
    }

    fn mk_dir_other(&mut self, h: &Here) {
        let name = self.cursor_name(h.a);
        let label = tr(h.de, "Neues Verzeichnis im Zielfenster anlegen:", "Create new folder in the target panel:");
        self.input(Ask::X(Q::MkDirOther), tr(h.de, "Neuer Ordner", "New folder"), label.into(), name);
    }

    fn shortcut(&mut self, h: &Here) {
        if !h.local {
            return;
        }
        copydlg::open_copy(self, copydlg::Kind::Link);
    }

    /// The person names the user; the login window asks for the administrator's password.
    #[cfg(all(unix, not(target_os = "macos")))]
    fn open_as(&mut self) {
        let Some(path) = self.file_at().filter(|p| p.is_file()) else { return };
        let label = tr(self.de, "Öffnen als Benutzer (vorhanden: {}):", "Open as the user (there are: {}):");
        let label = label.replace("{}", &crate::runas::linux::people().join(", "));
        let last = crate::form::history(&self.set, "asuser").into_iter().next();
        self.x.as_user = Some(path);
        let title = tr(self.de, "Als anderer Benutzer öffnen", "Open as another user");
        self.input(Ask::X(Q::AsUser), title, label, last.unwrap_or_else(|| "root".into()));
    }

    #[cfg(not(all(unix, not(target_os = "macos"))))]
    fn open_as(&mut self) {
        if let Some(Err(e)) = self.file_at().map(|p| sys::open_as(&p)) {
            self.error(e);
        }
    }

    fn print_file(&mut self) {
        if let Some(Err(e)) = self.file_at().filter(|p| p.is_file()).map(|p| fsops::print(&p)) {
            self.error(e);
        }
    }

    fn print_listing(&mut self, h: &Here, k: u8) {
        let text = self.listing_text(h, k);
        if let Err(e) = ftptemp::hand_out("list.txt", text.as_bytes()).and_then(|f| fsops::print(&f)) {
            self.error(e);
        }
    }

    /// The text of the list for printing: the folder's name, then one line per file.
    fn listing_text(&self, h: &Here, k: u8) -> String {
        let p = &self.panels[h.a];
        let rows = if k == 2 && h.local {
            fsops::list_branch(&h.dir, self.hidden, fsops::BRANCH_MOST, |_| true).unwrap_or_default()
        } else {
            p.entries.to_vec()
        };
        let mut text = p.shown() + "\r\n\r\n";
        for e in rows.iter().filter(|e| e.name != "..") {
            let size = if e.is_dir { "<DIR>".to_string() } else { e.size.to_string() };
            text += &format!("{}\t{}\t{}\r\n", e.name, size, e.date);
        }
        text
    }

    fn forget_thumbs(&mut self, a: usize) {
        let p = &self.panels[a];
        let paths: Vec<PathBuf> = p.targets().iter().map(|n| p.dir.at(n)).collect();
        self.pics.forget(&paths);
        thumbs::forget(&self.opts.th, &paths, thumbs::size(&self.opts));
        self.reload();
    }

    fn count_all(&mut self, h: &Here) {
        if !h.local {
            return;
        }
        let (a, dir) = (h.a, h.dir.clone());
        let dirs: Vec<String> =
            self.panels[a].entries.iter().filter(|e| e.is_dir && e.name != "..").map(|e| e.name.clone()).collect();
        self.spawn_reading(tr(h.de, "Speicherbedarf", "Occupied space"), move |stop, note| {
            let sizes = count_dirs(dirs, &dir, stop, note);
            Out::Then(Box::new(move |app: &mut App| apply_sizes(app, a, &dir, sizes)))
        });
    }

    fn branch_sel(&mut self, h: &Here) {
        let a = h.a;
        let names = self.panels[a].targets();
        let p = &self.panels[a];
        if p.tree.is_some() || p.zip.is_none() && self.in_zip() {
            return;
        }
        let p = &mut self.panels[a];
        p.x.branch_of = names;
        p.x.at = h.dir.clone();
        p.branch = true;
        p.top = 0;
        self.rename = None;
        self.reload();
    }

    fn show_help(&mut self, de: bool) {
        let intro = tr(
            de,
            "Zwei Dateifenster nebeneinander: Quelle ist das Fenster mit dem Cursor, Ziel das andere.\nTab wechselt das Fenster. Die Funktionstasten unten kopieren, bewegen, löschen.\nJeder Befehl lässt sich auch mit seinem Namen in der Befehlszeile starten, zum Beispiel cm_SrcLong.\n\nTASTEN\n",
            "Two file panels side by side: the source is the panel with the cursor, the target the other one.\nTab switches the panel. The function keys at the bottom copy, move and delete.\nEvery command can also be started by its name in the command line, for example cm_SrcLong.\n\nKEYS\n",
        );
        let names: Vec<&str> = table().iter().filter(|r| r.state != N).map(|r| r.name.as_str()).collect();
        let text = format!(
            "{intro}{}\n\n{}\n{}\n{}",
            tr(de, KEYS_DE, KEYS_EN),
            tr(de, CMDS_DE, CMDS_EN),
            tr(de, "BEFEHLE", "COMMANDS"),
            names.join("\n")
        );
        self.view_mem(tr(de, "Hilfe", "Help").into(), text.into_bytes(), false);
    }

    fn search_alone(&mut self, h: &Here) {
        let run =
            std::env::current_exe().and_then(|exe| std::process::Command::new(exe).arg("--search").arg(&h.dir).spawn());
        if let Err(e) = run {
            self.error(e);
        }
    }

    fn conf_file(&mut self) {
        self.save_conf();
        if let Some(Err(e)) = conf_path().map(|p| fsops::edit(&p, &self.opts.editor)) {
            self.error(e);
        }
    }

    fn dark(&mut self, k: u8) {
        let on = match k {
            0 => !self.set.on("farben.dunkel"),
            k => k == 1,
        };
        self.set.set("farben.dunkel", if on { "1" } else { "0" });
        self.opts_changed();
        self.save_conf();
    }

    /// Marks what differs, folders with all they hold; `how` as in `differing_tops`.
    pub fn cmp_sub(&mut self, how: u8) {
        let (l, r) = (self.panels[0].dir.clone(), self.panels[1].dir.clone());
        if self.panels.iter().any(|p| p.remote.is_some() || p.zip.is_some()) {
            return;
        }
        self.spawn_reading(tr(self.de, "Verzeichnisse vergleichen", "Compare directories"), move |stop, _| {
            let rows = match tools::sync_plan(&l, &r, true, stop) {
                Ok(rows) => rows,
                Err(e) => return work::fail(e),
            };
            let sets = differing_tops(rows, how);
            Out::Then(Box::new(move |app: &mut App| {
                for (p, set) in app.panels.iter_mut().zip(&sets) {
                    for e in &mut p.entries {
                        e.selected = set.contains(&e.name);
                    }
                }
                if sets.iter().all(HashSet::is_empty) {
                    let de = app.de;
                    app.info(
                        tr(de, "Verzeichnisse vergleichen", "Compare directories"),
                        tr(
                            de,
                            "Die beiden Verzeichnisse scheinen identisch zu sein!",
                            "The two directories look identical!",
                        ),
                    );
                }
            }))
        });
    }

    fn security(&mut self, h: &Here) {
        // Linux: the attributes window has the rights and the owner, for reading and for changing
        #[cfg(all(unix, not(target_os = "macos")))]
        if self.file_at().is_some() {
            return self.todo.push(Cmd::Attr);
        }
        let p = self.file_at().unwrap_or_else(|| h.dir.clone());
        if sys::props(&p, Some(tr(h.de, "Sicherheit", "Security"))).is_err() {
            match sys::rights(&p) {
                Ok(text) => self.info(tr(h.de, "Rechte", "Rights"), text),
                Err(e) => self.error(e),
            }
        }
    }

    fn version_cmd(&mut self) {
        let Some(p) = self.file_at() else { return };
        self.tool(picks::VersionWin::new(&p));
    }

    fn tab_activate(&mut self, a: usize, n: u8) {
        let k = (n as usize).saturating_sub(1);
        if k < self.tabs[a].len() && k != self.tab[a] {
            self.tab_switch(a, k);
        }
    }

    /// The panel of tab `k` on side `i`.
    pub fn tab_panel(&self, i: usize, k: usize) -> &Panel {
        if self.tabs[i].is_empty() || k == self.tab[i] {
            &self.panels[i]
        } else {
            &self.tabs[i][k]
        }
    }

    /// Title of a tab: its own, or the folder; a star marks a locked one.
    pub fn tab_name(&self, i: usize, k: usize) -> String {
        let p = self.tab_panel(i, k);
        let name = match p.x.title.as_str() {
            "" if p.zip.is_none() => p.spot().text(),
            "" => p.dir.text(),
            t => t.to_string(),
        };
        if p.x.lock != 0 {
            format!("*{name}")
        } else {
            name
        }
    }

    fn tab_do(&mut self, k: u8) {
        let (a, de) = (self.active, self.de);
        let o = 1 - a;
        let dir = self.panels[a].dir.clone();
        match k {
            0 => {
                let copy = self.panels[a].clone();
                self.tab_add(a, copy, false);
            }
            1 | 2 => {
                let p = self.tab_for(o, dir);
                self.tab_add(o, p, k == 1);
            }
            3 | 4 => self.move_tab(a, k == 3),
            5 => self.close_duplicate_tabs(a),
            6 => return self.rename_tab(a, de),
            7 | 8 => {
                let l = k - 6;
                let p = &mut self.panels[a];
                let to = if p.x.lock == l { 0 } else { l };
                lock_panel(p, to);
            }
            9..=11 => lock_panel(&mut self.panels[a], k - 9),
            12..=14 => self.lock_all_tabs(a, k - 12),
            15 => {
                self.panels.swap(0, 1);
                self.tabs.swap(0, 1);
                self.tab.swap(0, 1);
                self.reload();
            }
            16 => self.back_to_locked(a),
            _ => return self.choose_cmd(tr(de, "Tabs", "Tabs"), TAB_MENU),
        }
        self.save_conf();
    }

    /// Moves the open tab one place to the left (`left`) or to the right.
    fn move_tab(&mut self, a: usize, left: bool) {
        let (n, t) = (self.tabs[a].len(), self.tab[a]);
        let to = if left { t.checked_sub(1) } else { (t + 1 < n).then_some(t + 1) };
        if let Some(to) = to {
            self.tabs[a].swap(t, to);
            self.tab[a] = to;
        }
    }

    /// Closes the tabs that show a folder which an earlier tab shows already; the open tab stays.
    fn close_duplicate_tabs(&mut self, a: usize) {
        let mut seen = vec![self.panels[a].spot()];
        let mut k = 0;
        while k < self.tabs[a].len() {
            if k == self.tab[a] {
                k += 1;
            } else if seen.contains(&self.tabs[a][k].spot()) {
                self.tabs[a].remove(k);
                if k < self.tab[a] {
                    self.tab[a] -= 1;
                }
            } else {
                seen.push(self.tabs[a][k].spot());
                k += 1;
            }
        }
        if self.tabs[a].len() == 1 {
            self.tabs[a].clear();
            self.tab[a] = 0;
        }
    }

    fn rename_tab(&mut self, a: usize, de: bool) {
        let title = self.panels[a].x.title.clone();
        let label = tr(
            de,
            "Neuer Name für den Tab (leer = Name des Verzeichnisses):",
            "New name for the tab (empty = name of the folder):",
        );
        self.input(Ask::X(Q::TabName), tr(de, "Tab umbenennen", "Rename tab"), label.into(), title);
    }

    /// Locks the open tab and all the other tabs of the side with the same lock.
    fn lock_all_tabs(&mut self, a: usize, l: u8) {
        lock_panel(&mut self.panels[a], l);
        let open = self.tab[a];
        for (n, p) in self.tabs[a].iter_mut().enumerate() {
            if n != open {
                lock_panel(p, l);
            }
        }
    }

    /// Goes back to the folder a locked tab is locked to.
    fn back_to_locked(&mut self, a: usize) {
        let p = &self.panels[a];
        if p.x.lock != 0 && fsops::there(&p.x.base) {
            let base = p.x.base.clone();
            self.plain_goto(a, base);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_resolve_once() {
        let t = table();
        let mut seen = HashSet::new();
        for r in t {
            assert!(seen.insert(r.name.to_lowercase()), "twice: {}", r.name);
            assert!(matches!(r.state, J | T | N));
            // a command that only says "not here" must be listed as such
            assert_eq!(matches!(r.cmd, Cmd::X(X::Note(_))), r.state == N, "{}", r.name);
        }
        assert!(find("CM_srclong").is_some_and(|r| r.cmd == Cmd::Mode(0) && r.side == 0));
        assert!(find("cm_RightSortByCol3").is_some_and(|r| r.cmd == C(X::SortCol(3)) && r.side == 2));
        assert!(find("cm_Nothing").is_none());
    }

    #[test]
    fn switches_name_real_settings() {
        let known = |k: &str| crate::conf_data::PAGES.iter().flat_map(|p| p.ctls).any(|c| c.key == k);
        for r in table() {
            if let Cmd::X(X::Vis(k)) = r.cmd {
                assert!(known(k), "{k}");
            }
        }
        assert!(known("farben.dunkel"));
    }

    #[test]
    fn arguments_and_filters() {
        assert_eq!(split_args("a.zip \"my list.txt\"  x"), ["a.zip", "my list.txt", "x"]);
        let e = |name: &str, is_dir: bool| Entry { name: name.into(), is_dir, ..Default::default() };
        let dir = Path::new("/somewhere");
        let mut x = PanelX { filter: "*.txt".into(), ..Default::default() };
        {
            let show = x.visibility(dir, false);
            assert!(show(&e("a.txt", false)));
            assert!(!show(&e("a.png", false)));
            assert!(show(&e("folder", true)));
        }
        // the quick filter and "only the marked" belong to one folder
        x.quick = "ZZ".into();
        assert!(x.visibility(dir, false)(&e("a.txt", false)));
        x.at = dir.into();
        let show = x.visibility(dir, false);
        assert!(!show(&e("a.txt", false)));
        assert!(show(&e("azz.txt", false)));
        let sep = std::path::MAIN_SEPARATOR;
        let b = PanelX { branch_of: vec!["sub".into()], at: dir.into(), ..Default::default() };
        let branch = b.visibility(dir, true);
        assert!(branch(&e(&format!("sub{sep}a"), false)));
        assert!(!branch(&e(&format!("subway{sep}a"), false)));
        assert!(b.visibility(dir, false)(&e("other", false)));
    }
}
