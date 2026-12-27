//! Files on the desktop, as on Windows: what is in the Desktop folder, plus
//! the home folder and the Trash, on a grid that remembers its places
//! (`desktop-icons` in the config folder).
//!
//! The icons themselves are a picture the compositor lays between the
//! wallpaper and the windows (`paint`, drawn again only when `rev` moves);
//! what follows the pointer (the selection frame, dragged icons) is in
//! the shell's scene (`paint_over`).

use std::collections::{BTreeSet, HashMap};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant};

use leafy_apps::files::{self, Clip, Job, JobDone, Undo};
use leafy_core::{i18n::t, theme::Theme, Color};
use leafy_render::{
    scene::{Corners, Scene},
    text::{TextEngine, TextQuad},
    Rect,
};

use crate::{drawer::MenuItem, iconcache::IconCache, iconfont};

/// Of a cell, beside and under the icon.
const CELL_W: f32 = 48.0;
const CELL_H: f32 = 56.0;
const ICON: f32 = 56.0;
const LABEL_PX: f32 = 12.5;
const DOUBLE: Duration = Duration::from_millis(450);
/// Folders with more than this are for the file manager.
const MOST: usize = 400;

pub fn dir() -> PathBuf {
    leafy_core::paths::user_dir("DESKTOP", "Desktop")
}

fn places_file() -> PathBuf {
    leafy_core::paths::config_dir().join("desktop-icons")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Home,
    Trash,
    Folder,
    File,
    /// A shortcut that may be started (it has the "executable" mark).
    Launcher,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    /// The file's name, or `:home`, `:trash`.
    pub name: String,
    pub path: PathBuf,
    pub label: String,
    pub kind: Kind,
    /// For the icon cache; empty: a glyph.
    icon: String,
    cell: (u16, u16),
}

impl Item {
    pub fn is_file(&self) -> bool {
        !matches!(self.kind, Kind::Home | Kind::Trash)
    }
}

#[derive(Debug, PartialEq)]
pub enum Out {
    None,
    /// Something changed, nothing to do.
    Handled,
    Open(PathBuf, Kind),
    /// The menu of the selection, or of the desktop itself.
    Menu(Vec<MenuItem>),
    /// The dragged files are over a window now: the compositor's drag.
    DragOut(Vec<PathBuf>),
}

struct Press {
    at: Instant,
    x: f32,
    y: f32,
    item: Option<usize>,
    /// Ctrl: what was selected stays.
    base: BTreeSet<String>,
    moved: bool,
    ctrl: bool,
    was_on: bool,
}

#[derive(Default)]
pub struct Desk {
    pub items: Vec<Item>,
    pub sel: BTreeSet<String>,
    /// Counts what changes the picture.
    pub rev: u64,
    /// Names with their endings (`.txt`).
    pub full_names: bool,
    /// Icons as apps have them: from the pack, on a plate.
    pub pack: bool,
    /// Of the icons, 1: `ICON`.
    pub size: f32,
    laid: f32,
    /// The plates are the compositor's glass; the icons that have one.
    pub glass: bool,
    plated: std::cell::RefCell<std::collections::HashSet<String>>,
    /// The keys go here: the desktop was clicked last.
    pub focus: bool,
    /// A new name being typed.
    pub rename: Option<(String, String)>,
    undo: Vec<Undo>,
    press: Option<Press>,
    at: (f32, f32),
    hover: Option<usize>,
    last: Option<(String, Instant)>,
    area: Rect,
    scale: f32,
    dir: PathBuf,
    watch: Option<OwnedFd>,
    places: HashMap<String, (u16, u16)>,
    jobs: Vec<Receiver<JobDone>>,
    errors: Vec<String>,
    /// Paste comes from here in tests.
    clip: Clip,
}

/// What icon packs call this kind of thing.
fn pack_name(item: &Item) -> &'static str {
    match item.kind {
        Kind::Folder => "folder",
        Kind::Home => "user-home",
        Kind::Trash => "user-trash",
        _ => match item.name.rsplit_once('.').map(|e| e.1.to_ascii_lowercase()).as_deref().unwrap_or("") {
            "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "avif" | "svg" | "xcf" | "kra" => "image-x-generic",
            "mp3" | "flac" | "ogg" | "opus" | "wav" | "m4a" => "audio-x-generic",
            "mp4" | "mkv" | "webm" | "mov" | "avi" => "video-x-generic",
            "zip" | "tar" | "gz" | "xz" | "zst" | "7z" | "rar" => "package-x-generic",
            "pdf" => "application-pdf",
            "doc" | "docx" | "odt" => "x-office-document",
            "xls" | "xlsx" | "ods" | "csv" => "x-office-spreadsheet",
            "ppt" | "pptx" | "odp" => "x-office-presentation",
            "sh" | "py" | "rs" | "js" | "fish" => "text-x-script",
            _ => "text-x-generic",
        },
    }
}

fn watch(dir: &Path) -> Option<OwnedFd> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(dir.as_os_str().as_bytes()).ok()?;
    // SAFETY: plain libc calls; the descriptor is owned right away.
    unsafe {
        let fd = libc::inotify_init1(libc::IN_CLOEXEC | libc::IN_NONBLOCK);
        let fd = (fd >= 0).then(|| OwnedFd::from_raw_fd(fd))?;
        let what = libc::IN_CREATE | libc::IN_DELETE | libc::IN_MOVE | libc::IN_ATTRIB | libc::IN_CLOSE_WRITE;
        (libc::inotify_add_watch(fd.as_raw_fd(), path.as_ptr(), what) >= 0).then_some(fd)
    }
}

