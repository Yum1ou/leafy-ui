//! Notes, a text/code editor for any file, and Tasks as the second tab.
//!
//! Notes are plain text files in `$XDG_DATA_HOME/leafy-notes/` (first line
//! = title), saved on their own shortly after typing stops, on switching
//! and on closing. Other files (configs, code, logs…) open beside them with
//! line numbers, syntax colours, find/replace and explicit saving; unsaved
//! edits survive closing the window as recovery copies. Tasks are the TSV
//! file the desktop widget also uses (`leafy_apps::tasks`).
//!
//! One window serves every launch: `leafy-app notes FILE` hands the file
//! to a running instance over a socket and exits.

use crate::app::{sym, App, Cursor, Cx, Ev, Key, Ui, BTN_LEFT};
use crate::syntax::{self, Lang};
use crate::textedit::{self, TextEdit};
use crate::ui::{self, glyph, BOLD, REGULAR};
use leafy_apps::tasks::TasksPanel;
use leafy_core::i18n::t;
use leafy_core::layout::Rect;
use leafy_core::Color;
use std::io::Read;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant, SystemTime};

const MONO: u8 = leafy_shell::fonts::MONO;
const FOLDER_OPEN: char = '\u{e256}';
const FLOPPY: char = '\u{e248}';
const WRAP: char = '\u{e484}';
const TEXT_AA: char = '\u{e6ee}';
const ARROW_DOWN: char = '\u{e03e}';
const SWAP: char = '\u{e83c}';
const MAX_FILE: u64 = 8 << 20;
const RO_UTF8: &str = "Not UTF-8: read only";
const RO_PERM: &str = "No permission to write";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tab {
    Notes,
    Tasks,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Active {
    Note,
    File(usize),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Focus {
    None,
    Search,
    Title,
    Body,
    TaskInput,
    TaskEdit(usize),
    Find,
    Replace,
    OpenPath,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Hit {
    Tab(Tab),
    Search,
    New,
    Open,
    Note(usize),
    File(usize),
    CloseFile(usize),
    Title,
    Body,
    Delete,
    Pin,
    Save,
    SaveAdmin,
    Wrap,
    FindToggle,
    FindField,
    ReplaceField,
    FindPrev,
    FindNext,
    FindCase,
    ReplaceToggle,
    ReplaceOne,
    ReplaceAll,
    Reload,
    OpenField,
    OpenRow(usize),
    OpenScrim,
    OpenCard,
    TaskInput,
    TaskAdd,
    TaskCheck(usize),
    TaskText(usize),
    TaskPriority(usize),
    TaskDelete(usize),
    DoneHeader,
    ClearDone,
}

#[derive(Clone, Debug)]
struct Note {
    id: String,
    path: PathBuf,
    title: String,
    preview: String,
    modified: SystemTime,
    pinned: bool,
}

struct FileDoc {
    path: PathBuf,
    edit: TextEdit,
    /// `edit.version` when last saved or loaded.
    saved: u64,
    crlf: bool,
    /// Why the file cannot be written as is (an English i18n key).
    readonly: Option<&'static str>,
    mtime: Option<SystemTime>,
    lang: Lang,
    status: String,
    changed_on_disk: bool,
    /// The write failed for lack of permission: offer an admin save.
    denied: bool,
    /// First click on × with unsaved changes; a second one discards.
    close_armed: Option<Instant>,
    is_new: bool,
}

impl FileDoc {
    fn dirty(&self) -> bool {
        self.edit.version != self.saved
    }

    fn name(&self) -> String {
        self.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| self.path.display().to_string())
    }
}

#[derive(Default)]
struct Find {
    open: bool,
    query: TextEdit,
    replace: TextEdit,
    replace_open: bool,
    case: bool,
    matches: Vec<(usize, usize)>,
    current: Option<usize>,
    key: (u64, String, bool, Option<usize>, bool),
}

#[derive(Clone, Debug)]
enum RowKind {
    Recent,
    Entry { dir: bool },
    Create,
}

#[derive(Clone, Debug)]
struct OpenRow {
    path: PathBuf,
    label: String,
    detail: String,
    kind: RowKind,
}

struct OpenSheet {
    path: TextEdit,
    rows: Vec<OpenRow>,
    sel: usize,
    scroll: f32,
    listed: String,
    opened: Instant,
    error: String,
}

pub struct Notes {
    /// Size of the letters (`notes_size`).
    letters: f32,
    tab: Tab,
    notes: Vec<Note>,
    /// The open note (index into `notes`); `None` with an empty editor.
    current: Option<usize>,
    active: Active,
    files: Vec<FileDoc>,
    title: TextEdit,
    body: TextEdit,
    search: TextEdit,
    focus: Focus,
    dirty: bool,
    last_edit: Instant,
    status: String,
    list_scroll: f32,
    /// Wheel movement not yet a step of the selection.
    sel_acc: f32,
    find: Find,
    open: Option<OpenSheet>,
    recent: Vec<PathBuf>,
    tasks: TasksPanel,
    task_input: TextEdit,
    task_edit: TextEdit,
    show_done: bool,
    task_scroll: f32,
    hits: Vec<(Rect, Hit)>,
    last_click: Option<(Instant, Hit)>,
    /// A press is selecting text in this field.
    selecting: Option<Focus>,
    listener: Option<UnixListener>,
    admin: Option<(PathBuf, Receiver<Result<(), String>>)>,
    last_disk_check: Instant,
}

fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"))
}

fn notes_dir() -> PathBuf {
    if let Some(x) = std::env::var_os("XDG_DATA_HOME").filter(|x| !x.is_empty()) {
        return PathBuf::from(x).join("leafy-notes");
    }
    home().join(".local/share/leafy-notes")
}

fn state_dir() -> PathBuf {
    std::env::var_os("XDG_STATE_HOME").filter(|x| !x.is_empty()).map(PathBuf::from).unwrap_or_else(|| home().join(".local/state"))
}

fn pins_file() -> PathBuf {
    notes_dir().join(".pinned")
}

/// The socket a second launch hands its files to (per Wayland display, so
/// a nested session gets its own).
pub fn socket_path() -> PathBuf {
    let dir = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    let display = std::env::var("WAYLAND_DISPLAY").unwrap_or_else(|_| "wayland-0".into()).replace('/', "_");
    dir.join(format!("leafy-notes-{display}.sock"))
}

/// Give `lines` (absolute paths, or "tasks") to a running instance.
pub fn hand_over(lines: &[String]) -> bool {
    use std::io::Write;
    let Ok(mut s) = UnixStream::connect(socket_path()) else { return false };
    s.write_all(lines.join("\n").as_bytes()).is_ok()
}

fn recovery_dir() -> PathBuf {
    state_dir().join("leafy-notes-recovery")
}

fn recovery_file(path: &Path) -> PathBuf {
    // FNV-1a of the path: stable, no dependency.
    let mut h: u64 = 0xcbf29ce484222325;
    for b in path.as_os_str().as_encoded_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    recovery_dir().join(format!("{h:016x}.txt"))
}

fn recent_file() -> PathBuf {
    state_dir().join("leafy-notes-recent")
}

/// `~` for the home folder.
fn tilde(p: &Path) -> String {
    let h = home();
    match p.strip_prefix(&h) {
        Ok(rest) if rest.as_os_str().is_empty() => "~".into(),
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => p.display().to_string(),
    }
}

fn expand(s: &str) -> PathBuf {
    if s == "~" {
        return home();
    }
    if let Some(rest) = s.strip_prefix("~/") {
        return home().join(rest);
    }
    PathBuf::from(s)
}

/// `s` cut from the left with "…" to `max` px (paths: keep the end).
fn fit_left(ui: &Ui, s: &str, font: u8, px: f32, max: f32) -> String {
    let px = px * ui.scale;
    if ui.text.measure(s, font, px) <= max {
        return s.to_string();
    }
    let chars: Vec<char> = s.chars().collect();
    for start in 0..chars.len() {
        let tail: String = chars[start..].iter().collect();
        if ui.text.measure(&format!("…{tail}"), font, px) <= max {
            return format!("…{tail}");
        }
    }
    "…".into()
}

/// Guess spaces vs tabs and the indent width from the text.
fn indent_style(text: &str) -> (bool, usize) {
    let (mut tabs, mut spaces) = (0, 0);
    let mut widths = [0usize; 9];
    for line in text.lines().take(2000) {
        if line.starts_with('\t') {
            tabs += 1;
        } else if line.starts_with("  ") {
            spaces += 1;
            let n = line.len() - line.trim_start_matches(' ').len();
            if n <= 8 {
                widths[n] += 1;
            }
        }
    }
    let size = if widths[2] > 0 && widths[2] * 2 > widths[4] { 2 } else if widths[8] > 0 && widths[4] == 0 { 8 } else { 4 };
    (tabs > spaces, size)
}

impl Notes {
    pub fn new(tab: Tab, files: Vec<PathBuf>) -> Notes {
        let listener = {
            let p = socket_path();
            let _ = std::fs::remove_file(&p);
            UnixListener::bind(&p).ok().inspect(|l| {
                let _ = l.set_nonblocking(true);
            })
        };
        let recent = std::fs::read_to_string(recent_file()).unwrap_or_default().lines().map(PathBuf::from).collect();
        let mut body = TextEdit::new("", true);
        body.lang = Some(Lang::Markdown);
        let mut n = Notes {
            letters: crate::kit::mine().num("notes_size"),
            tab,
            notes: Vec::new(),
            current: None,
            active: Active::Note,
            files: Vec::new(),
            title: TextEdit::new("", false),
            body,
            search: TextEdit::new("", false),
            focus: Focus::None,
            dirty: false,
            last_edit: Instant::now(),
            status: String::new(),
            list_scroll: 0.0,
            sel_acc: 0.0,
            find: Find::default(),
            open: None,
            recent,
            tasks: TasksPanel::default(),
            task_input: TextEdit::new("", false),
            task_edit: TextEdit::new("", false),
            show_done: true,
            task_scroll: 0.0,
            hits: Vec::new(),
            last_click: None,
            selecting: None,
            listener,
            admin: None,
            last_disk_check: Instant::now(),
        };
        n.reload();
        if !n.notes.is_empty() {
            n.open(0);
        }
        for f in files {
            n.open_file(f);
        }
        if tab == Tab::Tasks {
            n.focus = Focus::TaskInput;
        }
        n
    }

    fn reload(&mut self) {
        let dir = notes_dir();
        let _ = std::fs::create_dir_all(&dir);
        let pins: Vec<String> = std::fs::read_to_string(pins_file()).unwrap_or_default().lines().map(str::to_string).collect();
        let current_id = self.current.and_then(|i| self.notes.get(i)).map(|n| n.id.clone());
        let mut out = Vec::new();
        if let Ok(rd) = std::fs::read_dir(&dir) {
            for ent in rd.flatten() {
                let path = ent.path();
                if path.extension().is_none_or(|e| e != "txt") {
                    continue;
                }
                let id = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                let content = std::fs::read_to_string(&path).unwrap_or_default();
                let mut lines = content.lines();
                let title = lines.next().unwrap_or("").trim().to_string();
                let preview: String = lines.map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>().join(" ").chars().take(120).collect();
                let modified = ent.metadata().and_then(|m| m.modified()).unwrap_or(SystemTime::UNIX_EPOCH);
                out.push(Note { pinned: pins.contains(&id), id, path, title, preview, modified });
            }
        }
        out.sort_by(|a, b| b.pinned.cmp(&a.pinned).then(b.modified.cmp(&a.modified)));
        self.notes = out;
        self.current = current_id.and_then(|id| self.notes.iter().position(|n| n.id == id));
    }

    fn shown(&self) -> Vec<usize> {
        let q = self.search.text.to_lowercase();
        (0..self.notes.len())
            .filter(|&i| q.is_empty() || self.notes[i].title.to_lowercase().contains(&q) || self.notes[i].preview.to_lowercase().contains(&q))
            .collect()
    }

    fn shown_files(&self) -> Vec<usize> {
        let q = self.search.text.to_lowercase();
        (0..self.files.len()).filter(|&i| q.is_empty() || self.files[i].path.to_string_lossy().to_lowercase().contains(&q)).collect()
    }

    fn open(&mut self, i: usize) {
        self.save_now();
        let Some(n) = self.notes.get(i) else { return };
        let content = std::fs::read_to_string(&n.path).unwrap_or_default();
        let (title, body) = content.split_once('\n').unwrap_or((content.as_str(), ""));
        self.title.set(title.trim_end());
        self.body.set(body);
        self.body.caret = 0;
        self.body.anchor = 0;
        self.current = Some(i);
        self.active = Active::Note;
        self.dirty = false;
        self.status.clear();
        self.find.key.0 = u64::MAX;
    }

    fn new_note(&mut self) {
        self.save_now();
        self.current = None;
        self.active = Active::Note;
        self.title.set("");
        self.body.set("");
        self.dirty = false;
        self.focus = Focus::Title;
        self.tab = Tab::Notes;
    }

    /// Write the open note now if it changed.
    fn save_now(&mut self) {
        if !self.dirty {
            return;
        }
        self.dirty = false;
        let title = self.title.text.trim().to_string();
        let body = self.body.text.clone();
        if title.is_empty() && body.trim().is_empty() {
            return;
        }
        let dir = notes_dir();
        let _ = std::fs::create_dir_all(&dir);
        let path = match self.current.and_then(|i| self.notes.get(i)) {
            Some(n) => n.path.clone(),
            None => {
                let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default();
                dir.join(format!("note-{}-{:03}.txt", now.as_secs(), now.subsec_millis()))
            }
        };
        match leafy_core::fsio::save(&path, format!("{title}\n{body}").as_bytes()) {
            Ok(()) => {
                self.status = t("Saved").to_string();
                let id = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                self.reload();
                self.current = self.notes.iter().position(|n| n.id == id);
            }
            Err(e) => {
                // Still unsaved: try again after the next pause.
                self.dirty = true;
                self.last_edit = Instant::now() + Duration::from_secs(5);
                self.status = format!("{}: {e}", t("Save failed"));
            }
        }
    }

    fn delete_current(&mut self) {
        let Some(n) = self.current.and_then(|i| self.notes.get(i)).cloned() else {
            self.title.set("");
            self.body.set("");
            self.dirty = false;
            return;
        };
        // To the trash, so a slip can be undone from Files.
        if let Err(e) = leafy_core::fsio::trash(&n.path) {
            self.status = format!("{}: {e}", t("Could not move to Trash"));
            return;
        }
        self.dirty = false;
        self.current = None;
        self.reload();
        self.status = t("Moved to Trash").to_string();
        if !self.notes.is_empty() {
            self.open(0);
        } else {
            self.title.set("");
            self.body.set("");
        }
    }

    fn toggle_pin(&mut self) {
        let Some(n) = self.current.and_then(|i| self.notes.get(i)).cloned() else { return };
        let mut pins: Vec<String> = std::fs::read_to_string(pins_file()).unwrap_or_default().lines().map(str::to_string).collect();
        if let Some(p) = pins.iter().position(|p| *p == n.id) {
            pins.remove(p);
        } else {
            pins.push(n.id.clone());
        }
        let _ = std::fs::write(pins_file(), pins.join("\n"));
        self.reload();
    }

    fn edited(&mut self) {
        match self.active {
            Active::Note => {
                self.dirty = true;
                self.last_edit = Instant::now();
                self.status.clear();
            }
            Active::File(i) => {
                if let Some(f) = self.files.get_mut(i) {
                    f.status.clear();
                    f.close_armed = None;
                }
            }
        }
        self.find.key.0 = u64::MAX;
    }

    // ---- files ----

    fn remember(&mut self, path: &Path) {
        self.recent.retain(|p| p != path);
        self.recent.insert(0, path.to_path_buf());
        self.recent.truncate(20);
        let body: String = self.recent.iter().map(|p| format!("{}\n", p.display())).collect();
        let _ = std::fs::create_dir_all(state_dir());
        let _ = std::fs::write(recent_file(), body);
    }

    /// Open `path` beside the notes (or switch to it). Errors go to the
    /// status line.
    fn open_file(&mut self, path: PathBuf) {
        let path = if path.is_absolute() { path } else { std::env::current_dir().unwrap_or_default().join(path) };
        self.tab = Tab::Notes;
        if let Some(i) = self.files.iter().position(|f| f.path == path) {
            self.switch_file(i);
            return;
        }
        let (content, is_new, readonly, mtime) = match std::fs::metadata(&path) {
            Ok(m) if m.is_dir() => {
                self.status = format!("{}: {}", t("This is a folder"), tilde(&path));
                return;
            }
            Ok(m) if m.len() > MAX_FILE => {
                self.status = format!("{}: {}", t("File too large to edit"), tilde(&path));
                return;
            }
            Ok(m) => {
                let mut bytes = Vec::new();
                if let Err(e) = std::fs::File::open(&path).and_then(|mut f| f.read_to_end(&mut bytes)) {
                    self.status = format!("{}: {e}", t("Cannot open"));
                    return;
                }
                if bytes.iter().take(8192).any(|b| *b == 0) {
                    self.status = format!("{}: {}", t("Not a text file"), tilde(&path));
                    return;
                }
                let (text, mut ro) = match String::from_utf8(bytes) {
                    Ok(s) => (s, None),
                    Err(e) => (String::from_utf8_lossy(e.as_bytes()).into_owned(), Some(RO_UTF8)),
                };
                // Opening for append changes nothing; it only asks.
                if ro.is_none() && std::fs::OpenOptions::new().append(true).open(&path).is_err() {
                    ro = Some(RO_PERM);
                }
                (text, false, ro, m.modified().ok())
            }
            Err(_) => (String::new(), true, None, None),
        };
        let crlf = content.contains("\r\n");
        let content = if crlf { content.replace("\r\n", "\n") } else { content };
        let lang = syntax::detect(&path, content.lines().next().unwrap_or(""));
        let mut edit = TextEdit::new("", true);
        edit.lang = Some(lang);
        edit.wrap = lang.is_prose();
        edit.gutter = !lang.is_prose();
        (edit.use_tabs, edit.tab_size) = indent_style(&content);
        edit.set(&content);
        edit.caret = 0;
        edit.anchor = 0;
        let saved = edit.version;
        let mut status = if is_new { t("New file").to_string() } else { String::new() };
        // Unsaved edits from last time come back as an undoable change.
        if let Ok(r) = std::fs::read_to_string(recovery_file(&path)) {
            if let Some((p, body)) = r.split_once('\n') {
                if Path::new(p) == path && body != content {
                    let len = edit.text.len();
                    edit.replace_range(0, len, body);
                    edit.select_range(0, 0);
                    status = t("Restored unsaved changes").to_string();
                }
            }
        }
        self.files.push(FileDoc {
            path: path.clone(),
            edit,
            saved,
            crlf,
            readonly,
            mtime,
            lang,
            status,
            changed_on_disk: false,
            denied: readonly == Some(RO_PERM),
            close_armed: None,
            is_new,
        });
        self.remember(&path);
        let i = self.files.len() - 1;
        self.switch_file(i);
    }

    fn switch_file(&mut self, i: usize) {
        self.save_now();
        if let Some(prev) = self.files.get_mut(match self.active {
            Active::File(j) => j,
            Active::Note => usize::MAX,
        }) {
            prev.edit.marks.clear();
        }
        self.active = Active::File(i);
        self.tab = Tab::Notes;
        self.focus = Focus::Body;
        self.find.key.0 = u64::MAX;
    }

    fn file_text(f: &FileDoc) -> String {
        if f.crlf {
            f.edit.text.replace('\n', "\r\n")
        } else {
            f.edit.text.clone()
        }
    }

    fn save_file(&mut self, i: usize) {
        let Some(f) = self.files.get_mut(i) else { return };
        if f.readonly == Some(RO_UTF8) {
            f.status = t(RO_UTF8).to_string();
            return;
        }
        let body = Self::file_text(f);
        if f.is_new {
            if let Some(dir) = f.path.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
        }
        // Whole or not at all; symlinked dotfiles stay links.
        match leafy_core::fsio::save(&f.path, body.as_bytes()) {
            Ok(()) => {
                f.saved = f.edit.version;
                f.status = t("Saved").to_string();
                f.mtime = std::fs::metadata(&f.path).and_then(|m| m.modified()).ok();
                f.changed_on_disk = false;
                f.denied = false;
                f.readonly = None;
                f.is_new = false;
                let _ = std::fs::remove_file(recovery_file(&f.path));
            }
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                f.denied = true;
                f.status = t(RO_PERM).to_string();
            }
            Err(e) => f.status = format!("{}: {e}", t("Save failed")),
        }
    }

    /// Save through `pkexec tee` (the polkit agent asks for the password).
    fn save_admin(&mut self, i: usize) {
        let Some(f) = self.files.get_mut(i) else { return };
        let body = Self::file_text(f);
        let path = f.path.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        f.status = t("Waiting for authorisation…").to_string();
        std::thread::spawn(move || {
            use std::io::Write;
            let run = || -> Result<(), String> {
                let mut child = std::process::Command::new("pkexec")
                    .arg("tee")
                    .arg(&path)
                    .stdin(std::process::Stdio::piped())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .spawn()
                    .map_err(|e| e.to_string())?;
                child.stdin.take().ok_or("no stdin")?.write_all(body.as_bytes()).map_err(|e| e.to_string())?;
                let st = child.wait().map_err(|e| e.to_string())?;
                if st.success() {
                    Ok(())
                } else {
                    Err(t("Not authorised").to_string())
                }
            };
            let _ = tx.send(run());
        });
        self.admin = Some((f.path.clone(), rx));
    }

    fn close_file(&mut self, i: usize) {
        let Some(f) = self.files.get_mut(i) else { return };
        if f.dirty() && f.close_armed.is_none_or(|at| at.elapsed() > Duration::from_secs(4)) {
            f.close_armed = Some(Instant::now());
            f.status = t("Unsaved changes: click × again to discard").to_string();
            self.active = Active::File(i);
            return;
        }
        let path = f.path.clone();
        let _ = std::fs::remove_file(recovery_file(&path));
        self.files.remove(i);
        self.find.key.0 = u64::MAX;
        self.active = match self.active {
            Active::File(j) if j == i => {
                if self.files.is_empty() {
                    Active::Note
                } else {
                    Active::File(i.min(self.files.len() - 1))
                }
            }
            Active::File(j) if j > i => Active::File(j - 1),
            a => a,
        };
    }

    /// Reload files that changed on disk (clean ones silently).
    fn check_disk(&mut self) -> bool {
        let mut changed = false;
        for f in &mut self.files {
            let m = std::fs::metadata(&f.path).and_then(|m| m.modified()).ok();
            if m.is_none() || m == f.mtime || f.is_new {
                continue;
            }
            if f.dirty() {
                if !f.changed_on_disk {
                    f.changed_on_disk = true;
                    changed = true;
                }
                continue;
            }
            if let Ok(s) = std::fs::read_to_string(&f.path) {
                let s = if f.crlf { s.replace("\r\n", "\n") } else { s };
                if s != f.edit.text {
                    f.edit.reload(&s);
                    f.saved = f.edit.version;
                    f.status = t("Reloaded from disk").to_string();
                    changed = true;
                }
                f.mtime = m;
            }
        }
        changed
    }

    fn reload_file(&mut self, i: usize) {
        let Some(f) = self.files.get_mut(i) else { return };
        if let Ok(s) = std::fs::read_to_string(&f.path) {
            let s = if f.crlf { s.replace("\r\n", "\n") } else { s };
            f.edit.reload(&s);
            f.saved = f.edit.version;
            f.mtime = std::fs::metadata(&f.path).and_then(|m| m.modified()).ok();
            f.changed_on_disk = false;
            f.status = t("Reloaded from disk").to_string();
        }
    }

    // ---- open sheet ----

    fn show_open(&mut self) {
        let start = match self.active {
            Active::File(i) => self.files.get(i).and_then(|f| f.path.parent()).map(|p| format!("{}/", tilde(p))),
            Active::Note => None,
        }
        .unwrap_or_else(|| "~/".into());
        let path = TextEdit::new(&start, false);
        self.open = Some(OpenSheet { path, rows: Vec::new(), sel: 0, scroll: 0.0, listed: String::from("\u{0}"), opened: Instant::now(), error: String::new() });
        self.tab = Tab::Notes;
        self.focus = Focus::OpenPath;
        self.refresh_open();
    }

    fn refresh_open(&mut self) {
        let recent = self.recent.clone();
        let Some(sh) = self.open.as_mut() else { return };
        if sh.listed == sh.path.text {
            return;
        }
        sh.listed = sh.path.text.clone();
        sh.sel = 0;
        sh.scroll = 0.0;
        sh.error.clear();
        let raw = sh.path.text.clone();
        let full = expand(&raw);
        let (dir, prefix) = if raw.ends_with('/') || raw.is_empty() {
            (if raw.is_empty() { home() } else { full.clone() }, String::new())
        } else {
            (full.parent().map(Path::to_path_buf).unwrap_or_else(home), full.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default())
        };
        let mut rows = Vec::new();
        let lp = prefix.to_lowercase();
        // Recent files lead while nothing is typed after the folder.
        if prefix.is_empty() {
            for p in recent.iter().filter(|p| p.is_file()).take(6) {
                rows.push(OpenRow {
                    label: p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
                    detail: p.parent().map(tilde).unwrap_or_default(),
                    path: p.clone(),
                    kind: RowKind::Recent,
                });
            }
        }
        let mut entries: Vec<(String, bool)> = Vec::new();
        match std::fs::read_dir(&dir) {
            Ok(rd) => {
                for e in rd.flatten().take(5000) {
                    let name = e.file_name().to_string_lossy().into_owned();
                    if !lp.is_empty() && !name.to_lowercase().contains(&lp) {
                        continue;
                    }
                    entries.push((name, e.path().is_dir()));
                }
            }
            Err(e) => sh.error = format!("{}: {e}", tilde(&dir)),
        }
        entries.sort_by(|a, b| {
            let later = |n: &str| !n.to_lowercase().starts_with(&lp);
            later(&a.0)
                .cmp(&later(&b.0))
                .then(b.1.cmp(&a.1))
                .then(a.0.starts_with('.').cmp(&b.0.starts_with('.')))
                .then(a.0.to_lowercase().cmp(&b.0.to_lowercase()))
        });
        let exact = entries.iter().any(|(n, _)| *n == prefix);
        if !prefix.is_empty() && !exact && dir.is_dir() {
            rows.push(OpenRow { path: dir.join(&prefix), label: format!("{} „{prefix}”", t("Create")), detail: tilde(&dir), kind: RowKind::Create });
        }
        for (name, is_dir) in entries.into_iter().take(300) {
            rows.push(OpenRow { path: dir.join(&name), label: if is_dir { format!("{name}/") } else { name }, detail: String::new(), kind: RowKind::Entry { dir: is_dir } });
        }
        sh.rows = rows;
    }

    fn activate_row(&mut self, i: usize) {
        let Some(row) = self.open.as_ref().and_then(|s| s.rows.get(i)).cloned() else { return };
        match row.kind {
            RowKind::Entry { dir: true } => {
                if let Some(sh) = self.open.as_mut() {
                    sh.path.set(&format!("{}/", tilde(&row.path)));
                }
                self.refresh_open();
            }
            _ => {
                self.open = None;
                self.open_file(row.path);
            }
        }
    }

    fn open_enter(&mut self) {
        let Some(sh) = self.open.as_ref() else { return };
        let full = expand(&sh.path.text);
        if full.is_file() {
            self.open = None;
            self.open_file(full);
            return;
        }
        let sel = sh.sel;
        if !sh.rows.is_empty() {
            self.activate_row(sel);
        }
    }

    /// Tab: complete to the selected entry.
    fn open_complete(&mut self) {
        let Some(sh) = self.open.as_mut() else { return };
        if let Some(row) = sh.rows.get(sh.sel).cloned() {
            if matches!(row.kind, RowKind::Create) {
                return;
            }
            let dir = matches!(row.kind, RowKind::Entry { dir: true });
            sh.path.set(&format!("{}{}", tilde(&row.path), if dir { "/" } else { "" }));
        }
        self.refresh_open();
    }

    // ---- find ----

    fn doc(&self) -> &TextEdit {
        match self.active {
            Active::File(i) if i < self.files.len() => &self.files[i].edit,
            _ => &self.body,
        }
    }

    fn doc_mut(&mut self) -> &mut TextEdit {
        match self.active {
            Active::File(i) if i < self.files.len() => &mut self.files[i].edit,
            _ => &mut self.body,
        }
    }

    fn find_refresh(&mut self) {
        let doc_id = match self.active {
            Active::File(i) => Some(i),
            Active::Note => None,
        };
        let q = self.find.query.text.clone();
        let key = (self.doc().version, q.clone(), self.find.case, doc_id, self.find.open);
        if key == self.find.key {
            return;
        }
        self.find.key = key;
        let goto = q.strip_prefix(':').is_some();
        self.find.matches = if !self.find.open || goto { Vec::new() } else { textedit::find_all(&self.doc().text, &q, self.find.case) };
        let caret = self.doc().selection().0;
        self.find.current = if self.find.matches.is_empty() { None } else { Some(self.find.matches.iter().position(|m| m.0 >= caret).unwrap_or(0)) };
        let marks = self.find.matches.clone();
        self.doc_mut().marks = marks;
    }

    fn find_step(&mut self, forward: bool) {
        self.find_refresh();
        if let Some(n) = self.find.query.text.strip_prefix(':').and_then(|n| n.trim().parse::<usize>().ok()) {
            self.doc_mut().goto_line(n);
            return;
        }
        let len = self.find.matches.len();
        if len == 0 {
            return;
        }
        let (a, b) = self.doc().selection();
        let cur = self.find.current.unwrap_or(0);
        let on_it = self.find.matches.get(cur) == Some(&(a, b));
        let next = if !on_it {
            if forward {
                self.find.matches.iter().position(|m| m.0 >= a).unwrap_or(0)
            } else {
                self.find.matches.iter().rposition(|m| m.1 <= b).unwrap_or(len - 1)
            }
        } else if forward {
            (cur + 1) % len
        } else {
            (cur + len - 1) % len
        };
        self.find.current = Some(next);
        let (ma, mb) = self.find.matches[next];
        self.doc_mut().select_range(ma, mb);
    }

    fn replace_one(&mut self) {
        self.find_refresh();
        let (a, b) = self.doc().selection();
        let with = self.find.replace.text.clone();
        if self.find.matches.contains(&(a, b)) {
            self.doc_mut().replace_range(a, b, &with);
            self.edited();
            self.find_refresh();
        }
        self.find_step(true);
    }

    fn replace_all(&mut self) {
        self.find_refresh();
        if self.find.matches.is_empty() {
            return;
        }
        let with = self.find.replace.text.clone();
        let doc = self.doc().text.clone();
        let mut out = String::with_capacity(doc.len());
        let mut at = 0;
        let n = self.find.matches.len();
        for &(a, b) in &self.find.matches {
            out.push_str(&doc[at..a]);
            out.push_str(&with);
            at = b;
        }
        out.push_str(&doc[at..]);
        let len = doc.len();
        let caret = self.doc().caret.min(out.len());
        let d = self.doc_mut();
        d.replace_range(0, len, &out);
        let mut c = caret;
        while !d.text.is_char_boundary(c) {
            c -= 1;
        }
        d.select_range(c, c);
        self.edited();
        let msg = format!("{} {n}", t("Replaced:"));
        match self.active {
            Active::File(i) => self.files[i].status = msg,
            Active::Note => self.status = msg,
        }
    }

    fn toggle_find(&mut self, on: bool) {
        self.find.open = on;
        if on {
            let sel = self.doc().selected().to_string();
            if !sel.is_empty() && !sel.contains('\n') {
                self.find.query.set(&sel);
            }
            self.find.query.select_all();
            self.focus = Focus::Find;
        } else {
            self.doc_mut().marks.clear();
            if matches!(self.focus, Focus::Find | Focus::Replace) {
                self.focus = Focus::Body;
            }
        }
        self.find.key.0 = u64::MAX;
    }

    // ---- input ----

    fn field(&mut self, f: Focus) -> Option<&mut TextEdit> {
        match f {
            Focus::Search => Some(&mut self.search),
            Focus::Title => Some(&mut self.title),
            Focus::Body => Some(self.doc_mut()),
            Focus::TaskInput => Some(&mut self.task_input),
            Focus::TaskEdit(_) => Some(&mut self.task_edit),
            Focus::Find => Some(&mut self.find.query),
            Focus::Replace => Some(&mut self.find.replace),
            Focus::OpenPath => self.open.as_mut().map(|s| &mut s.path),
            Focus::None => None,
        }
    }

    fn commit_task_edit(&mut self) {
        if let Focus::TaskEdit(i) = self.focus {
            let title = self.task_edit.text.trim().to_string();
            if let Some(task) = self.tasks.tasks.get_mut(i) {
                if !title.is_empty() && task.title != title {
                    task.title = title;
                    self.tasks.save();
                }
            }
        }
    }

    fn set_focus(&mut self, f: Focus) {
        if self.focus != f {
            self.commit_task_edit();
        }
        self.focus = f;
    }

    fn save_active(&mut self) {
        match self.active {
            Active::File(i) => self.save_file(i),
            Active::Note => {
                self.dirty = true;
                self.save_now();
            }
        }
    }

    fn readonly_doc(&self) -> bool {
        matches!(self.active, Active::File(i) if self.files.get(i).is_some_and(|d| d.readonly == Some(RO_UTF8)))
    }

    fn key(&mut self, cx: &mut Cx, k: &Key) {
        // The open sheet takes everything while shown.
        if self.open.is_some() {
            match k.sym {
                sym::ESCAPE => {
                    self.open = None;
                    self.focus = Focus::Body;
                }
                sym::RETURN | sym::KP_ENTER => self.open_enter(),
                sym::TAB => self.open_complete(),
                sym::UP | sym::DOWN => {
                    if let Some(sh) = self.open.as_mut() {
                        let n = sh.rows.len();
                        if n > 0 {
                            sh.sel = if k.sym == sym::UP { (sh.sel + n - 1) % n } else { (sh.sel + 1) % n };
                        }
                    }
                }
                _ => {
                    let text = &*cx.text;
                    if let Some(sh) = self.open.as_mut() {
                        // Backspace right after a folder goes up one level.
                        let at_end = sh.path.caret == sh.path.text.len() && sh.path.anchor == sh.path.caret;
                        if k.sym == sym::BACKSPACE && !k.ctrl && at_end && sh.path.text.ends_with('/') && sh.path.text.len() > 1 {
                            let trimmed = sh.path.text.trim_end_matches('/');
                            let up = trimmed.rfind('/').map_or(String::new(), |p| trimmed[..=p].to_string());
                            sh.path.set(&up);
                        } else {
                            sh.path.key(text, k);
                        }
                    }
                    self.refresh_open();
                }
            }
            cx.redraw();
            return;
        }
        if k.ctrl {
            let handled = match k.sym {
                0x6e | 0x4e => {
                    if self.tab == Tab::Notes {
                        self.new_note();
                    } else {
                        self.set_focus(Focus::TaskInput);
                    }
                    true
                }
                0x6f | 0x4f => {
                    self.show_open();
                    true
                }
                0x73 | 0x53 => {
                    self.save_active();
                    true
                }
                0x77 | 0x57 => {
                    if let Active::File(i) = self.active {
                        self.close_file(i);
                    }
                    true
                }
                0x66 | 0x46 if self.tab == Tab::Notes => {
                    if k.shift {
                        self.set_focus(Focus::Search);
                    } else {
                        self.toggle_find(true);
                    }
                    true
                }
                0x68 | 0x48 if self.tab == Tab::Notes => {
                    self.toggle_find(true);
                    self.find.replace_open = true;
                    self.focus = Focus::Replace;
                    true
                }
                0x67 | 0x47 if self.tab == Tab::Notes => {
                    self.toggle_find(true);
                    self.find.query.set(":");
                    true
                }
                0x31 => {
                    self.tab = Tab::Notes;
                    true
                }
                0x32 => {
                    self.tab = Tab::Tasks;
                    self.set_focus(Focus::TaskInput);
                    true
                }
                sym::PAGE_UP | sym::PAGE_DOWN if !self.files.is_empty() => {
                    // Cycle the note and the open files.
                    let n = self.files.len() + 1;
                    let at = match self.active {
                        Active::Note => 0,
                        Active::File(i) => i + 1,
                    };
                    let next = if k.sym == sym::PAGE_DOWN { (at + 1) % n } else { (at + n - 1) % n };
                    if next == 0 {
                        self.active = Active::Note;
                        self.find.key.0 = u64::MAX;
                    } else {
                        self.switch_file(next - 1);
                    }
                    true
                }
                _ => false,
            };
            if handled {
                cx.redraw();
                return;
            }
        }
        if k.sym == sym::F3 {
            if !self.find.open {
                self.toggle_find(true);
            }
            self.find_step(!k.shift);
            cx.redraw();
            return;
        }
        let focus = self.focus;
        match (focus, k.sym) {
            (Focus::Find | Focus::Replace, sym::ESCAPE) => self.toggle_find(false),
            (_, sym::ESCAPE) => {
                if focus == Focus::Search {
                    self.search.set("");
                }
                if self.find.open {
                    self.toggle_find(false);
                } else {
                    self.set_focus(Focus::None);
                }
            }
            (Focus::Find, sym::RETURN | sym::KP_ENTER) => {
                self.find_step(!k.shift);
                if self.find.query.text.starts_with(':') {
                    self.toggle_find(false);
                }
            }
            (Focus::Replace, sym::RETURN | sym::KP_ENTER) => {
                if k.alt {
                    self.replace_all();
                } else {
                    self.replace_one();
                }
            }
            (Focus::Find, sym::TAB) if self.find.replace_open => self.focus = Focus::Replace,
            (Focus::Replace, sym::TAB) => self.focus = Focus::Find,
            (Focus::Title, sym::RETURN | sym::KP_ENTER | sym::DOWN) => {
                self.focus = Focus::Body;
                self.body.caret = 0;
                self.body.anchor = 0;
            }
            (Focus::TaskInput, sym::RETURN | sym::KP_ENTER) => {
                self.tasks.draft = self.task_input.text.clone();
                self.tasks.add();
                self.task_input.set("");
            }
            (Focus::TaskEdit(_), sym::RETURN | sym::KP_ENTER) => {
                self.commit_task_edit();
                self.focus = Focus::None;
            }
            (Focus::Search, sym::RETURN | sym::KP_ENTER | sym::DOWN) => {
                if let Some(&i) = self.shown_files().first() {
                    self.switch_file(i);
                } else if let Some(&i) = self.shown().first() {
                    self.open(i);
                    self.focus = Focus::Body;
                }
            }
            (Focus::None, sym::UP | sym::DOWN) if self.tab == Tab::Notes && self.active == Active::Note => {
                let shown = self.shown();
                let at = self.current.and_then(|c| shown.iter().position(|&i| i == c));
                let next = match (at, k.sym) {
                    (Some(a), sym::UP) => a.saturating_sub(1),
                    (Some(a), _) => (a + 1).min(shown.len().saturating_sub(1)),
                    (None, _) => 0,
                };
                if let Some(&i) = shown.get(next) {
                    self.open(i);
                }
            }
            (Focus::None, _) if self.tab == Tab::Notes && !k.text.is_empty() && !k.alt => {
                // Typing with nothing focused writes into the document.
                self.focus = Focus::Body;
                if !self.readonly_doc() {
                    let text = &*cx.text;
                    let before = self.doc().version;
                    self.doc_mut().key(text, k);
                    if self.doc().version != before {
                        self.edited();
                    }
                }
            }
            (Focus::None, _) if self.tab == Tab::Tasks && !k.text.is_empty() => {
                self.focus = Focus::TaskInput;
                self.task_input.key(cx.text, k);
            }
            (f, _) => {
                let text = &*cx.text;
                if f == Focus::Body && self.readonly_doc() && !k.ctrl && (k.text.chars().any(|c| !c.is_control()) || matches!(k.sym, sym::BACKSPACE | sym::DELETE | sym::RETURN | sym::TAB)) {
                    return;
                }
                let changed = match self.field(f) {
                    Some(field) => {
                        let before = field.version;
                        if !field.key(text, k) {
                            return;
                        }
                        field.version != before
                    }
                    None => return,
                };
                if changed && matches!(f, Focus::Title | Focus::Body) {
                    self.edited();
                }
                if changed && f == Focus::Search {
                    self.list_scroll = 0.0;
                }
                if changed && f == Focus::Find {
                    self.find_refresh();
                    // Jump to the first match as you type.
                    if let Some(c) = self.find.current {
                        let (a, b) = self.find.matches[c];
                        self.doc_mut().select_range(a, b);
                    }
                }
            }
        }
        cx.redraw();
    }

    fn click(&mut self, cx: &mut Cx, x: f32, y: f32) {
        let Some(hit) = self.hits.iter().rev().find(|(r, _)| r.contains(x, y)).map(|(_, h)| *h) else {
            self.set_focus(Focus::None);
            cx.redraw();
            return;
        };
        let double = self.last_click.is_some_and(|(at, h)| h == hit && at.elapsed() < Duration::from_millis(400));
        self.last_click = Some((Instant::now(), hit));
        match hit {
            Hit::Tab(tab) => {
                self.tab = tab;
                self.set_focus(if tab == Tab::Tasks { Focus::TaskInput } else { Focus::None });
            }
            Hit::Search => {
                self.set_focus(Focus::Search);
                self.search.press(cx.text, x, y, cx.shift, double);
                self.selecting = Some(Focus::Search);
            }
            Hit::New => self.new_note(),
            Hit::Open => self.show_open(),
            Hit::Note(i) => {
                if self.current != Some(i) || self.active != Active::Note {
                    self.open(i);
                }
                self.set_focus(Focus::None);
            }
            Hit::File(i) => self.switch_file(i),
            Hit::CloseFile(i) => self.close_file(i),
            Hit::Title => {
                self.set_focus(Focus::Title);
                self.title.press(cx.text, x, y, cx.shift, double);
                self.selecting = Some(Focus::Title);
            }
            Hit::Body => {
                self.set_focus(Focus::Body);
                let text = &*cx.text;
                let shift = cx.shift;
                self.doc_mut().press(text, x, y, shift, double);
                self.selecting = Some(Focus::Body);
            }
            Hit::Delete => self.delete_current(),
            Hit::Pin => self.toggle_pin(),
            Hit::Save => self.save_active(),
            Hit::SaveAdmin => {
                if let Active::File(i) = self.active {
                    self.save_admin(i);
                }
            }
            Hit::Wrap => {
                let d = self.doc_mut();
                d.wrap = !d.wrap;
            }
            Hit::FindToggle => {
                let on = !self.find.open;
                self.toggle_find(on);
            }
            Hit::FindField => {
                self.set_focus(Focus::Find);
                self.find.query.press(cx.text, x, y, cx.shift, double);
                self.selecting = Some(Focus::Find);
            }
            Hit::ReplaceField => {
                self.set_focus(Focus::Replace);
                self.find.replace.press(cx.text, x, y, cx.shift, double);
                self.selecting = Some(Focus::Replace);
            }
            Hit::FindPrev => self.find_step(false),
            Hit::FindNext => self.find_step(true),
            Hit::FindCase => {
                self.find.case = !self.find.case;
                self.find_refresh();
            }
            Hit::ReplaceToggle => {
                self.find.replace_open = !self.find.replace_open;
                if self.find.replace_open {
                    self.focus = Focus::Replace;
                }
            }
            Hit::ReplaceOne => self.replace_one(),
            Hit::ReplaceAll => self.replace_all(),
            Hit::Reload => {
                if let Active::File(i) = self.active {
                    self.reload_file(i);
                }
            }
            Hit::OpenField => {
                self.focus = Focus::OpenPath;
                if let Some(sh) = self.open.as_mut() {
                    sh.path.press(cx.text, x, y, cx.shift, double);
                }
                self.selecting = Some(Focus::OpenPath);
            }
            Hit::OpenRow(i) => {
                if let Some(sh) = self.open.as_mut() {
                    sh.sel = i;
                }
                self.activate_row(i);
            }
            Hit::OpenScrim => {
                self.open = None;
                self.focus = Focus::Body;
            }
            Hit::OpenCard => {}
            Hit::TaskInput => {
                self.set_focus(Focus::TaskInput);
                self.task_input.press(cx.text, x, y, cx.shift, double);
                self.selecting = Some(Focus::TaskInput);
            }
            Hit::TaskAdd => {
                self.tasks.draft = self.task_input.text.clone();
                self.tasks.add();
                self.task_input.set("");
                self.set_focus(Focus::TaskInput);
            }
            Hit::TaskCheck(i) => self.tasks.toggle(i),
            Hit::TaskText(i) => {
                if self.focus == Focus::TaskEdit(i) {
                    self.task_edit.press(cx.text, x, y, cx.shift, double);
                    self.selecting = Some(Focus::TaskEdit(i));
                } else if let Some(task) = self.tasks.tasks.get(i) {
                    let title = task.title.clone();
                    self.set_focus(Focus::TaskEdit(i));
                    self.task_edit.set(&title);
                }
            }
            Hit::TaskPriority(i) => self.tasks.cycle_priority(i),
            Hit::TaskDelete(i) => {
                if self.focus == Focus::TaskEdit(i) {
                    self.focus = Focus::None;
                }
                self.tasks.remove(i);
            }
            Hit::DoneHeader => self.show_done = !self.show_done,
            Hit::ClearDone => {
                self.tasks.tasks.retain(|t| !t.done);
                self.tasks.save();
            }
        }
        cx.redraw();
    }

    // ---- painting ----

    fn paint_list(&mut self, ui: &mut Ui, list: Rect) {
        let s = ui.scale;
        let r = &ui.theme.roles;
        enum Row {
            Header(&'static str),
            File(usize, usize, usize),
            Note(usize, usize, usize),
        }
        let files = self.shown_files();
        let notes = self.shown();
        let mut rows = Vec::new();
        if !files.is_empty() {
            rows.push(Row::Header("Files"));
            for (n, &i) in files.iter().enumerate() {
                rows.push(Row::File(i, n, files.len()));
            }
            rows.push(Row::Header("Notes"));
        }
        for (n, &i) in notes.iter().enumerate() {
            rows.push(Row::Note(i, n, notes.len()));
        }
        let h_of = |row: &Row| match row {
            Row::Header(_) => 32.0 * s,
            Row::File(..) => 60.0 * s,
            Row::Note(..) => 74.0 * s,
        };
        let gap = 3.0 * s;
        let total: f32 = rows.iter().map(|r| h_of(r) + gap).sum();
        self.list_scroll = self.list_scroll.clamp(0.0, (total - list.h).max(0.0));
        if notes.is_empty() && files.is_empty() {
            let msg = if self.search.text.is_empty() { t("No notes yet") } else { t("Nothing found") };
            ui::label_centered(ui, msg, REGULAR, 14.0, Rect::new(list.x, list.y, list.w, 80.0 * s), r.on_surface_variant);
        }
        let (big, small) = (22.0 * s, 7.0 * s);
        let mut y = list.y - self.list_scroll;
        for row in &rows {
            let h = h_of(row);
            let rect = Rect::new(list.x, y, list.w, h);
            y += h + gap;
            if rect.bottom() < list.y || rect.y > list.bottom() {
                continue;
            }
            match *row {
                Row::Header(label) => {
                    ui::label(ui, t(label), BOLD, 12.5, rect.x + 8.0 * s, rect.y + rect.h * 0.6, r.primary, list);
                }
                Row::File(i, n, count) => {
                    let picked = self.active == Active::File(i);
                    let id = format!("file:{}", self.files[i].path.display());
                    let d = list_row(ui, &id, rect, n, count, picked, big, small);
                    let f = &self.files[i];
                    let (name, dirty, lang) = (f.name(), f.dirty(), f.lang);
                    let armed = f.close_armed.is_some_and(|at| at.elapsed() < Duration::from_secs(4));
                    let detail = f.path.parent().map(tilde).unwrap_or_default();
                    let fg = if picked { r.on_secondary_container } else { r.on_surface };
                    let gl = if lang.is_prose() { glyph::FILE_TEXT } else { glyph::FILE_CODE };
                    ui::icon(ui, Rect::new(d.x + 10.0 * s, d.y, 28.0 * s, d.h), gl, 18.0, if picked { fg } else { r.primary });
                    let hov = ui.hovered(rect);
                    let close_w = if hov || dirty { 36.0 * s } else { 0.0 };
                    let tx = d.x + 44.0 * s;
                    let shown = ui::fit(ui, &name, BOLD, 14.5, d.right() - tx - close_w - 12.0 * s);
                    ui::label(ui, &shown, BOLD, 14.5, tx, d.y + 22.0 * s, fg, d);
                    let det = fit_left(ui, &detail, REGULAR, 12.0, d.right() - tx - close_w - 12.0 * s);
                    ui::label(ui, &det, REGULAR, 12.0, tx, d.y + 42.0 * s, if picked { fg.with_alpha(0.75) } else { r.on_surface_variant }, d);
                    self.hits.push((rect.intersection(list), Hit::File(i)));
                    let cb = Rect::new(d.right() - 40.0 * s, d.y + (d.h - 32.0 * s) * 0.5, 32.0 * s, 32.0 * s);
                    if hov || armed {
                        let ch = ui.hover_mix(&format!("{id}:x"), cb);
                        let bg = if armed { r.error.with_alpha(0.25 + 0.2 * ch) } else { r.on_surface.with_alpha(0.1 * ch) };
                        ui.scene.push_solid(cb, cb.h * 0.5, bg);
                        ui::icon(ui, cb, glyph::X, 14.0, if armed { r.error } else { fg });
                        self.hits.push((cb.intersection(list), Hit::CloseFile(i)));
                    } else if dirty {
                        let dot = 8.0 * s;
                        ui.scene.push_solid(Rect::new(cb.x + (cb.w - dot) * 0.5, cb.y + (cb.h - dot) * 0.5, dot, dot), dot * 0.5, r.primary);
                    }
                }
                Row::Note(i, n, count) => {
                    let note = self.notes[i].clone();
                    let picked = self.active == Active::Note && self.current == Some(i);
                    let d = list_row(ui, &format!("note:{}", note.id), rect, n, count, picked, big, small);
                    let fg = if picked { r.on_secondary_container } else { r.on_surface };
                    let title = if note.title.is_empty() { t("Untitled") } else { note.title.as_str() };
                    let date = ui::short_date(note.modified);
                    let dw = ui.text.measure(&date, REGULAR, 12.0 * s);
                    let pin_w = if note.pinned { 20.0 * s } else { 0.0 };
                    let shown_title = ui::fit(ui, title, BOLD, 15.0, d.w - 40.0 * s - dw - pin_w);
                    if note.pinned {
                        ui::icon(ui, Rect::new(d.x + 14.0 * s, d.y + 12.0 * s, 16.0 * s, 20.0 * s), glyph::PUSH_PIN, 13.0, r.primary);
                    }
                    ui::label(ui, &shown_title, BOLD, 15.0, d.x + 18.0 * s + pin_w, d.y + 24.0 * s, fg, d);
                    ui::label(ui, &date, REGULAR, 12.0, d.right() - 16.0 * s - dw, d.y + 24.0 * s, r.on_surface_variant, d);
                    let preview = if note.preview.is_empty() { t("No text").to_string() } else { note.preview.clone() };
                    let pv = ui::fit(ui, &preview, REGULAR, 13.0, d.w - 36.0 * s);
                    ui::label(ui, &pv, REGULAR, 13.0, d.x + 18.0 * s, d.y + 50.0 * s, if picked { fg.with_alpha(0.8) } else { r.on_surface_variant }, d);
                    self.hits.push((rect.intersection(list), Hit::Note(i)));
                }
            }
        }
    }

    /// Find bar under the editor's toolbar; returns the height it took.
    fn paint_find(&mut self, ui: &mut Ui, x: f32, y: f32, w: f32) -> f32 {
        if !self.find.open {
            return 0.0;
        }
        self.find_refresh();
        let s = ui.scale;
        let r = &ui.theme.roles;
        let h = 40.0 * s;
        let btn = 36.0 * s;
        let tools_w = btn * 4.0 + 6.0 * s * 3.0;
        let goto = self.find.query.text.starts_with(':');
        let count = if goto {
            t("Go to line").to_string()
        } else if self.find.query.text.is_empty() {
            String::new()
        } else if self.find.matches.is_empty() {
            t("No matches").to_string()
        } else {
            format!("{} / {}", self.find.current.map_or(0, |c| c + 1), self.find.matches.len())
        };
        let cw = ui.text.measure(&count, REGULAR, 12.5 * s).max(40.0 * s);
        let field = Rect::new(x, y, w - tools_w - cw - 24.0 * s, h);
        let f = self.focus == Focus::Find;
        let ta = ui::field(ui, "findq", field, glyph::MAGNIFYING_GLASS, f);
        self.find.query.paint(ta, REGULAR, 14.0 * s, r.on_surface, t("Find  (:12 goes to line 12)"), f, ui.theme, ui.text, ui.quads, ui.scene, s);
        self.hits.push((field, Hit::FindField));
        let none = !self.find.query.text.is_empty() && self.find.matches.is_empty() && !goto;
        ui::label(ui, &count, REGULAR, 12.5, field.right() + 10.0 * s, y + h * 0.5, if none { r.error } else { r.on_surface_variant }, Rect::new(field.right(), y, cw + 20.0 * s, h));
        let mut bx = x + w - tools_w;
        let by = y + (h - btn) * 0.5;
        for (id, ch, on, hit) in [
            ("fprev", glyph::ARROW_UP, false, Hit::FindPrev),
            ("fnext", ARROW_DOWN, false, Hit::FindNext),
            ("fcase", TEXT_AA, self.find.case, Hit::FindCase),
            ("frepl", SWAP, self.find.replace_open, Hit::ReplaceToggle),
        ] {
            let b = Rect::new(bx, by, btn, btn);
            ui::icon_button(ui, id, b, ch, on, true);
            self.hits.push((b, hit));
            bx += btn + 6.0 * s;
        }
        let mut total = h;
        if self.find.replace_open {
            let ry = y + h + 8.0 * s;
            let pw = 112.0 * s;
            let field = Rect::new(x, ry, w - pw * 2.0 - 16.0 * s, h);
            let f = self.focus == Focus::Replace;
            let ta = ui::field(ui, "findr", field, SWAP, f);
            self.find.replace.paint(ta, REGULAR, 14.0 * s, r.on_surface, t("Replace with"), f, ui.theme, ui.text, ui.quads, ui.scene, s);
            self.hits.push((field, Hit::ReplaceField));
            let one = Rect::new(field.right() + 8.0 * s, ry, pw, h);
            ui::pill_button(ui, "rone", one, None, t("Replace"), false);
            self.hits.push((one, Hit::ReplaceOne));
            let all = Rect::new(one.right() + 8.0 * s, ry, pw, h);
            ui::pill_button(ui, "rall", all, None, t("Replace all"), true);
            self.hits.push((all, Hit::ReplaceAll));
            total += h + 8.0 * s;
        }
        total + 10.0 * s
    }

    fn paint_note_editor(&mut self, ui: &mut Ui, editor: Rect) {
        let s = ui.scale;
        let r = &ui.theme.roles;
        let pad = 24.0 * s;
        let tools_y = editor.y + 14.0 * s;
        let del = Rect::new(editor.right() - 14.0 * s - 40.0 * s, tools_y, 40.0 * s, 40.0 * s);
        let pin = Rect::new(del.x - 46.0 * s, tools_y, 40.0 * s, 40.0 * s);
        let find = Rect::new(pin.x - 46.0 * s, tools_y, 40.0 * s, 40.0 * s);
        let pinned = self.current.and_then(|i| self.notes.get(i)).is_some_and(|n| n.pinned);
        ui::icon_button(ui, "nfind", find, glyph::MAGNIFYING_GLASS, self.find.open, true);
        self.hits.push((find, Hit::FindToggle));
        ui::icon_button(ui, "pin", pin, glyph::PUSH_PIN, pinned, self.current.is_some());
        ui::icon_button(ui, "del", del, glyph::TRASH, false, self.current.is_some() || !self.body.text.is_empty());
        if self.current.is_some() {
            self.hits.push((pin, Hit::Pin));
        }
        self.hits.push((del, Hit::Delete));
        let title_area = Rect::new(editor.x + pad, editor.y + 18.0 * s, find.x - editor.x - pad - 12.0 * s, 34.0 * s);
        let tf = self.focus == Focus::Title;
        self.title.paint(title_area, BOLD, 22.0 * s, r.on_surface, t("Title"), tf, ui.theme, ui.text, ui.quads, ui.scene, s);
        self.hits.push((title_area, Hit::Title));
        let mut line_y = title_area.bottom() + 10.0 * s;
        line_y += self.paint_find(ui, editor.x + pad, line_y, editor.w - pad * 2.0);
        ui.scene.push_solid(Rect::new(editor.x + pad, line_y, editor.w - pad * 2.0, 1.0 * s), 0.0, r.outline_variant.with_alpha(0.6));
        let foot_h = 34.0 * s;
        let body_area = Rect::new(editor.x + pad, line_y + 14.0 * s, editor.w - pad * 2.0, editor.bottom() - foot_h - line_y - 22.0 * s);
        let bf = self.focus == Focus::Body;
        self.body.paint(body_area, REGULAR, self.letters * s, r.on_surface, t("Start writing…"), bf, ui.theme, ui.text, ui.quads, ui.scene, s);
        self.hits.push((body_area, Hit::Body));
        let words = self.body.text.split_whitespace().count();
        let mut foot = leafy_core::i18n::counted(words, ["word", "words"], ["słowo", "słowa", "słów"]);
        let state = if self.dirty { t("Editing…").to_string() } else { self.status.clone() };
        if !state.is_empty() {
            foot = format!("{foot}  ·  {state}");
        }
        ui::label(ui, &foot, REGULAR, 12.5, editor.x + pad, editor.bottom() - foot_h * 0.5 - 4.0 * s, r.on_surface_variant, editor);
    }

    fn paint_file_editor(&mut self, ui: &mut Ui, editor: Rect, i: usize) {
        let s = ui.scale;
        let r = &ui.theme.roles;
        let pad = 20.0 * s;
        let btn = 40.0 * s;
        let ty = editor.y + 14.0 * s;
        let (name, path, dirty, wrap, lang) = {
            let f = &self.files[i];
            (f.name(), tilde(&f.path), f.dirty(), f.edit.wrap, f.lang)
        };
        // Toolbar: close, wrap, find, and save (filled while there is
        // something to save).
        let mut bx = editor.right() - 14.0 * s - btn;
        let close = Rect::new(bx, ty, btn, btn);
        ui::icon_button(ui, "fclose", close, glyph::X, false, true);
        self.hits.push((close, Hit::CloseFile(i)));
        bx -= btn + 6.0 * s;
        let wr = Rect::new(bx, ty, btn, btn);
        ui::icon_button(ui, "fwrap", wr, WRAP, wrap, true);
        self.hits.push((wr, Hit::Wrap));
        bx -= btn + 6.0 * s;
        let fd = Rect::new(bx, ty, btn, btn);
        ui::icon_button(ui, "ffind", fd, glyph::MAGNIFYING_GLASS, self.find.open, true);
        self.hits.push((fd, Hit::FindToggle));
        let sw = 120.0 * s;
        let save = Rect::new(fd.x - 8.0 * s - sw, ty, sw, btn);
        if dirty {
            ui::pill_button(ui, "fsave", save, Some(FLOPPY), t("Save"), true);
        } else {
            ui::pill_button(ui, "fsave", save, Some(glyph::CHECK), t("Saved"), false);
        }
        self.hits.push((save, Hit::Save));
        let tx = editor.x + pad;
        let tw = save.x - tx - 12.0 * s;
        let title = ui::fit(ui, &name, BOLD, 17.0, tw - if dirty { 16.0 * s } else { 0.0 });
        let end = ui::label(ui, &title, BOLD, 17.0, tx, ty + 12.0 * s, r.on_surface, editor);
        if dirty {
            let dot = 7.0 * s;
            ui.scene.push_solid(Rect::new(end + 8.0 * s, ty + 12.0 * s - dot * 0.5, dot, dot), dot * 0.5, r.primary);
        }
        let p = fit_left(ui, &path, REGULAR, 12.0, tw);
        ui::label(ui, &p, REGULAR, 12.0, tx, ty + 31.0 * s, r.on_surface_variant, editor);
        let mut y = ty + btn + 10.0 * s;
        y += self.paint_find(ui, editor.x + pad, y, editor.w - pad * 2.0);
        ui.scene.push_solid(Rect::new(editor.x + pad, y, editor.w - pad * 2.0, 1.0 * s), 0.0, r.outline_variant.with_alpha(0.6));
        let foot_h = 38.0 * s;
        let body = Rect::new(editor.x + 8.0 * s, y + 8.0 * s, editor.w - 8.0 * s - pad * 0.5, editor.bottom() - foot_h - y - 10.0 * s);
        let focused = self.focus == Focus::Body;
        let (font, px) = if lang.is_prose() { (REGULAR, self.letters * s) } else { (MONO, self.letters * 0.9 * s) };
        self.files[i].edit.paint(body, font, px, r.on_surface, t("Empty file"), focused, ui.theme, ui.text, ui.quads, ui.scene, s);
        self.hits.push((body, Hit::Body));
        // Footer: state on the left, position and format on the right.
        let fy = editor.bottom() - foot_h * 0.5 - 2.0 * s;
        let f = &self.files[i];
        let (line, col) = f.edit.line_col();
        let indent = if f.edit.use_tabs { t("Tabs").to_string() } else { format!("{} {}", t("Spaces:"), f.edit.tab_size) };
        let info = format!("{} {line}, {} {col}  ·  {}  ·  {}  ·  {indent}", t("Ln"), t("Col"), t(lang.name()), if f.crlf { "CRLF" } else { "LF" });
        let iw = ui.text.measure(&info, REGULAR, 12.0 * s);
        ui::label(ui, &info, REGULAR, 12.0, editor.right() - pad - iw, fy, r.on_surface_variant, editor);
        let (status, denied, on_disk, readonly) = (f.status.clone(), f.denied, f.changed_on_disk, f.readonly);
        let mut sx = editor.x + pad;
        let pill_h = 30.0 * s;
        if on_disk {
            let e = ui::label(ui, t("Changed on disk"), BOLD, 12.0, sx, fy, r.error, editor);
            let b = Rect::new(e + 10.0 * s, fy - pill_h * 0.5, 130.0 * s, pill_h);
            ui::pill_button(ui, "freload", b, Some(glyph::ROTATE), t("Reload"), false);
            self.hits.push((b, Hit::Reload));
            sx = b.right() + 12.0 * s;
        }
        if denied && readonly != Some(RO_UTF8) {
            let b = Rect::new(sx, fy - pill_h * 0.5, 220.0 * s, pill_h);
            ui::pill_button(ui, "fadmin", b, Some(FLOPPY), t("Save as administrator"), false);
            self.hits.push((b, Hit::SaveAdmin));
            sx = b.right() + 12.0 * s;
        }
        let msg = if !status.is_empty() { status } else { readonly.map(|m| t(m).to_string()).unwrap_or_default() };
        if !msg.is_empty() {
            let room = editor.right() - pad - iw - 16.0 * s - sx;
            let m = ui::fit(ui, &msg, REGULAR, 12.0, room.max(0.0));
            ui::label(ui, &m, REGULAR, 12.0, sx, fy, r.on_surface_variant, editor);
        }
    }

    fn paint_notes(&mut self, ui: &mut Ui, body: Rect) {
        let s = ui.scale;
        let list_w = (300.0 * s).min(body.w * 0.36);
        let list = Rect::new(body.x, body.y, list_w, body.h);
        let editor = Rect::new(list.right() + 12.0 * s, body.y, body.w - list_w - 12.0 * s, body.h);
        self.paint_list(ui, list);
        ui::pane(ui.scene, ui.theme, editor, leafy_render::Corners::uniform(28.0 * s), ui.theme.card());
        match self.active {
            Active::File(i) if i < self.files.len() => self.paint_file_editor(ui, editor, i),
            _ => self.paint_note_editor(ui, editor),
        }
    }

    fn paint_open(&mut self, ui: &mut Ui, area: Rect) {
        let s = ui.scale;
        let r = &ui.theme.roles;
        let Some(sh) = self.open.as_ref() else { return };
        let p = (sh.opened.elapsed().as_secs_f32() / 0.22).min(1.0);
        let e = 1.0 - (1.0 - p).powi(3);
        let start = ui.scene.cmds.len();
        ui.scene.push_solid(area, 0.0, Color::BLACK.with_alpha(0.32));
        self.hits.push((area, Hit::OpenScrim));
        let w = (640.0 * s).min(area.w - 40.0 * s);
        let row_h = 46.0 * s;
        let rows_shown = sh.rows.len().clamp(1, 9);
        let h = 16.0 * s + 50.0 * s + 10.0 * s + rows_shown as f32 * row_h + 44.0 * s;
        let card = Rect::new(area.x + (area.w - w) * 0.5, area.y + 50.0 * s - 16.0 * s * (1.0 - e), w, h);
        ui.scene.push_shadow_off(card, 10.0 * s, 28.0 * s, Color::BLACK.with_alpha(0.3), 30.0 * s);
        ui::pane(ui.scene, ui.theme, card, leafy_render::Corners::uniform(28.0 * s), r.container_high);
        self.hits.push((card, Hit::OpenCard));
        let field = Rect::new(card.x + 16.0 * s, card.y + 16.0 * s, card.w - 32.0 * s, 50.0 * s);
        let focused = self.focus == Focus::OpenPath;
        let ta = ui::field(ui, "openp", field, FOLDER_OPEN, focused);
        if let Some(sh) = self.open.as_mut() {
            sh.path.paint(ta, MONO, 14.0 * s, r.on_surface, "~/", focused, ui.theme, ui.text, ui.quads, ui.scene, s);
        }
        self.hits.push((field, Hit::OpenField));
        let list = Rect::new(card.x + 10.0 * s, field.bottom() + 10.0 * s, card.w - 20.0 * s, rows_shown as f32 * row_h);
        let Some(sh) = self.open.as_mut() else { return };
        // Keep the selection in view.
        let sel_y = sh.sel as f32 * row_h;
        if sel_y < sh.scroll {
            sh.scroll = sel_y;
        }
        if sel_y + row_h > sh.scroll + list.h {
            sh.scroll = sel_y + row_h - list.h;
        }
        sh.scroll = sh.scroll.clamp(0.0, (sh.rows.len() as f32 * row_h - list.h).max(0.0));
        let (rows, sel, scroll, error) = (sh.rows.clone(), sh.sel, sh.scroll, sh.error.clone());
        if rows.is_empty() {
            let msg = if error.is_empty() { t("Nothing here").to_string() } else { error };
            ui::label(ui, &msg, REGULAR, 13.5, list.x + 14.0 * s, list.y + row_h * 0.5, r.on_surface_variant, list);
        }
        let mut prev_recent = None;
        for (i, row) in rows.iter().enumerate() {
            let y = list.y + i as f32 * row_h - scroll;
            if y + row_h < list.y || y > list.bottom() {
                continue;
            }
            let rr = Rect::new(list.x, y, list.w, row_h - 2.0 * s);
            let hov = ui.hover_mix(&format!("orow:{i}"), rr);
            let on = i == sel;
            if on || hov > 0.01 {
                let c = if on { r.secondary_container } else { r.on_surface.with_alpha(0.07 * hov) };
                ui.scene.push_solid(rr.intersection(list), 14.0 * s, c);
            }
            let is_recent = matches!(row.kind, RowKind::Recent);
            if prev_recent == Some(true) && !is_recent {
                ui.scene.push_solid(Rect::new(list.x + 14.0 * s, y - 1.0 * s, list.w - 28.0 * s, 1.0 * s).intersection(list), 0.0, r.outline_variant.with_alpha(0.5));
            }
            prev_recent = Some(is_recent);
            let gl = match row.kind {
                RowKind::Recent => glyph::HISTORY,
                RowKind::Entry { dir: true } => glyph::FOLDER,
                RowKind::Entry { dir: false } => glyph::FILE,
                RowKind::Create => glyph::PLUS,
            };
            let fg = if on { r.on_secondary_container } else { r.on_surface };
            ui::icon(ui, Rect::new(rr.x + 8.0 * s, rr.y, 28.0 * s, rr.h), gl, 16.0, if on { fg } else { r.primary });
            let label = ui::fit(ui, &row.label, REGULAR, 14.0, rr.w * 0.6);
            let end = ui::label(ui, &label, REGULAR, 14.0, rr.x + 44.0 * s, rr.y + rr.h * 0.5, fg, rr.intersection(list));
            if !row.detail.is_empty() {
                let d = fit_left(ui, &row.detail, REGULAR, 12.0, rr.right() - end - 30.0 * s);
                let dw = ui.text.measure(&d, REGULAR, 12.0 * s);
                ui::label(ui, &d, REGULAR, 12.0, rr.right() - 14.0 * s - dw, rr.y + rr.h * 0.5, r.on_surface_variant, rr.intersection(list));
            }
            self.hits.push((rr.intersection(list), Hit::OpenRow(i)));
        }
        let hint = t("Enter opens  ·  Tab completes  ·  Esc closes");
        ui::label(ui, hint, REGULAR, 12.0, card.x + 24.0 * s, card.bottom() - 22.0 * s, r.on_surface_variant, card);
        ui.scene.fade_from(start, e);
    }

    fn paint_tasks(&mut self, ui: &mut Ui, body: Rect) {
        let s = ui.scale;
        let r = &ui.theme.roles;
        let w = body.w.min(760.0 * s);
        let col = Rect::new(body.x + (body.w - w) * 0.5, body.y, w, body.h);
        let input = Rect::new(col.x, col.y, col.w - 56.0 * s, 48.0 * s);
        let add = Rect::new(input.right() + 8.0 * s, col.y, 48.0 * s, 48.0 * s);
        let focused = self.focus == Focus::TaskInput;
        let area = ui::field(ui, "taskin", input, glyph::PLUS, focused);
        self.task_input.paint(area, REGULAR, 15.0 * s, r.on_surface, t("Add a task"), focused, ui.theme, ui.text, ui.quads, ui.scene, s);
        self.hits.push((input, Hit::TaskInput));
        let hov = ui.hover_mix("taskadd", add);
        let k = ui.press_scale("taskadd", add);
        let d = ui::scaled(add, k);
        ui::pane(ui.scene, ui.theme, d, leafy_render::Corners::uniform(d.h * 0.3), r.primary.mix(r.on_primary, hov * 0.12));
        ui::icon(ui, d, glyph::PLUS, 20.0, r.on_primary);
        self.hits.push((add, Hit::TaskAdd));

        let list = Rect::new(col.x, input.bottom() + 18.0 * s, col.w, col.bottom() - input.bottom() - 18.0 * s);
        let order = self.tasks.ordered();
        let open: Vec<usize> = order.iter().copied().filter(|&i| !self.tasks.tasks[i].done).collect();
        let done: Vec<usize> = order.iter().copied().filter(|&i| self.tasks.tasks[i].done).collect();
        let row_h = 56.0 * s;
        let gap = 3.0 * s;
        let head_h = 40.0 * s;
        let total = head_h + open.len() as f32 * (row_h + gap) + if done.is_empty() { 0.0 } else { head_h + 12.0 * s + if self.show_done { done.len() as f32 * (row_h + gap) } else { 0.0 } };
        self.task_scroll = self.task_scroll.clamp(0.0, (total - list.h).max(0.0));
        let mut y = list.y - self.task_scroll;
        let head = format!("{}  ·  {}", t("To do"), open.len());
        ui::label(ui, &head, BOLD, 13.0, list.x + 6.0 * s, y + head_h * 0.5, r.primary, list);
        y += head_h;
        if open.is_empty() {
            let msg = if self.tasks.tasks.is_empty() { t("Nothing to do. Add your first task above.") } else { t("All done!") };
            ui::label(ui, msg, REGULAR, 14.0, list.x + 6.0 * s, y + row_h * 0.4, r.on_surface_variant, list);
            y += row_h * 0.8;
        }
        for (n, &i) in open.iter().enumerate() {
            self.task_row(ui, list, Rect::new(list.x, y, list.w, row_h), i, n, open.len());
            y += row_h + gap;
        }
        if !done.is_empty() {
            y += 12.0 * s;
            let header = Rect::new(list.x, y, list.w * 0.6, head_h);
            let caret = if self.show_done { glyph::CARET_UP } else { glyph::CARET_RIGHT };
            ui::icon(ui, Rect::new(list.x, y, 22.0 * s, head_h), caret, 13.0, r.on_surface_variant);
            let label = format!("{}  ·  {}", t("Completed"), done.len());
            ui::label(ui, &label, BOLD, 13.0, list.x + 26.0 * s, y + head_h * 0.5, r.on_surface_variant, list);
            self.hits.push((header.intersection(list), Hit::DoneHeader));
            let clear = Rect::new(list.right() - 150.0 * s, y + 4.0 * s, 150.0 * s, head_h - 8.0 * s);
            ui::pill_button(ui, "cleardone", clear, Some(glyph::TRASH), t("Clear"), false);
            self.hits.push((clear.intersection(list), Hit::ClearDone));
            y += head_h;
            if self.show_done {
                for (n, &i) in done.iter().enumerate() {
                    self.task_row(ui, list, Rect::new(list.x, y, list.w, row_h), i, n, done.len());
                    y += row_h + gap;
                }
            }
        }
    }

    fn task_row(&mut self, ui: &mut Ui, clip: Rect, row: Rect, i: usize, n: usize, count: usize) {
        if row.bottom() < clip.y || row.y > clip.bottom() {
            return;
        }
        let s = ui.scale;
        let r = &ui.theme.roles;
        let task = self.tasks.tasks[i].clone();
        let id = format!("task:{i}");
        let hov = ui.hover_mix(&id, row);
        let c = ui::row_corners(n, count, 22.0 * s, 7.0 * s);
        let bg = ui.theme.card().mix(r.container_highest, hov * 0.8);
        ui::pane(ui.scene, ui.theme, row, c, bg);
        let cb = Rect::new(row.x + 16.0 * s, row.y + (row.h - 24.0 * s) * 0.5, 24.0 * s, 24.0 * s);
        ui::checkbox(ui, &format!("{id}:cb"), cb, task.done);
        self.hits.push((Rect::new(row.x, row.y, 56.0 * s, row.h).intersection(clip), Hit::TaskCheck(i)));
        let pr = Rect::new(row.right() - 96.0 * s, row.y + (row.h - 36.0 * s) * 0.5, 36.0 * s, 36.0 * s);
        let del = Rect::new(row.right() - 50.0 * s, pr.y, 36.0 * s, 36.0 * s);
        let flag = match task.priority {
            2 => r.error,
            1 => r.tertiary,
            _ => r.outline,
        };
        let ph = ui.hover_mix(&format!("{id}:pr"), pr);
        ui.scene.push_solid(pr, pr.h * 0.5, r.on_surface.with_alpha(0.08 * ph));
        ui::icon(ui, pr, glyph::FLAG, 16.0, flag);
        self.hits.push((pr.intersection(clip), Hit::TaskPriority(i)));
        if hov > 0.01 {
            let dh = ui.hover_mix(&format!("{id}:del"), del);
            ui.scene.push_solid(del, del.h * 0.5, r.error.with_alpha(0.14 * dh));
            ui::icon(ui, del, glyph::TRASH, 16.0, r.error.with_alpha(hov));
            self.hits.push((del.intersection(clip), Hit::TaskDelete(i)));
        }
        let text_r = Rect::new(cb.right() + 16.0 * s, row.y, pr.x - cb.right() - 24.0 * s, row.h);
        if self.focus == Focus::TaskEdit(i) {
            let area = Rect::new(text_r.x, row.y + (row.h - 24.0 * s) * 0.5, text_r.w, 24.0 * s);
            ui.scene.push_solid(Rect::new(area.x - 8.0 * s, area.y - 6.0 * s, area.w + 16.0 * s, area.h + 12.0 * s), 10.0 * s, r.container_highest);
            self.task_edit.paint(area, REGULAR, 15.0 * s, r.on_surface, "", true, ui.theme, ui.text, ui.quads, ui.scene, s);
        } else {
            let fg = if task.done { r.on_surface_variant } else { r.on_surface };
            let shown = ui::fit(ui, &task.title, REGULAR, 15.0, text_r.w);
            let end = ui::label(ui, &shown, REGULAR, 15.0, text_r.x, row.y + row.h * 0.5, fg, text_r);
            if task.done {
                ui.scene.push_solid(Rect::new(text_r.x, row.y + row.h * 0.5 - 0.75 * s, end - text_r.x, 1.5 * s), 0.0, fg.with_alpha(0.8));
            }
        }
        self.hits.push((text_r.intersection(clip), Hit::TaskText(i)));
    }
}

/// A grouped list row: dynamic corners, the picked one a pill-ended card.
#[allow(clippy::too_many_arguments)]
fn list_row(ui: &mut Ui, id: &str, row: Rect, n: usize, count: usize, picked: bool, big: f32, small: f32) -> Rect {
    let r = &ui.theme.roles;
    let hov = ui.hover_mix(id, row);
    let k = ui.press_scale(id, row);
    let d = ui::scaled(row, 1.0 - (1.0 - k) * 0.4);
    let pick = ui.fx.mix(&format!("{id}:on"), if picked { 1.0 } else { 0.0 });
    let mut c = ui::row_corners(n, count, big, small);
    let full = 26.0 * ui.scale;
    for v in [&mut c.tl, &mut c.tr, &mut c.br, &mut c.bl] {
        *v += (full - *v) * pick;
    }
    let bg = ui.theme.card().mix(r.secondary_container, pick).mix(r.container_highest, hov * (1.0 - pick) * 0.8);
    ui::pane(ui.scene, ui.theme, d, c, bg);
    d
}

impl App for Notes {
    fn app_id(&self) -> &'static str {
        "leafy-notes"
    }

    fn title(&self) -> String {
        match (self.tab, self.active) {
            (Tab::Tasks, _) => t("Tasks").to_string(),
            (_, Active::File(i)) if i < self.files.len() => {
                let f = &self.files[i];
                format!("{}{} — {}", if f.dirty() { "● " } else { "" }, f.name(), t("Notes"))
            }
            _ => t("Notes").to_string(),
        }
    }

    fn size(&self) -> (u32, u32) {
        (1000, 660)
    }

    fn min_size(&self) -> (u32, u32) {
        (600, 420)
    }

    fn paint(&mut self, ui: &mut Ui, area: Rect) {
        self.hits.clear();
        let s = ui.scale;
        let pad = 16.0 * s;
        let r = &ui.theme.roles;
        let seg = Rect::new(area.x + pad, area.y + pad, (320.0 * s).min(area.w * 0.42), 44.0 * s);
        let picked = if self.tab == Tab::Notes { 0 } else { 1 };
        let segs = ui::segmented(ui, "tabs", seg, &[(t("Notes"), glyph::NOTE), (t("Tasks"), glyph::LIST_CHECKS)], picked);
        self.hits.push((segs[0], Hit::Tab(Tab::Notes)));
        self.hits.push((segs[1], Hit::Tab(Tab::Tasks)));
        if self.tab == Tab::Notes {
            let new = Rect::new(area.right() - pad - 150.0 * s, seg.y, 150.0 * s, 44.0 * s);
            ui::pill_button(ui, "new", new, Some(glyph::PLUS), t("New note"), true);
            self.hits.push((new, Hit::New));
            let open = Rect::new(new.x - 10.0 * s - 44.0 * s, seg.y, 44.0 * s, 44.0 * s);
            ui::icon_button(ui, "open", open, FOLDER_OPEN, self.open.is_some(), true);
            self.hits.push((open, Hit::Open));
            let sw = (260.0 * s).min(open.x - seg.right() - 24.0 * s);
            if sw > 120.0 * s {
                let search = Rect::new(open.x - 10.0 * s - sw, seg.y, sw, 44.0 * s);
                let f = self.focus == Focus::Search;
                let ta = ui::field(ui, "search", search, glyph::MAGNIFYING_GLASS, f);
                self.search.paint(ta, REGULAR, 14.0 * s, r.on_surface, t("Search notes"), f, ui.theme, ui.text, ui.quads, ui.scene, s);
                self.hits.push((search, Hit::Search));
            }
        } else {
            let done = self.tasks.done_count();
            let total = self.tasks.tasks.len();
            if total > 0 {
                let label = format!("{done} / {total}");
                let w = ui.text.measure(&label, BOLD, 14.0 * s);
                ui::label(ui, &label, BOLD, 14.0, area.right() - pad - w, seg.y + seg.h * 0.5, r.on_surface_variant, area);
                let bar = Rect::new(area.right() - pad - 120.0 * s, seg.bottom() - 6.0 * s, 120.0 * s, 4.0 * s);
                ui.scene.push_solid(bar, 2.0 * s, r.outline_variant.with_alpha(0.5));
                let frac = done as f32 / total as f32;
                ui.scene.push_solid(Rect::new(bar.x, bar.y, bar.w * frac, bar.h), 2.0 * s, r.primary);
            }
        }
        let body = Rect::new(area.x + pad, seg.bottom() + 14.0 * s, area.w - pad * 2.0, area.bottom() - seg.bottom() - 14.0 * s - pad);
        match self.tab {
            Tab::Notes => self.paint_notes(ui, body),
            Tab::Tasks => self.paint_tasks(ui, body),
        }
        if self.open.is_some() {
            self.paint_open(ui, area);
        }
    }

    fn event(&mut self, cx: &mut Cx, _area: Rect, ev: &Ev) {
        match ev {
            Ev::Down { x, y, button } if *button == BTN_LEFT => self.click(cx, *x, *y),
            Ev::Move(x, y) => {
                if let Some(f) = self.selecting {
                    let text = &*cx.text;
                    if let Some(field) = self.field(f) {
                        if field.drag(text, *x, *y) {
                            cx.redraw();
                        }
                    }
                }
                let over_text = self.hits.iter().rev().find(|(r, _)| r.contains(*x, *y)).is_some_and(|(_, h)| {
                    matches!(h, Hit::Title | Hit::Body | Hit::Search | Hit::TaskInput | Hit::FindField | Hit::ReplaceField | Hit::OpenField)
                });
                cx.cursor = if over_text { Cursor::Text } else { Cursor::Default };
            }
            Ev::Up { .. } => {
                if let Some(f) = self.selecting.take() {
                    if let Some(field) = self.field(f) {
                        field.release();
                    }
                }
            }
            Ev::Scroll { x, y, dx, dy } => {
                let step = 48.0 * cx.scale;
                let (dx, dy) = if cx.shift && *dx == 0.0 { (*dy, 0.0) } else { (*dx, *dy) };
                if let Some(sh) = self.open.as_mut() {
                    let n = sh.rows.len();
                    if n > 0 {
                        // The wheel walks the selection; the list follows.
                        self.sel_acc += dy / crate::glide::WHEEL;
                        let steps = (self.sel_acc * 1.02) as i64;
                        self.sel_acc -= steps as f32;
                        sh.sel = (sh.sel as i64 + steps).clamp(0, n as i64 - 1) as usize;
                    }
                    cx.redraw();
                    return;
                }
                let in_body = self.hits.iter().any(|(r, h)| *h == Hit::Body && r.contains(*x, *y));
                if self.tab == Tab::Tasks {
                    self.task_scroll = (self.task_scroll + dy * step).max(0.0);
                } else if in_body {
                    let d = self.doc_mut();
                    d.scroll_by(dy * step);
                    d.scroll_x_by(dx * step);
                } else {
                    self.list_scroll = (self.list_scroll + dy * step).max(0.0);
                }
                cx.redraw();
            }
            Ev::Key(k) => self.key(cx, k),
            _ => {}
        }
    }

    fn animating(&self) -> bool {
        self.open.as_ref().is_some_and(|s| s.opened.elapsed() < Duration::from_millis(260))
    }

    fn wakeup(&self) -> Option<Duration> {
        (self.dirty || self.admin.is_some()).then_some(Duration::from_millis(250))
    }

    fn wake_fd(&self) -> Option<std::os::fd::RawFd> {
        use std::os::fd::AsRawFd;
        self.listener.as_ref().map(|l| l.as_raw_fd())
    }

    fn poll(&mut self) -> bool {
        let mut redraw = false;
        // Files handed over by another launch.
        let mut incoming = Vec::new();
        if let Some(l) = &self.listener {
            while let Ok((mut stream, _)) = l.accept() {
                let _ = stream.set_nonblocking(false);
                let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
                let mut s = String::new();
                let _ = stream.read_to_string(&mut s);
                incoming.extend(s.lines().map(str::to_string));
            }
        }
        if !incoming.is_empty() {
            for line in incoming {
                match line.as_str() {
                    "tasks" => {
                        self.tab = Tab::Tasks;
                        self.focus = Focus::TaskInput;
                    }
                    "notes" => self.tab = Tab::Notes,
                    p if !p.is_empty() => self.open_file(PathBuf::from(p)),
                    _ => {}
                }
            }
            crate::app::session_request("window focus:leafy-notes");
            redraw = true;
        }
        if let Some((path, rx)) = &self.admin {
            if let Ok(res) = rx.try_recv() {
                let path = path.clone();
                self.admin = None;
                if let Some(f) = self.files.iter_mut().find(|f| f.path == path) {
                    match res {
                        Ok(()) => {
                            f.saved = f.edit.version;
                            f.denied = false;
                            f.readonly = None;
                            f.status = t("Saved as administrator").to_string();
                            f.mtime = std::fs::metadata(&f.path).and_then(|m| m.modified()).ok();
                            let _ = std::fs::remove_file(recovery_file(&f.path));
                        }
                        Err(e) => f.status = e,
                    }
                }
                redraw = true;
            }
        }
        // Save notes once typing has paused.
        if self.dirty && self.last_edit.elapsed() >= Duration::from_millis(700) {
            self.save_now();
            redraw = true;
        }
        if !self.files.is_empty() && self.last_disk_check.elapsed() >= Duration::from_millis(900) {
            self.last_disk_check = Instant::now();
            redraw |= self.check_disk();
        }
        redraw
    }

    fn closing(&mut self) {
        self.commit_task_edit();
        self.save_now();
        // Unsaved files survive as recovery copies, offered at next open.
        for f in &self.files {
            if f.dirty() {
                let _ = std::fs::create_dir_all(recovery_dir());
                let _ = std::fs::write(recovery_file(&f.path), format!("{}\n{}", f.path.display(), f.edit.text));
            }
        }
        let _ = std::fs::remove_file(socket_path());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn indent_style_guesses() {
        assert_eq!(indent_style("a\n  b\n  c\n    d\n"), (false, 2));
        assert_eq!(indent_style("a\n    b\n        c\n"), (false, 4));
        assert_eq!(indent_style("a\n\tb\n\tc\n"), (true, 4));
    }

    #[test]
    fn paths_expand_and_shorten() {
        let h = home();
        assert_eq!(expand("~/x/y"), h.join("x/y"));
        assert_eq!(tilde(&h.join(".config/hypr")), "~/.config/hypr");
        assert_ne!(recovery_file(Path::new("/a")), recovery_file(Path::new("/b")));
    }
}