/// Whether the folder changed since the last look.
fn changed(fd: &OwnedFd) -> bool {
    let mut buf = [0u8; 4096];
    let mut any = false;
    // SAFETY: reads into our own buffer.
    while unsafe { libc::read(fd.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) } > 0 {
        any = true;
    }
    any
}

fn item_of(path: PathBuf) -> Option<Item> {
    use std::os::unix::fs::PermissionsExt;
    let name = path.file_name()?.to_string_lossy().into_owned();
    if name.starts_with('.') || name.ends_with('~') || name.ends_with(".part") {
        return None;
    }
    let meta = std::fs::metadata(&path).ok();
    let mut item = Item { label: name.clone(), kind: Kind::File, icon: String::new(), cell: (0, 0), path, name };
    if meta.as_ref().is_some_and(|m| m.is_dir()) {
        item.kind = Kind::Folder;
        return Some(item);
    }
    let ext = item.name.rsplit_once('.').map(|e| e.1.to_ascii_lowercase()).unwrap_or_default();
    match ext.as_str() {
        // A name and an icon of its own only once it may run: a downloaded
        // one can't pass for a document.
        "desktop" if meta.is_some_and(|m| m.permissions().mode() & 0o111 != 0) => {
            if let Some(app) = crate::apps::from_file(&item.path) {
                item.label = app.name;
                item.icon = app.icon;
                item.kind = Kind::Launcher;
            }
        }
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "avif" | "mp4" | "mkv" | "webm" | "mov" => {
            item.icon = format!("{}{}", crate::iconcache::COVER, item.path.display());
        }
        _ => {}
    }
    Some(item)
}

impl Desk {
    pub fn is_pressed(&self) -> bool {
        self.press.is_some()
    }

    pub fn is_dragging(&self) -> bool {
        self.press.as_ref().is_some_and(|p| p.moved)
    }

    fn touch(&mut self) {
        self.rev += 1;
    }

    fn grid(&self) -> (u16, u16) {
        (((self.area.w / (self.cell().0)) as u16).max(1), ((self.area.h / (self.cell().1)) as u16).max(1))
    }

    fn icon(&self) -> f32 {
        ICON * self.size * self.scale
    }

    /// A cell's size; names need some width under small icons too.
    fn cell(&self) -> (f32, f32) {
        let i = self.icon();
        ((i + CELL_W * self.scale).max(88.0 * self.scale), i + CELL_H * self.scale)
    }

    fn cell_rect(&self, c: (u16, u16)) -> Rect {
        Rect::new(self.area.x + c.0 as f32 * self.cell().0, self.area.y + c.1 as f32 * self.cell().1, self.cell().0, self.cell().1)
    }

    /// The part of a cell that is the icon with its name.
    fn body(&self, i: usize) -> Rect {
        let r = self.cell_rect(self.items[i].cell);
        let g = 3.0 * self.scale;
        Rect::new(r.x + g, r.y + g, r.w - 2.0 * g, r.h - 2.0 * g)
    }

    pub fn item_at(&self, x: f32, y: f32) -> Option<usize> {
        (0..self.items.len()).find(|i| self.body(*i).contains(x, y))
    }

    /// Read the folder again and give everything its place.
    fn read(&mut self) {
        let mut list: Vec<Item> = std::fs::read_dir(&self.dir).into_iter().flatten().flatten().filter_map(|e| item_of(e.path())).take(MOST).collect();
        list.sort_by_cached_key(|i| (i.kind != Kind::Folder, i.label.to_lowercase()));
        let special = |name: &str, label: &str, kind, path| Item { name: name.into(), path, label: t(label).into(), kind, icon: String::new(), cell: (0, 0) };
        let mut items = vec![
            special(":home", "Home folder", Kind::Home, leafy_core::paths::home()),
            special(":trash", "Trash", Kind::Trash, leafy_core::fsio::home_trash().join("files")),
        ];
        items.extend(list);
        self.items = items;
        self.sel.retain(|n| self.items.iter().any(|i| i.name == *n));
        self.place();
    }

    /// Remembered places first, the rest in the free ones, column by column.
    fn place(&mut self) {
        let (cols, rows) = self.grid();
        let mut taken: BTreeSet<(u16, u16)> = BTreeSet::new();
        let mut left = Vec::new();
        for i in 0..self.items.len() {
            match self.places.get(&self.items[i].name).filter(|c| c.0 < cols && c.1 < rows) {
                Some(c) if taken.insert(*c) => self.items[i].cell = *c,
                _ => left.push(i),
            }
        }
        let mut free = (0..cols).flat_map(|c| (0..rows).map(move |r| (c, r))).filter(|c| !taken.contains(c)).collect::<Vec<_>>().into_iter();
        // What doesn't fit waits outside the screen, as in a full folder.
        for (k, i) in left.into_iter().enumerate() {
            self.items[i].cell = free.next().unwrap_or((cols + 1 + (k as u16 / rows), k as u16 % rows));
        }
        self.hover = None;
        self.touch();
    }

    /// Only places chosen by hand are kept.
    fn save_places(&self) {
        let mut lines: Vec<String> = self.places.iter().map(|(n, c)| format!("{}\t{}\t{}\n", c.0, c.1, n)).collect();
        lines.sort();
        if !cfg!(test) {
            let _ = leafy_core::fsio::save(&places_file(), lines.concat().as_bytes());
        }
    }

    fn load_places(&mut self) {
        let text = if cfg!(test) { String::new() } else { std::fs::read_to_string(places_file()).unwrap_or_default() };
        self.places = text
            .lines()
            .filter_map(|l| {
                let mut p = l.splitn(3, '\t');
                let c = (p.next()?.parse().ok()?, p.next()?.parse().ok()?);
                Some((p.next()?.to_string(), c))
            })
            .collect();
    }

    /// Once a frame. `true` when the picture changed.
    pub fn tick(&mut self, on: bool, area: Rect, scale: f32) -> bool {
        if !on {
            if self.watch.is_some() || !self.items.is_empty() {
                *self = Desk { rev: self.rev + 1, full_names: self.full_names, size: self.size, ..Default::default() };
                return true;
            }
            return false;
        }
        let rev = self.rev;
        if self.items.is_empty() {
            if self.dir.as_os_str().is_empty() {
                self.dir = dir();
            }
            let _ = std::fs::create_dir_all(&self.dir);
            self.watch = watch(&self.dir);
            self.load_places();
            (self.area, self.scale, self.laid) = (area, scale, self.size);
            self.read();
        } else if (area, scale, self.size) != (self.area, self.scale, self.laid) {
            (self.area, self.scale, self.laid) = (area, scale, self.size);
            self.place();
        }
        let undo = &mut self.undo;
        let (mut errors, mut done) = (Vec::new(), false);
        self.jobs.retain(|j| match j.try_recv() {
            Ok(d) => {
                done = true;
                if d.undo.is_none() && d.sound.is_none() && !d.status.is_empty() {
                    errors.push(d.status);
                }
                undo.extend(d.undo);
                false
            }
            Err(e) => e == std::sync::mpsc::TryRecvError::Empty,
        });
        self.errors.append(&mut errors);
        if self.watch.as_ref().is_some_and(changed) || (done && self.watch.is_none()) {
            self.read();
        }
        self.rev != rev
    }

    /// A job runs: look again soon.
    pub fn is_busy(&self) -> bool {
        !self.jobs.is_empty()
    }

    /// What went wrong, to be told.
    pub fn take_errors(&mut self) -> Vec<String> {
        std::mem::take(&mut self.errors)
    }

    fn start(&mut self, job: Job) {
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let _ = tx.send(job.run());
        });
        self.jobs.push(rx);
    }

    /// The name under an icon: without the ending, unless asked for.
    fn shown<'a>(&self, item: &'a Item) -> &'a str {
        match item.label.rsplit_once('.') {
            Some((stem, ext)) if !self.full_names && item.kind == Kind::File && !stem.is_empty() && (1..=8).contains(&ext.len()) && ext.bytes().all(|b| b.is_ascii_alphanumeric()) => stem,
            _ => &item.label,
        }
    }

    fn picked(&self) -> Vec<&Item> {
        self.items.iter().filter(|i| self.sel.contains(&i.name)).collect()
    }

    pub fn picked_files(&self) -> Vec<PathBuf> {
        self.picked().into_iter().filter(|i| i.is_file()).map(|i| i.path.clone()).collect()
    }

    fn select(&mut self, sel: BTreeSet<String>) {
        if self.sel != sel {
            self.sel = sel;
            self.touch();
        }
    }

    /// The pointer went elsewhere.
    pub fn blur(&mut self) {
        self.commit_rename();
        self.focus = false;
        self.select(BTreeSet::new());
    }

    pub fn press(&mut self, x: f32, y: f32, right: bool, ctrl: bool, now: Instant) -> Out {
        self.commit_rename();
        self.focus = true;
        self.at = (x, y);
        let item = self.item_at(x, y);
        let name = item.map(|i| self.items[i].name.clone());
        let was_on = name.as_ref().is_some_and(|n| self.sel.contains(n));
        let mut sel = if ctrl || was_on { self.sel.clone() } else { BTreeSet::new() };
        sel.extend(name.clone());
        let base = if ctrl { self.sel.clone() } else { BTreeSet::new() };
        self.select(sel);
        if right {
            return Out::Menu(self.menu());
        }
        if let Some(n) = name.filter(|_| !ctrl) {
            if self.last.take().is_some_and(|(l, at)| l == n && now.duration_since(at) < DOUBLE) {
                let i = &self.items[item.unwrap_or_default()];
                return Out::Open(i.path.clone(), i.kind);
            }
            self.last = Some((n, now));
        }
        self.press = Some(Press { at: now, x, y, item, base, moved: false, ctrl, was_on });
        Out::Handled
    }

    /// A finger or pen held still opens the menu.
    pub fn held(&mut self, now: Instant) -> Out {
        if self.press.as_ref().is_some_and(|p| !p.moved && now.duration_since(p.at) >= crate::home::LONG_PRESS) {
            self.press = None;
            return Out::Menu(self.menu());
        }
        Out::None
    }

    /// Something was opened: a window comes over the icon.
    pub fn unhover(&mut self) {
        self.hover = None;
    }

    /// `over`: a window is under the pointer.
    pub fn motion(&mut self, x: f32, y: f32, over: bool) -> Out {
        self.at = (x, y);
        let slop = 7.0 * self.scale;
        let Some(p) = &mut self.press else {
            self.hover = if over { None } else { self.item_at(x, y) };
            return Out::None;
        };
        self.hover = None;
        if !p.moved && (x - p.x).hypot(y - p.y) < slop {
            return Out::Handled;
        }
        p.moved = true;
        self.last = None;
        if p.item.is_some() {
            if over {
                let files = self.picked_files();
                if !files.is_empty() {
                    self.press = None;
                    return Out::DragOut(files);
                }
            }
            return Out::Handled;
        }
        let (band, mut sel) = (Rect::new(p.x.min(x), p.y.min(y), (p.x - x).abs(), (p.y - y).abs()), p.base.clone());
        for i in 0..self.items.len() {
            let b = self.body(i);
            if b.x < band.right() && b.right() > band.x && b.y < band.bottom() && b.bottom() > band.y {
                sel.insert(self.items[i].name.clone());
            }
        }
        self.select(sel);
        Out::Handled
    }

    pub fn release(&mut self, x: f32, y: f32) {
        let Some(p) = self.press.take() else { return };
        let Some(item) = p.item.filter(|i| *i < self.items.len()) else { return };
        if !p.moved {
            let name = self.items[item].name.clone();
            // A click on one of many picks it; with Ctrl it lets it go.
            let sel = match (p.ctrl, p.was_on) {
                (true, true) => self.sel.iter().filter(|n| **n != name).cloned().collect(),
                (true, false) => return,
                _ => BTreeSet::from([name]),
            };
            self.select(sel);
            return;
        }
        if let Some(on) = self.item_at(x, y).filter(|i| !self.sel.contains(&self.items[*i].name)) {
            let (kind, path) = (self.items[on].kind, self.items[on].path.clone());
            match kind {
                Kind::Trash => return self.trash(),
                Kind::Folder | Kind::Home => {
                    let sources = self.picked_files();
                    if !sources.is_empty() {
                        self.start(Job::Paste { sources, cut: true, dir: path });
                    }
                    return;
                }
                _ => {}
            }
        }
        self.arrange(item, x - p.x, y - p.y);
    }

    /// Put the selection down, moved by (`dx`, `dy`); whatever is in the way
    /// goes to the nearest free place.
    fn arrange(&mut self, _held: usize, dx: f32, dy: f32) {
        let (cols, rows) = self.grid();
        let (dc, dr) = ((dx / (self.cell().0)).round() as i32, (dy / (self.cell().1)).round() as i32);
        if (dc, dr) == (0, 0) {
            return;
        }
        let moving: Vec<usize> = (0..self.items.len()).filter(|i| self.sel.contains(&self.items[*i].name)).collect();
        // Everything keeps the place it is at now, not only what moved.
        let mut taken: BTreeSet<(u16, u16)> = (0..self.items.len()).filter(|i| !moving.contains(i)).map(|i| self.items[i].cell).collect();
        for i in moving {
            let c = self.items[i].cell;
            let want = ((c.0 as i32 + dc).clamp(0, cols as i32 - 1), (c.1 as i32 + dr).clamp(0, rows as i32 - 1));
            let near = (0..cols).flat_map(|c| (0..rows).map(move |r| (c, r))).filter(|c| !taken.contains(c)).min_by_key(|c| (c.0 as i32 - want.0).pow(2) + (c.1 as i32 - want.1).pow(2));
            self.items[i].cell = near.unwrap_or(c);
            taken.insert(self.items[i].cell);
        }
        self.places = self.items.iter().filter(|i| i.cell.0 < cols).map(|i| (i.name.clone(), i.cell)).collect();
        self.save_places();
        self.touch();
    }

    /// Files let go over the desktop from a window.
    pub fn dropped(&mut self, sources: Vec<PathBuf>, x: f32, y: f32, copy: bool) {
        let to = self.item_at(x, y).map(|i| &self.items[i]).filter(|i| matches!(i.kind, Kind::Folder | Kind::Home | Kind::Trash));
        if to.is_some_and(|i| i.kind == Kind::Trash) {
            return self.start(Job::Trash { items: sources });
        }
        let dir = to.map_or(self.dir.clone(), |i| i.path.clone());
        self.start(Job::Paste { sources, cut: !copy, dir });
    }

    fn trash(&mut self) {
        let items = self.picked_files();
        if !items.is_empty() {
            self.start(Job::Trash { items });
        }
    }

    fn clip(&self) -> Clip {
        Clip::shared().unwrap_or_else(|| self.clip.clone())
    }

    fn copy(&mut self, cut: bool) {
        let paths = self.picked_files();
        if !paths.is_empty() {
            self.clip = Clip { cut, paths };
            self.clip.share();
        }
    }

    fn paste(&mut self) {
        let clip = self.clip();
        if clip.paths.is_empty() {
            return;
        }
        if clip.cut {
            self.clip = Clip::default();
            self.clip.share();
        }
        self.start(Job::Paste { sources: clip.paths, cut: clip.cut, dir: self.dir.clone() });
    }

    fn menu(&self) -> Vec<MenuItem> {
        let picked = self.picked();
        let mut v = Vec::new();
        match picked.as_slice() {
            [] => {
                v.extend([MenuItem::NewFolder, MenuItem::NewFile]);
                if !self.clip().paths.is_empty() {
                    v.push(MenuItem::Paste);
                }
                if !self.undo.is_empty() {
                    v.push(MenuItem::Undo);
                }
                v.extend([MenuItem::Widgets, MenuItem::Arrange, MenuItem::Folder, MenuItem::Terminal, MenuItem::Wallpaper, MenuItem::Settings]);
                return v;
            }
            [one] => {
                v.push(MenuItem::Open);
                if one.kind == Kind::File && one.name.ends_with(".desktop") {
                    v.push(MenuItem::Trust);
                }
                if !one.is_file() {
                    return v;
                }
                v.push(MenuItem::Rename);
            }
            _ => {}
        }
        if picked.iter().any(|i| i.is_file()) {
            v.extend([MenuItem::Cut, MenuItem::Copy, MenuItem::Bin]);
        }
        v
    }

    /// Rows that are only about files; the shell does the others.
    pub fn run(&mut self, item: MenuItem) -> Out {
        match item {
            MenuItem::Open => {
                if let Some(i) = self.picked().first() {
                    return Out::Open(i.path.clone(), i.kind);
                }
            }
            MenuItem::Folder => return Out::Open(self.dir.clone(), Kind::Folder),
            MenuItem::Trust => {
                use std::os::unix::fs::PermissionsExt;
                for p in self.picked_files() {
                    if let Ok(m) = std::fs::metadata(&p) {
                        let mut mode = m.permissions();
                        mode.set_mode(mode.mode() | 0o100);
                        let _ = std::fs::set_permissions(&p, mode);
                    }
                }
            }
            MenuItem::Rename => {
                let one = self.picked().first().filter(|i| i.is_file()).map(|i| i.name.clone());
                self.rename = one.map(|n| (n.clone(), self.items.iter().find(|i| i.name == n).filter(|i| i.kind == Kind::File).map_or(n.clone(), |i| self.shown(i).to_string())));
                self.focus = true;
                self.touch();
            }
            MenuItem::Cut => self.copy(true),
            MenuItem::Copy => self.copy(false),
            MenuItem::Bin => self.trash(),
            MenuItem::Paste => self.paste(),
            MenuItem::Undo => {
                if let Some(u) = self.undo.pop() {
                    self.start(Job::Undo(u));
                }
            }
            MenuItem::NewFolder | MenuItem::NewFile => {
                let made = if item == MenuItem::NewFolder { files::new_folder(&self.dir) } else { files::new_file(&self.dir) };
                match made {
                    Ok(p) => {
                        let name = p.file_name().unwrap_or_default().to_string_lossy().into_owned();
                        // In the free place nearest to the click.
                        self.read();
                        self.put_near(&name, self.at);
                        self.select(BTreeSet::from([name.clone()]));
                        self.run(MenuItem::Rename);
                    }
                    Err(e) => self.errors.push(format!("{}: {e}", t("Could not create"))),
                }
            }
            MenuItem::Arrange => {
                self.places.clear();
                self.save_places();
                self.place();
            }
            _ => return Out::None,
        }
        Out::Handled
    }

    fn put_near(&mut self, name: &str, at: (f32, f32)) {
        let Some(i) = self.items.iter().position(|i| i.name == name) else { return };
        let was = std::mem::replace(&mut self.sel, BTreeSet::from([name.to_string()]));
        let r = self.cell_rect(self.items[i].cell);
        self.arrange(i, at.0 - r.x - r.w * 0.5, at.1 - r.y - r.h * 0.5);
        self.sel = was;
    }

    fn commit_rename(&mut self) {
        let Some((old, new)) = self.rename.take() else { return };
        self.touch();
        // The ending wasn't shown: it stays.
        let ending = self.items.iter().find(|i| i.name == old).filter(|i| i.kind == Kind::File).map_or("", |i| &i.name[self.shown(i).len()..]);
        let new = &match new.trim() {
            "" => return,
            n if n.ends_with(ending) => n.to_string(),
            n => format!("{n}{ending}"),
        };
        if new.is_empty() || *new == old || new.contains('/') || new == "." || new == ".." {
            return;
        }
        let (from, to) = (self.dir.join(&old), self.dir.join(new));
        if leafy_core::fsio::taken(&to) {
            self.errors.push(format!("{}: {new}", t("Already exists")));
            return;
        }
        match std::fs::rename(&from, &to) {
            Ok(()) => {
                if let Some(c) = self.places.remove(&old) {
                    self.places.insert(new.to_string(), c);
                    self.save_places();
                }
                self.undo.push(Undo::Move(vec![(from, to)]));
                self.read();
                self.select(BTreeSet::from([new.to_string()]));
            }
            Err(e) => self.errors.push(format!("{}: {e}", t("Rename failed"))),
        }
    }

    /// A key while the desktop has the focus.
    pub fn key(&mut self, sym: u32, typed: Option<char>, ctrl: bool, plain: bool) -> Out {
        const BACKSPACE: u32 = 0xff08;
        const RETURN: u32 = 0xff0d;
        const KP_ENTER: u32 = 0xff8d;
        const ESCAPE: u32 = 0xff1b;
        if let Some((_, text)) = &mut self.rename {
            match sym {
                RETURN | KP_ENTER => self.commit_rename(),
                ESCAPE => self.rename = None,
                BACKSPACE => {
                    text.pop();
                }
                _ => match typed.filter(|c| plain && !c.is_control() && *c != '/') {
                    Some(c) => text.push(c),
                    None => return Out::Handled,
                },
            }
            self.touch();
            return Out::Handled;
        }
        if ctrl {
            return match sym | 0x20 {
                0x61 => {
                    self.select(self.items.iter().map(|i| i.name.clone()).collect());
                    Out::Handled
                }
                0x63 => self.run(MenuItem::Copy),
                0x78 => self.run(MenuItem::Cut),
                0x76 => self.run(MenuItem::Paste),
                0x7a => self.run(MenuItem::Undo),
                _ => Out::None,
            };
        }
        if !plain {
            return Out::None;
        }
        match sym {
            RETURN | KP_ENTER if !self.sel.is_empty() => self.run(MenuItem::Open),
            0xffff if !self.sel.is_empty() => self.run(MenuItem::Bin),
            0xffbf if !self.sel.is_empty() => self.run(MenuItem::Rename),
            ESCAPE if !self.sel.is_empty() => {
                self.select(BTreeSet::new());
                Out::Handled
            }
            0xff51..=0xff54 => {
                let (dc, dr) = [(-1i32, 0i32), (0, -1), (1, 0), (0, 1)][(sym - 0xff51) as usize];
                let from = self.picked().first().map(|i| i.cell);
                let next = match from {
                    None => self.items.iter().min_by_key(|i| i.cell),
                    Some(f) => {
                        let score = |i: &Item| {
                            let (c, r) = (i.cell.0 as i32 - f.0 as i32, i.cell.1 as i32 - f.1 as i32);
                            let (ahead, aside) = (c * dc + r * dr, (c * dr).abs() + (r * dc).abs());
                            (ahead > 0).then_some(ahead + aside * 3)
                        };
                        self.items.iter().filter(|i| score(i).is_some()).min_by_key(|i| score(i))
                    }
                };
                if let Some(n) = next.map(|i| i.name.clone()) {
                    self.select(BTreeSet::from([n]));
                }
                Out::Handled
            }
            _ => match typed.filter(|c| c.is_alphanumeric()) {
                // The next one that starts with it.
                Some(c) => {
                    let c = c.to_lowercase().next().unwrap_or(c);
                    let hits: Vec<&Item> = self.items.iter().filter(|i| i.label.to_lowercase().starts_with(c)).collect();
                    let now = hits.iter().position(|i| self.sel.contains(&i.name)).map_or(0, |i| i + 1);
                    if let Some(n) = hits.get(now % hits.len().max(1)).map(|i| i.name.clone()) {
                        self.select(BTreeSet::from([n]));
                    }
                    Out::Handled
                }
                None => Out::None,
            },
        }
    }

    // ---- painting ----

    /// Where an icon's picture goes, and what it looks like as a number: it is
    /// painted again only when that changes.
    pub fn picture(&self, i: usize) -> (Rect, u64) {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let item = &self.items[i];
        let mut h = DefaultHasher::new();
        (&item.name, &item.label, &item.icon, item.kind as u8, self.sel.contains(&item.name), self.full_names, self.pack, self.glass, self.hover == Some(i) && self.press.is_none(), crate::shell::icon_key()).hash(&mut h);
        self.rename.as_ref().filter(|r| r.0 == item.name).hash(&mut h);
        (self.cell_rect(item.cell), h.finish())
    }

    /// Where glass goes under icons (known once they were painted).
    pub fn plates(&self) -> Vec<Rect> {
        if !self.glass {
            return Vec::new();
        }
        let plated = self.plated.borrow();
        let d = self.icon();
        (0..self.items.len())
            .filter(|i| plated.contains(&self.items[*i].name))
            .map(|i| {
                let b = self.body(i);
                Rect::new(b.x + (b.w - d) * 0.5, b.y + 7.0 * self.scale, d, d)
            })
            .collect()
    }

    /// One icon in its cell, `k` picture pixels to a desktop one.
    #[allow(clippy::too_many_arguments)]
    pub fn paint(&self, i: usize, k: f32, theme: &Theme, weight: leafy_core::config::IconWeight, icons: &mut IconCache, text: &mut TextEngine, scene: &mut Scene) {
        let mut quads = Vec::new();
        let (b, c) = (self.body(i), self.cell_rect(self.items[i].cell));
        let b = Rect::new((b.x - c.x) * k, (b.y - c.y) * k, b.w * k, b.h * k);
        if self.hover == Some(i) && self.press.is_none() && !self.sel.contains(&self.items[i].name) {
            // (Under the windows, unlike what `paint_over` paints.)
            scene.push_solid(b, if theme.sharp { 0.0 } else { 18.0 * self.scale * k }, theme.roles.on_surface.with_alpha(0.12));
        }
        self.paint_item(i, b, self.scale * k, theme, weight, icons, text, &mut quads, scene);
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_item(&self, i: usize, b: Rect, s: f32, theme: &Theme, weight: leafy_core::config::IconWeight, icons: &mut IconCache, text: &mut TextEngine, quads: &mut Vec<TextQuad>, scene: &mut Scene) {
        let item = &self.items[i];
        self.plated.borrow_mut().remove(&item.name);
        let roles = &theme.roles;
        let on = self.sel.contains(&item.name);
        if on {
            let r = if theme.sharp { 0.0 } else { 18.0 * s };
            // As in Files.
            scene.push_solid(b, r, roles.secondary_container.with_alpha(0.9));
        }
        let d = ICON * self.size.max(0.1) * s;
        let ic = Rect::new((b.x + (b.w - d) * 0.5).round(), (b.y + 7.0 * s).round(), d, d);
        let radius = if theme.sharp { 0.0 } else { d * 0.26 };
        // (No glass here: the picture is painted apart from what is under it.)
        let round = self.pack && !theme.sharp;
        let bare = self.pack && crate::shell::icon_plate() == leafy_core::config::IconPlate::None;
        let plate = |scene: &mut Scene| {
            if self.glass {
                self.plated.borrow_mut().insert(item.name.clone());
            }
            if bare || self.glass {
                return;
            }
            let radius = if round { d * 0.5 } else { radius };
            scene.push_shadow_off(ic, 2.0 * s, radius, Color::BLACK.with_alpha(0.25), 7.0 * s);
            scene.push_solid(ic, radius, if self.pack { crate::shell::plate_color(theme) } else { roles.container_high });
        };
        let glyph = |scene: &mut Scene, text: &mut TextEngine, ch: char| {
            plate(scene);
            let g = d * if self.pack { crate::shell::icon_fill() * 0.89 } else { 0.54 };
            let color = if self.pack { crate::shell::icon_color(theme) } else { roles.primary };
            iconfont::draw(scene, text, Rect::new(ic.x + (d - g) * 0.5, ic.y + (d - g) * 0.5, g, g), ch, weight, color);
        };
        let packed = if self.pack && item.icon.is_empty() { icons.get(&format!("{}{}", crate::iconcache::PACK, pack_name(item))) } else { None };
        match (packed.clone().or_else(|| icons.get(&item.icon)), item.kind) {
            (Some(img), kind) if self.pack && (packed.is_some() || kind == Kind::Launcher) => {
                plate(scene);
                let z = d * crate::shell::icon_fill();
                scene.push_image(Rect::new(ic.x + (d - z) * 0.5, ic.y + (d - z) * 0.5, z, z), 0.0, img);
            }
            (Some(img), Kind::Launcher) => {
                scene.push_image(ic, 0.0, img);
            }
            (Some(img), _) => {
                // A photo keeps its shape.
                let (w, h) = (img.width.max(1) as f32, img.height.max(1) as f32);
                let z = d / w.max(h);
                let r = Rect::new(ic.x + (d - w * z) * 0.5, ic.y + (d - h * z) * 0.5, w * z, h * z);
                scene.push_shadow_off(r, 2.0 * s, 8.0 * s, Color::BLACK.with_alpha(0.3), 7.0 * s);
                scene.push_image(r, if theme.sharp { 0.0 } else { 8.0 * s }, img);
            }
            (None, Kind::Folder) => {
                let f = Rect::new(ic.x + d * 0.04, ic.y + d * 0.1, d * 0.92, d * 0.78);
                scene.push_shadow_off(f, 2.0 * s, d * 0.14, Color::BLACK.with_alpha(0.22), 7.0 * s);
                files::draw_folder(scene, f, theme, s);
            }
            (None, Kind::Home) => glyph(scene, text, leafy_apps::icon::HOUSE),
            (None, Kind::Trash) => glyph(scene, text, leafy_apps::icon::TRASH),
            (None, _) => glyph(scene, text, files::file_glyph(&item.name)),
        }
        let px = LABEL_PX * s;
        let (top, wide) = (ic.bottom() + 5.0 * s, b.w - 8.0 * s);
        if let Some((_, draft)) = self.rename.as_ref().filter(|r| r.0 == item.name) {
            let field = Rect::new(b.x + 2.0 * s, top - 1.0 * s, b.w - 4.0 * s, px * 1.8);
            scene.push_solid(field, 7.0 * s, roles.container_highest);
            let e = (1.6 * s).max(1.0);
            scene.push_ring_corners(field, Corners::uniform(7.0 * s), Rect::new(field.x + e, field.y + e, field.w - 2.0 * e, field.h - 2.0 * e), Corners::uniform(7.0 * s - e), roles.primary);
            // The end of a long name, where the typing is.
            let mut shown = format!("{draft}|");
            while text.measure(&shown, crate::fonts::REGULAR, px) > field.w - 10.0 * s && shown.chars().count() > 2 {
                shown.remove(0);
            }
            quads.clear();
            text.layout(&shown, crate::fonts::REGULAR, px, field.x + 5.0 * s, field.y + field.h * 0.5 + px * 0.35, roles.on_surface, quads);
            scene.push_text(quads, Some(field));
            return;
        }
        for (n, line) in two_lines(text, self.shown(item), px, wide).iter().enumerate() {
            let x = b.x + (b.w - text.measure(line, crate::fonts::MEDIUM, px)) * 0.5;
            let base = top + px + n as f32 * px * 1.22;
            // White with a soft dark edge: readable on any wallpaper.
            for (dy, blur, a) in [(0.0, (2.5 * s) as u8, 0.95), (s, (1.2 * s) as u8, 0.8)] {
                quads.clear();
                text.layout_blurred(line, crate::fonts::MEDIUM, px, x, base + dy, Color::BLACK.with_alpha(a), blur, quads);
                scene.push_text(quads, None);
            }
            quads.clear();
            text.layout(line, crate::fonts::MEDIUM, px, x, base, Color::WHITE, quads);
            scene.push_text(quads, None);
        }
    }

    /// The selection frame and what is being dragged.
    #[allow(clippy::too_many_arguments)]
    pub fn paint_over(&self, theme: &Theme, weight: leafy_core::config::IconWeight, icons: &mut IconCache, text: &mut TextEngine, scene: &mut Scene) {
        let s = self.scale;
        let Some(p) = &self.press else {
            return;
        };
        if !p.moved {
            return;
        }
        let (dx, dy) = (self.at.0 - p.x, self.at.1 - p.y);
        if p.item.is_none() {
            let r = Rect::new(p.x.min(self.at.0), p.y.min(self.at.1), dx.abs(), dy.abs());
            let radius = if theme.sharp { 0.0 } else { (8.0 * s).min(r.w * 0.5).min(r.h * 0.5) };
            let e = 1.4 * s;
            scene.push_solid(r, radius, theme.roles.primary.with_alpha(0.18));
            if r.w > 2.0 * e && r.h > 2.0 * e {
                scene.push_ring_corners(r, Corners::uniform(radius), Rect::new(r.x + e, r.y + e, r.w - 2.0 * e, r.h - 2.0 * e), Corners::uniform((radius - e).max(0.0)), theme.roles.primary);
            }
            return;
        }
        if let Some(on) = self.item_at(self.at.0, self.at.1).filter(|i| !self.sel.contains(&self.items[*i].name) && matches!(self.items[*i].kind, Kind::Folder | Kind::Home | Kind::Trash)) {
            scene.push_solid(self.body(on), if theme.sharp { 0.0 } else { 18.0 * s }, theme.roles.primary.with_alpha(0.35));
        }
        let start = scene.cmds.len();
        let mut quads = Vec::new();
        for i in 0..self.items.len() {
            if self.sel.contains(&self.items[i].name) {
                let b = self.body(i);
                self.paint_item(i, Rect::new(b.x + dx, b.y + dy, b.w, b.h), s, theme, weight, icons, text, &mut quads, scene);
            }
        }
        scene.fade_from(start, 0.75);
    }
}

/// A name on at most two lines, the second one shortened.
pub(crate) fn two_lines(text: &TextEngine, name: &str, px: f32, wide: f32) -> Vec<String> {
    let fits = |s: &str| text.measure(s, crate::fonts::MEDIUM, px) <= wide;
    if fits(name) {
        return vec![name.to_string()];
    }
    let mut cut = 0;
    let mut space = 0;
    for (i, c) in name.char_indices() {
        let end = i + c.len_utf8();
        if !fits(&name[..end]) {
            break;
        }
        cut = end;
        if matches!(c, ' ' | '-' | '_' | '.') {
            space = end;
        }
    }
    let at = if space > 0 { space } else { cut.max(name.chars().next().map_or(0, char::len_utf8)) };
    let (first, rest) = (name[..at].trim_end(), name[at..].trim_start());
    if rest.is_empty() || fits(rest) {
        return [first, rest].iter().filter(|s| !s.is_empty()).map(|s| s.to_string()).collect();
    }
    let mut second = String::new();
    for c in rest.chars() {
        if !fits(&format!("{second}{c}…")) {
            break;
        }
        second.push(c);
    }
    vec![first.to_string(), format!("{second}…")]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn desk(name: &str, files: &[&str]) -> Desk {
        let dir = std::env::temp_dir().join(format!("leafy-desk-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("Folder")).unwrap();
        for f in files {
            std::fs::write(dir.join(f), "x").unwrap();
        }
        let mut d = Desk { dir, size: 1.0, ..Default::default() };
        assert!(d.tick(true, Rect::new(20.0, 40.0, 1000.0, 600.0), 1.0));
        d
    }

    fn middle(d: &Desk, name: &str) -> (f32, f32) {
        let b = d.body(d.items.iter().position(|i| i.name == name).unwrap());
        (b.x + b.w * 0.5, b.y + b.h * 0.5)
    }

    fn settle(d: &mut Desk) {
        for _ in 0..200 {
            d.tick(true, d.area, d.scale);
            if !d.is_busy() {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        d.tick(true, d.area, d.scale);
    }

    #[test]
    fn icons_are_picked_opened_and_moved_like_on_windows() {
        let mut d = desk("move", &["a.txt", "b.txt"]);
        let now = Instant::now();
        let a = middle(&d, "a.txt");
        d.press(a.0, a.1, false, false, now);
        d.release(a.0, a.1);
        assert_eq!(d.sel, BTreeSet::from(["a.txt".to_string()]));
        assert!(matches!(d.press(a.0, a.1, false, false, now + Duration::from_millis(200)), Out::Open(p, Kind::File) if p.ends_with("a.txt")));
        // Dragged onto the place of another: the nearest free one.
        d.press(a.0, a.1, false, false, now + Duration::from_secs(2));
        d.motion(a.0 + 3.0 * 104.0, a.1, false);
        d.release(a.0 + 3.0 * 104.0, a.1);
        assert_eq!(middle(&d, "a.txt"), (a.0 + 3.0 * 104.0, a.1));
        d.read();
        assert_eq!(middle(&d, "a.txt"), (a.0 + 3.0 * 104.0, a.1), "the place is remembered");
        let cells: BTreeSet<_> = d.items.iter().map(|i| i.cell).collect();
        assert_eq!(cells.len(), d.items.len());
        // The frame takes everything it touches; an empty click lets go.
        d.press(900.0, 600.0, false, false, now);
        d.motion(21.0, 41.0, false);
        assert_eq!(d.sel.len(), d.items.len());
        d.release(21.0, 41.0);
        d.press(900.0, 600.0, false, false, now);
        assert!(d.sel.is_empty());
        let _ = std::fs::remove_dir_all(&d.dir);
    }

    #[test]
    fn files_go_into_folders_get_names_and_come_back() {
        let mut d = desk("files", &["a.txt"]);
        d.full_names = true;
        let now = Instant::now();
        let (a, f) = (middle(&d, "a.txt"), middle(&d, "Folder"));
        d.press(a.0, a.1, false, false, now);
        d.motion(f.0, f.1, false);
        d.release(f.0, f.1);
        settle(&mut d);
        assert!(d.dir.join("Folder/a.txt").exists() && !d.items.iter().any(|i| i.name == "a.txt"));
        d.run(MenuItem::Undo);
        settle(&mut d);
        assert!(d.dir.join("a.txt").exists());
        // F2, a new name, Enter.
        d.select(BTreeSet::from(["a.txt".to_string()]));
        d.key(0xffbf, None, false, true);
        for _ in 0..4 {
            d.key(0xff08, None, false, true);
        }
        "b.md".chars().for_each(|c| {
            d.key(c as u32, Some(c), false, true);
        });
        d.key(0xff0d, None, false, true);
        assert!(d.dir.join("ab.md").exists());
        // With endings hidden a new name keeps the old one.
        d.full_names = false;
        d.run(MenuItem::Rename);
        assert_eq!(d.rename.as_ref().unwrap().1, "ab");
        d.key('c' as u32, Some('c'), false, true);
        d.key(0xff0d, None, false, true);
        assert!(d.dir.join("abc.md").exists());
        assert!(matches!(d.motion(5.0, 5.0, true), Out::None));
        d.run(MenuItem::NewFolder);
        assert!(d.rename.is_some());
        let _ = std::fs::remove_dir_all(&d.dir);
    }

    #[test]
    fn a_shortcut_needs_the_mark_before_it_runs() {
        use std::os::unix::fs::PermissionsExt;
        let mut d = desk("trust", &[]);
        let p = d.dir.join("invoice.desktop");
        std::fs::write(&p, "[Desktop Entry]\nType=Application\nName=Invoice.pdf\nExec=true\nIcon=pdf\n").unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o644)).unwrap();
        d.read();
        let kind = |d: &Desk| d.items.iter().find(|i| i.name == "invoice.desktop").map(|i| (i.kind, i.label.clone())).unwrap();
        assert_eq!(kind(&d), (Kind::File, "invoice.desktop".into()));
        d.select(BTreeSet::from(["invoice.desktop".to_string()]));
        assert!(d.menu().contains(&MenuItem::Trust));
        d.run(MenuItem::Trust);
        d.read();
        assert_eq!(kind(&d), (Kind::Launcher, "Invoice.pdf".into()));
        let _ = std::fs::remove_dir_all(&d.dir);
    }
}
