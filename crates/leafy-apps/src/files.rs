//! Files: a real file manager on the shared Window model.
//!
//! The Glitter layout is the reference: places sidebar, back/forward/up
//! history, breadcrumb, search, names/size/date sorting, hidden files,
//! grid and list views, multi-row scrolling, trash and a text preview.
//! Everything here is a real filesystem operation; the shell owns spawning
//! `xdg-open` for files.

use leafy_core::i18n::t;
use leafy_core::layout::Rect;
use leafy_core::theme::Theme;
use leafy_core::Color;
use leafy_render::{Scene, TextEngine, TextQuad};
use leafy_core::fsio::Progress;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileEntry {
    pub path: PathBuf,
    pub name: String,
    pub is_dir: bool,
    pub size: Option<u64>,
    pub modified: Option<SystemTime>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortBy {
    Name,
    Size,
    Date,
}

impl SortBy {
    pub fn label(self) -> &'static str {
        match self {
            SortBy::Name => "Name",
            SortBy::Size => "Size",
            SortBy::Date => "Date",
        }
    }
    fn next(self) -> Self {
        match self {
            SortBy::Name => SortBy::Size,
            SortBy::Size => SortBy::Date,
            SortBy::Date => SortBy::Name,
        }
    }
}

#[derive(Clone, Debug)]
pub struct FilesPanel {
    pub open: bool,
    pub current: PathBuf,
    pub entries: Vec<FileEntry>,
    pub visible: Vec<usize>,
    pub selected: Option<usize>,
    /// How far the listing is scrolled, px, and how far it is drawn: the
    /// window eases the second towards the first.
    pub scroll: f32,
    pub drawn: f32,
    /// The furthest it can scroll (known after a paint).
    pub scroll_max: f32,
    pub query: String,
    pub status: String,
    /// Inline rename draft, `None` when not renaming.
    pub renaming: Option<String>,
    pub show_hidden: bool,
    pub grid: bool,
    pub sort: SortBy,
    pub back: Vec<PathBuf>,
    pub fwd: Vec<PathBuf>,
    pub preview: String,
    /// Paths copied or cut from this panel. Cut entries are cleared after a
    /// successful paste.
    pub clipboard: Vec<PathBuf>,
    pub clipboard_cut: bool,
    /// What was done here, for Ctrl+Z.
    pub undo: Vec<Undo>,
    /// Screen cells from the last paint: (rect, visible index).
    pub rows: Vec<(Rect, usize)>,
    last_click: Option<(Instant, PathBuf)>,
    /// Picked entries (visible indices) beside `selected`, the focus: Ctrl
    /// and Shift clicks and the selection rectangle fill it.
    pub marked: std::collections::BTreeSet<usize>,
    /// The selection rectangle being dragged: start and current corner.
    pub band: Option<(f32, f32, f32, f32)>,
    /// Pointer position for hover feedback (set before painting).
    pub hover: Option<(f32, f32)>,
    /// Typing goes to the search field.
    pub searching: bool,
    /// The next paint scrolls the focus into view (after a key move).
    pub reveal: bool,
    /// Drives and partitions (`parse_drives`), listed under the places.
    pub drives: Vec<Drive>,
    /// Space at the end of the status row the window draws its own buttons
    /// in, instead of the actions on the selection (px; 0 = the actions).
    pub own_actions: f32,
    /// Outline of the place or folder dragged files would land in.
    pub drop: Option<Rect>,
    /// How far the places column is scrolled, px.
    pub side_scroll: f32,
}

/// One entry of the places column.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SideItem {
    /// `places()[i]`.
    Place(usize),
    /// `FilesPanel::drives[i]`.
    Drive(usize),
}

/// A drive or partition, as Glitter's Files lists them.
#[derive(Clone, Debug, PartialEq)]
pub struct Drive {
    /// Label, device name, or "File system" for `/`.
    pub label: String,
    /// `/dev/sdb1`, for udisksctl.
    pub dev: String,
    /// Where it is mounted, `None` when it is not.
    pub path: Option<PathBuf>,
    pub size: u64,
    pub fstype: String,
    /// A USB stick or card: "safely remove" powers it off too.
    pub removable: bool,
    /// The whole disk (`/dev/sdb`), to power off.
    pub disk: String,
}

impl Drive {
    /// Can be unmounted from here (not the system's own).
    pub fn ejectable(&self) -> bool {
        self.path.as_deref().is_some_and(|p| p != Path::new("/") && p != Path::new("/home"))
    }

    /// Second line: size and file system, or that it is not mounted.
    pub fn detail(&self) -> String {
        let mut parts = Vec::new();
        if self.size > 0 {
            parts.push(fmt_size(self.size));
        }
        if self.fstype.is_empty() {
            parts.push(leafy_core::i18n::t("No file system").to_string());
        } else if self.path.is_none() {
            parts.push(leafy_core::i18n::t("Not mounted").to_string());
        } else {
            parts.push(self.fstype.clone());
        }
        parts.join(" · ")
    }
}

/// System mount points that are not shown (removable media under
/// `/run/media` are).
fn system_mount(p: &str) -> bool {
    ["/boot", "/efi", "/var", "/usr", "/snap", "/srv", "/root", "/opt", "/tmp"].iter().any(|s| p == *s || p.starts_with(&format!("{s}/")))
        || p == "/run"
        || (p.starts_with("/run/") && !p.starts_with("/run/media/"))
        || p == "[SWAP]"
}

/// Drives from `lsblk -J -b -o NAME,PATH,PKNAME,SIZE,LABEL,MOUNTPOINT,
/// MOUNTPOINTS,FSTYPE,TYPE,RM,HOTPLUG`, filtered as Glitter does:
/// partitions (also without a known file system), whole disks only with a
/// file system of their own; no swap, LUKS or LVM members, no system mounts.
pub fn parse_drives(json: &str) -> Vec<Drive> {
    use leafy_core::json::J;
    let mut out = Vec::new();
    fn visit(nodes: &[J], out: &mut Vec<Drive>) {
        for d in nodes {
            let get = |k: &str| d.get(k).and_then(|v| v.str()).unwrap_or("").trim().to_string();
            let flag = |k: &str| d.get(k).is_some_and(|v| v.bool() == Some(true) || v.num() == Some(1.0) || v.str() == Some("1"));
            let name = get("name");
            let base = name.rsplit('/').next().unwrap_or("").to_string();
            let dev = Some(get("path")).filter(|p| !p.is_empty()).unwrap_or_else(|| if base.is_empty() { String::new() } else { format!("/dev/{base}") });
            let fstype = get("fstype");
            let kind = get("type");
            let size = d.get("size").and_then(|v| v.num().or_else(|| v.str().and_then(|s| s.parse().ok()))).unwrap_or(0.0).max(0.0) as u64;
            let mut mounts: Vec<String> = match d.get("mountpoints").and_then(|v| v.arr()) {
                Some(list) => list.iter().filter_map(|m| m.str()).map(|m| m.trim().to_string()).filter(|m| !m.is_empty()).collect(),
                None => Some(get("mountpoint")).filter(|m| !m.is_empty()).into_iter().collect(),
            };
            // Btrfs lists every subvolume: `/` (or the first one shown)
            // stands for the partition.
            mounts.sort_by_key(|m| (m != "/", m != "/home", system_mount(m)));
            let mount = mounts.first().cloned();
            let no_fs = fstype.is_empty();
            let shown = match kind.as_str() {
                "part" => !no_fs || size >= 4 << 20,
                "disk" | "crypt" | "lvm" => !no_fs,
                _ => false,
            };
            let ignored = ["swap", "crypto_LUKS", "LVM2_member", "raid_member"].contains(&fstype.as_str());
            if !dev.is_empty() && shown && !ignored && !mount.as_deref().is_some_and(system_mount) {
                let label = get("label");
                let label = if mount.as_deref() == Some("/") {
                    leafy_core::i18n::t("File system").to_string()
                } else if !label.is_empty() {
                    label
                } else {
                    base.clone()
                };
                let pk = get("pkname");
                out.push(Drive {
                    label,
                    dev: dev.clone(),
                    path: mount.map(PathBuf::from),
                    size,
                    fstype: fstype.clone(),
                    removable: flag("rm") || flag("hotplug"),
                    disk: if pk.is_empty() { String::new() } else { format!("/dev/{pk}") },
                });
            }
            if let Some(kids) = d.get("children").and_then(|v| v.arr()) {
                visit(kids, out);
            }
        }
    }
    if let Some(list) = leafy_core::json::parse(json).as_ref().and_then(|j| j.get("blockdevices")).and_then(|v| v.arr()) {
        visit(list, &mut out);
    }
    out
}

/// The lsblk command `parse_drives` reads.
pub const LSBLK: &[&str] = &["-J", "-b", "-o", "NAME,PATH,PKNAME,SIZE,LABEL,MOUNTPOINT,MOUNTPOINTS,FSTYPE,TYPE,RM,HOTPLUG"];

impl Default for FilesPanel {
    fn default() -> Self {
        let home = home_dir();
        let mut p = Self {
            open: false,
            current: home,
            entries: Vec::new(),
            visible: Vec::new(),
            selected: None,
            scroll: 0.0,
            drawn: 0.0,
            scroll_max: 0.0,
            query: String::new(),
            status: String::new(),
            renaming: None,
            show_hidden: false,
            grid: true,
            sort: SortBy::Name,
            back: Vec::new(),
            fwd: Vec::new(),
            preview: String::new(),
            clipboard: Vec::new(),
            clipboard_cut: false,
            undo: Vec::new(),
            rows: Vec::new(),
            last_click: None,
            marked: Default::default(),
            band: None,
            hover: None,
            searching: false,
            own_actions: 0.0,
            drop: None,
            reveal: false,
            drives: Vec::new(),
            side_scroll: 0.0,
        };
        p.refresh();
        p
    }
}

impl FilesPanel {
    /// List the folder again. What is selected stays selected by its path:
    /// indexes shift when a file appears or goes, and the next Delete or
    /// rename would hit a neighbour. The status line is left alone (it tells
    /// how the copy, rename… before this went).
    pub fn refresh(&mut self) {
        let path_at = |vi: &usize| self.visible.get(*vi).and_then(|i| self.entries.get(*i)).map(|e| e.path.clone());
        let selected = self.selected.as_ref().and_then(path_at);
        let marked: std::collections::BTreeSet<PathBuf> = self.marked.iter().filter_map(path_at).collect();
        match list_dir(&self.current, self.show_hidden, self.sort) {
            Ok(entries) => self.entries = entries,
            Err(e) => {
                self.entries = Vec::new();
                self.status = e;
            }
        }
        self.filter_entries();
        let shown = |path: &Path| self.visible.iter().position(|i| self.entries[*i].path == path);
        let was_selected = selected.is_some();
        self.selected = selected.as_deref().and_then(shown);
        self.marked = if marked.is_empty() {
            Default::default()
        } else {
            self.visible.iter().enumerate().filter(|(_, i)| marked.contains(&self.entries[**i].path)).map(|(vi, _)| vi).collect()
        };
        if was_selected && self.selected.is_none() {
            // The file being renamed is gone.
            self.renaming = None;
        }
        self.apply_filter();
    }

    fn filter_entries(&mut self) {
        let q = self.query.to_lowercase();
        self.visible = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, e)| q.is_empty() || e.name.to_lowercase().contains(&q))
            .map(|(i, _)| i)
            .collect();
    }

    pub fn apply_filter(&mut self) {
        self.filter_entries();
        self.marked.retain(|&i| i < self.visible.len());
        if self.selected.is_some_and(|i| i >= self.visible.len()) {
            self.selected = None;
        }
        self.refresh_preview();
    }

    pub fn set_query(&mut self, q: String) {
        self.query = q;
        (self.scroll, self.drawn) = (0.0, 0.0);
        self.selected = None;
        // Marks count places in the old list.
        self.marked.clear();
        self.apply_filter();
    }

    pub fn toggle_hidden(&mut self) {
        self.show_hidden = !self.show_hidden;
        self.selected = None;
        (self.scroll, self.drawn) = (0.0, 0.0);
        self.refresh();
    }

    pub fn cycle_sort(&mut self) {
        self.sort = self.sort.next();
        self.refresh();
    }

    pub fn toggle_view(&mut self) {
        self.grid = !self.grid;
        (self.scroll, self.drawn) = (0.0, 0.0);
    }

    pub fn move_sel(&mut self, delta: i32) {
        if self.visible.is_empty() {
            self.selected = None;
            return;
        }
        let cur = self.selected.unwrap_or(0) as i32;
        let next = (cur + delta).clamp(0, self.visible.len() as i32 - 1) as usize;
        self.selected = Some(next);
        self.marked.clear();
        self.reveal = true;
        self.refresh_preview();
    }

    /// Scroll so that rows of `row` px, `cols` to a row, show the focus in a
    /// view of `height` px.
    fn ensure_visible(&mut self, cols: usize, row: f32, height: f32) {
        if let Some(sel) = self.selected {
            let y = (sel / cols.max(1)) as f32 * row;
            self.scroll = self.scroll.min(y).max(y + row - height);
        }
    }

    /// The listing's scroll range for `rows` rows of `row` px.
    fn set_range(&mut self, rows: usize, row: f32, height: f32) {
        self.scroll_max = (rows as f32 * row - height).max(0.0);
        self.scroll = self.scroll.clamp(0.0, self.scroll_max);
        self.drawn = self.drawn.clamp(0.0, self.scroll_max);
    }

    fn refresh_preview(&mut self) {
        self.preview.clear();
        let Some(entry) = self.selected.and_then(|sel| {
            self.visible
                .get(sel)
                .and_then(|idx| self.entries.get(*idx))
        }) else {
            return;
        };
        if entry.is_dir || !is_text(&entry.name) {
            return;
        }
        // The beginning only: a log can be larger than the memory.
        use std::io::Read;
        let mut head = Vec::new();
        if std::fs::File::open(&entry.path).is_ok_and(|f| f.take(4096).read_to_end(&mut head).is_ok()) {
            self.preview = String::from_utf8_lossy(&head).into_owned();
        }
    }

    /// Whether the entry at `vi` is picked (marked, or the lone focus).
    pub fn is_marked(&self, vi: usize) -> bool {
        self.marked.contains(&vi) || (self.marked.is_empty() && self.selected == Some(vi))
    }

    /// The entries the actions apply to: the marked ones, else the focus.
    pub fn picked(&self) -> Vec<FileEntry> {
        if self.marked.is_empty() {
            return self.selected_entry().cloned().into_iter().collect();
        }
        self.marked.iter().filter_map(|vi| self.visible.get(*vi)).filter_map(|i| self.entries.get(*i)).cloned().collect()
    }

    /// A click with Ctrl (add or remove one) or Shift (a range from the
    /// focus); a plain click is `click`.
    pub fn click_with(&mut self, vi: usize, ctrl: bool, shift: bool) -> Option<PathBuf> {
        if vi >= self.visible.len() {
            return None;
        }
        if shift {
            let anchor = self.selected.unwrap_or(0).min(self.visible.len() - 1);
            let (a, b) = (anchor.min(vi), anchor.max(vi));
            if !ctrl {
                self.marked.clear();
            }
            self.marked.extend(a..=b);
            self.refresh_preview();
            return None;
        }
        if ctrl {
            if self.marked.is_empty() {
                if let Some(s) = self.selected {
                    self.marked.insert(s);
                }
            }
            if !self.marked.remove(&vi) {
                self.marked.insert(vi);
            }
            self.selected = Some(vi);
            self.refresh_preview();
            return None;
        }
        self.marked.clear();
        self.click(vi)
    }

    /// Mark what the selection rectangle `band` touches (on top of `base`,
    /// the marks from before the drag when Ctrl is held).
    pub fn select_band(&mut self, band: Rect, base: &std::collections::BTreeSet<usize>) {
        self.marked = base.clone();
        let mut last = None;
        for (cell, vi) in &self.rows {
            if cell.x < band.right() && band.x < cell.right() && cell.y < band.bottom() && band.y < cell.bottom() {
                self.marked.insert(*vi);
                last = Some(*vi);
            }
        }
        if last.is_some() {
            self.selected = last;
        }
    }

    pub fn select_all(&mut self) {
        self.marked = (0..self.visible.len()).collect();
    }

    /// Single click selects, double click opens. Returns a file to launch.
    pub fn click(&mut self, visible_index: usize) -> Option<PathBuf> {
        let path = self
            .visible
            .get(visible_index)
            .and_then(|idx| self.entries.get(*idx))
            .map(|e| e.path.clone());
        let Some(path) = path else { return None };
        let double = self
            .last_click
            .as_ref()
            .is_some_and(|(at, last)| *last == path && at.elapsed() < Duration::from_millis(450));
        self.selected = Some(visible_index);
        self.last_click = Some((Instant::now(), path.clone()));
        self.refresh_preview();
        if double {
            return self.activate_visible(visible_index);
        }
        None
    }

    pub fn activate_selected(&mut self) -> Option<PathBuf> {
        self.selected.and_then(|sel| self.activate_visible(sel))
    }

    pub fn activate_visible(&mut self, visible_index: usize) -> Option<PathBuf> {
        let idx = *self.visible.get(visible_index)?;
        let entry = self.entries.get(idx)?.clone();
        if entry.is_dir {
            self.open_path(&entry.path);
            None
        } else {
            Some(entry.path)
        }
    }

    pub fn open_path(&mut self, path: &Path) -> Option<PathBuf> {
        if path.is_dir() {
            if path != self.current {
                self.back.push(self.current.clone());
                self.fwd.clear();
            }
            self.current = path.to_path_buf();
            self.selected = None;
            self.marked.clear();
            (self.scroll, self.drawn) = (0.0, 0.0);
            self.query.clear();
            self.renaming = None;
            self.status.clear();
            self.refresh();
            None
        } else {
            Some(path.to_path_buf())
        }
    }

    pub fn go_up(&mut self) {
        if let Some(parent) = self.current.parent().map(|p| p.to_path_buf()) {
            self.open_path(&parent);
        }
    }

    pub fn go_back(&mut self) {
        if let Some(path) = self.back.pop() {
            self.fwd.push(self.current.clone());
            self.current = path;
            self.selected = None;
            self.marked.clear();
            (self.scroll, self.drawn) = (0.0, 0.0);
            self.query.clear();
            self.renaming = None;
            self.status.clear();
            self.refresh();
        }
    }

    pub fn go_forward(&mut self) {
        if let Some(path) = self.fwd.pop() {
            self.back.push(self.current.clone());
            self.current = path;
            self.selected = None;
            self.marked.clear();
            (self.scroll, self.drawn) = (0.0, 0.0);
            self.query.clear();
            self.renaming = None;
            self.status.clear();
            self.refresh();
        }
    }

    pub fn start_rename(&mut self) -> bool {
        let Some(entry) = self.selected.and_then(|sel| {
            self.visible
                .get(sel)
                .and_then(|idx| self.entries.get(*idx))
        }) else {
            return false;
        };
        self.renaming = Some(entry.name.clone());
        true
    }

    pub fn rename_push(&mut self, ch: char) {
        if ch == '/' || ch == '\0' {
            return;
        }
        if let Some(draft) = &mut self.renaming {
            if draft.chars().count() < 255 {
                draft.push(ch);
            }
        }
    }

    pub fn rename_backspace(&mut self) {
        if let Some(draft) = &mut self.renaming {
            draft.pop();
        }
    }

    pub fn cancel_rename(&mut self) {
        self.renaming = None;
    }

    pub fn commit_rename(&mut self) -> Result<(), String> {
        let Some(draft) = self.renaming.take() else {
            return Ok(());
        };
        let name = draft.trim();
        if name.is_empty() {
            self.status = t("Name cannot be empty").into();
            return Ok(());
        }
        let Some(entry) = self.selected.and_then(|sel| {
            self.visible
                .get(sel)
                .and_then(|idx| self.entries.get(*idx))
        }) else {
            return Ok(());
        };
        if entry.name == name {
            return Ok(());
        }
        let target = self.current.join(name);
        if leafy_core::fsio::taken(&target) {
            self.status = format!("{}: {name}", t("Already exists"));
            return Ok(());
        }
        let old = entry.path.clone();
        std::fs::rename(&old, &target).map_err(|e| format!("{}: {e}", t("Rename failed")))?;
        self.undo.push(Undo::Move(vec![(old, target.clone())]));
        self.status = format!("{}: {name}", t("Renamed"));
        // Keep the renamed file selected.
        if let Some(e) = self.selected.and_then(|vi| self.visible.get(vi).copied()).and_then(|i| self.entries.get_mut(i)) {
            e.path = target;
        }
        self.refresh();
        Ok(())
    }

    pub fn selected_entry(&self) -> Option<&FileEntry> {
        self.selected
            .and_then(|sel| self.visible.get(sel))
            .and_then(|idx| self.entries.get(*idx))
    }

    /// Remember the selection for copy/cut. `cut` moves on paste, otherwise
    /// the data is duplicated.
    pub fn copy_selected(&mut self, cut: bool) {
        let picked = self.picked();
        if picked.is_empty() {
            self.status = leafy_core::i18n::t("Nothing selected").into();
            return;
        }
        self.clipboard = picked.iter().map(|e| e.path.clone()).collect();
        self.clipboard_cut = cut;
        Clip { cut, paths: self.clipboard.clone() }.share();
        let what = if picked.len() == 1 {
            picked[0].name.clone()
        } else {
            leafy_core::i18n::counted(picked.len(), ["item", "items"], ["element", "elementy", "elementów"])
        };
        self.status = format!("{} {what}", leafy_core::i18n::t(if cut { "Cut" } else { "Copied" }));
    }

    /// The paste to do, for a thread to `run`; `None` with nothing to paste.
    pub fn paste_job(&mut self) -> Option<Job> {
        self.take_shared();
        if self.clipboard.is_empty() {
            self.status = t("Clipboard is empty").into();
            return None;
        }
        let sources = if self.clipboard_cut { std::mem::take(&mut self.clipboard) } else { self.clipboard.clone() };
        if self.clipboard_cut {
            Clip::default().share();
        }
        Some(Job::Paste { sources, cut: std::mem::take(&mut self.clipboard_cut), dir: self.current.clone() })
    }

    /// What another window (or the desktop) copied last.
    pub fn take_shared(&mut self) {
        if let Some(clip) = Clip::shared() {
            self.clipboard = clip.paths;
            self.clipboard_cut = clip.cut;
        }
    }

    /// Take back the last thing done here, for a thread to `run`.
    pub fn undo_job(&mut self) -> Option<Job> {
        let last = self.undo.pop();
        if last.is_none() {
            self.status = t("Nothing to undo").into();
        }
        last.map(Job::Undo)
    }

    /// Extract the one archive selected, or pack the selection.
    pub fn archive_job(&mut self) -> Option<Job> {
        let picked = self.picked();
        let dir = self.current.clone();
        match picked.as_slice() {
            [] => {
                self.status = t("Nothing selected").into();
                None
            }
            [one] if !one.is_dir && archive_kind(&one.name).is_some() => Some(Job::Extract { archive: one.path.clone(), dir }),
            many => Some(Job::Pack { items: many.iter().map(|e| e.path.clone()).collect(), dir }),
        }
    }

    /// A job is over: show how it went.
    pub fn job_done(&mut self, done: JobDone) {
        self.status = done.status;
        self.undo.extend(done.undo);
        // What a failed move left behind can be pasted again.
        if !done.left.is_empty() && self.clipboard.is_empty() {
            self.clipboard = done.left;
            self.clipboard_cut = true;
        }
        self.refresh();
    }

    pub fn paste(&mut self) -> Result<(), String> {
        if let Some(job) = self.paste_job() {
            self.job_done(job.run());
        }
        Ok(())
    }

    /// Double-purpose archive action: extract a selected archive, otherwise
    /// create a `.tar.gz` from the selection in the current folder.
    pub fn archive_selected(&mut self) -> Result<(), String> {
        if let Some(job) = self.archive_job() {
            self.job_done(job.run());
        }
        Ok(())
    }

    pub fn new_folder(&mut self) -> Result<(), String> {
        let base = t("New folder");
        let mut name = base.to_string();
        let mut n = 1;
        while leafy_core::fsio::taken(&self.current.join(&name)) {
            name = format!("{base} ({n})");
            n += 1;
        }
        std::fs::create_dir(self.current.join(&name)).map_err(|e| format!("{}: {e}", t("Could not create")))?;
        self.status = format!("{}: {name}", t("Created"));
        self.refresh();
        Ok(())
    }

    /// An empty text file, its name ready to be typed over.
    pub fn new_file(&mut self) -> Result<(), String> {
        let path = new_file(&self.current).map_err(|e| format!("{}: {e}", t("Could not create")))?;
        self.refresh();
        self.selected = self.visible.iter().position(|i| self.entries[*i].path == path);
        self.marked = self.selected.into_iter().collect();
        self.start_rename();
        Ok(())
    }

    pub fn trash_selected(&mut self) -> Result<(), String> {
        let picked = self.picked();
        if picked.is_empty() {
            return Err(leafy_core::i18n::t("Nothing selected").into());
        }
        let n = picked.len();
        let before = self.undo.len();
        for entry in picked {
            if let Err(e) = self.trash_one(&entry) {
                // Those before it did go: show the folder as it is.
                self.refresh();
                return Err(e);
            }
        }
        if n > 1 && leafy_core::fsio::trash_of(&self.current).is_none() {
            // One step back for all of them.
            let all: Vec<PathBuf> = self.undo.drain(before..).flat_map(|u| if let Undo::Trashed(v) = u { v } else { Vec::new() }).collect();
            self.undo.push(Undo::Trashed(all));
            self.status = format!("{}: {}", leafy_core::i18n::t("Moved to Trash"), leafy_core::i18n::counted(n, ["item", "items"], ["element", "elementy", "elementów"]));
        }
        self.marked.clear();
        self.selected = None;
        self.refresh();
        Ok(())
    }

    fn trash_one(&mut self, entry: &FileEntry) -> Result<(), String> {
        if leafy_core::fsio::trash_of(&self.current).is_some() {
            leafy_core::fsio::erase_trashed(&entry.path).map_err(|e| format!("{}: {e}", t("Could not delete")))?;
            self.status = format!("{}: {}", t("Deleted"), entry.name);
        } else {
            let there = leafy_core::fsio::trash(&entry.path).map_err(|e| format!("{}: {e}", t("Could not move to Trash")))?;
            self.undo.push(Undo::Trashed(vec![there]));
            self.status = format!("{}: {}", t("Moved to Trash"), entry.name);
        }
        Ok(())
    }

    pub fn free_space(&self) -> Option<u64> {
        // `statvfs` through libc is not a dependency here; the file count is a
        // truthful status line instead of a fabricated free space.
        None
    }
}

/// Something done to files that can be taken back.
#[derive(Clone, Debug, PartialEq)]
pub enum Undo {
    /// Moved or renamed: from, to.
    Move(Vec<(PathBuf, PathBuf)>),
    /// Copies made (they go to the trash).
    Copies(Vec<PathBuf>),
    /// Where they are in the trash.
    Trashed(Vec<PathBuf>),
}

fn undo(u: Undo, progress: &Progress) -> Result<String, String> {
    let done = match u {
        Undo::Move(pairs) => {
            let back: std::collections::HashMap<PathBuf, PathBuf> = pairs.into_iter().map(|(a, b)| (b, a)).collect();
            let items: Vec<PathBuf> = back.keys().cloned().collect();
            each(&items, progress, |p| {
                let to = &back[p];
                if leafy_core::fsio::taken(to) {
                    return Err(std::io::Error::other(t("Already exists")));
                }
                leafy_core::fsio::relocate(p, to)
            })
        }
        Undo::Copies(items) => each(&items, progress, |p| leafy_core::fsio::trash(p).map(|_| ())),
        Undo::Trashed(items) => each(&items, progress, |p| leafy_core::fsio::restore(p).map(|_| ())),
    };
    done.map(|n| format!("{}: {}", t("Undone"), items_count(n))).map_err(|e| format!("{}: {e}", t("Could not undo")))
}

/// Files copied or cut, shared by every window and the desktop.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Clip {
    pub cut: bool,
    pub paths: Vec<PathBuf>,
}

static SHARE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Off until the programs turn it on: tests keep theirs to themselves.
pub fn share_clipboard() {
    SHARE.store(true, std::sync::atomic::Ordering::Relaxed);
}

impl Clip {
    fn file(name: &str) -> Option<PathBuf> {
        let on = SHARE.load(std::sync::atomic::Ordering::Relaxed);
        Some(PathBuf::from(on.then(|| std::env::var_os("XDG_RUNTIME_DIR"))??).join(name))
    }

    /// The paths are kept as they are, zeros between them.
    pub fn share(&self) {
        self.write("leafy-files-clip");
    }

    pub fn shared() -> Option<Clip> {
        Self::read("leafy-files-clip")
    }

    /// What a window lets go to the compositor's drag (`leafyctl drag`).
    pub fn drag(&self) {
        self.write("leafy-files-drag");
    }

    pub fn dragged() -> Clip {
        let clip = Self::read("leafy-files-drag").unwrap_or_default();
        if let Some(f) = Self::file("leafy-files-drag") {
            let _ = std::fs::remove_file(f);
        }
        clip
    }

    fn write(&self, name: &str) {
        use std::os::unix::ffi::OsStrExt;
        let Some(file) = Self::file(name) else { return };
        let mut out = if self.cut { b"cut".to_vec() } else { b"copy".to_vec() };
        for p in &self.paths {
            out.push(0);
            out.extend(p.as_os_str().as_bytes());
        }
        let _ = leafy_core::fsio::save(&file, &out);
    }

    fn read(name: &str) -> Option<Clip> {
        use std::os::unix::ffi::OsStringExt;
        let bytes = std::fs::read(Self::file(name)?).ok()?;
        let mut parts = bytes.split(|b| *b == 0);
        let cut = parts.next()? == b"cut";
        Some(Clip { cut, paths: parts.map(|p| PathBuf::from(std::ffi::OsString::from_vec(p.to_vec()))).filter(|p| p.is_absolute()).collect() })
    }
}

pub fn new_folder(dir: &Path) -> std::io::Result<PathBuf> {
    let path = leafy_core::fsio::free_copy_path(dir, t("New folder"));
    std::fs::create_dir(&path).map(|_| path)
}

pub fn new_file(dir: &Path) -> std::io::Result<PathBuf> {
    let path = leafy_core::fsio::free_copy_path(dir, t("New file.txt"));
    std::fs::File::create_new(&path).map(|_| path)
}

/// Work on files that can take long (a film onto a memory card): the window
/// runs it on a thread and stays alive meanwhile.
pub enum Job {
    Paste { sources: Vec<PathBuf>, cut: bool, dir: PathBuf },
    Extract { archive: PathBuf, dir: PathBuf },
    Pack { items: Vec<PathBuf>, dir: PathBuf },
    /// Out of a trash, back to where they were.
    Restore { items: Vec<PathBuf> },
    /// Delete for good; `all` empties the trash.
    Erase { items: Vec<PathBuf>, all: bool },
    /// Into the trash.
    Trash { items: Vec<PathBuf> },
    Undo(Undo),
}

/// How a job went: the status line, and what a move did not take along.
#[derive(Debug, Default)]
pub struct JobDone {
    pub status: String,
    /// The sound for it, if it has one.
    pub sound: Option<&'static str>,
    pub left: Vec<PathBuf>,
    pub undo: Option<Undo>,
}

impl Job {
    /// The status line while it runs.
    pub fn doing(&self) -> &'static str {
        t(match self {
            Job::Paste { cut: true, .. } => "Moving…",
            Job::Paste { .. } => "Copying…",
            Job::Extract { .. } => "Extracting…",
            Job::Pack { .. } => "Packing…",
            Job::Restore { .. } => "Restoring…",
            Job::Erase { .. } => "Deleting…",
            Job::Trash { .. } => "Deleting…",
            Job::Undo(_) => "Undoing…",
        })
    }

    pub fn run(self) -> JobDone {
        self.run_with(&Progress::default())
    }

    /// Run it, telling `progress` how far it is; stops when asked to.
    pub fn run_with(self, progress: &Progress) -> JobDone {
        let said = |r: Result<String, String>| JobDone { status: r.unwrap_or_else(|e| e), ..Default::default() };
        match self {
            Job::Paste { sources, cut, dir } => paste_into(sources, cut, &dir, progress),
            Job::Extract { archive, dir } => said(extract(&archive, &dir, progress)),
            Job::Pack { items, dir } => said(pack(&items, &dir, progress)),
            Job::Undo(u) => said(undo(u, progress)),
            Job::Trash { items } => {
                let there = std::sync::Mutex::new(Vec::new());
                let done = each(&items, progress, |p| leafy_core::fsio::trash(p).map(|at| there.lock().unwrap().push(at)));
                let there = there.into_inner().unwrap();
                let sound = done.is_ok().then_some("delete");
                let said = said(done.map(|n| format!("{}: {}", t("Moved to Trash"), items_count(n))).map_err(|e| format!("{}: {e}", t("Could not move to Trash"))));
                JobDone { sound, undo: (!there.is_empty()).then_some(Undo::Trashed(there)), ..said }
            }
            Job::Restore { items } => {
                let done = each(&items, progress, |p| leafy_core::fsio::restore(p).map(|_| ()));
                said(done.map(|n| format!("{}: {}", t("Restored"), items_count(n))).map_err(|e| format!("{}: {e}", t("Could not restore"))))
            }
            Job::Erase { items, all } => {
                let done = each(&items, progress, leafy_core::fsio::erase_trashed);
                let sound = done.is_ok().then_some(if all { "trash_empty" } else { "delete" });
                let said = said(done.map(|n| format!("{}: {}", t("Deleted for good"), items_count(n))).map_err(|e| format!("{}: {e}", t("Could not delete"))));
                JobDone { sound, ..said }
            }
        }
    }
}

fn items_count(n: usize) -> String {
    leafy_core::i18n::counted(n, ["item", "items"], ["element", "elementy", "elementów"])
}

/// `work` on every item, as far as it goes; the first error, or how many.
fn each(items: &[PathBuf], progress: &Progress, work: impl Fn(&Path) -> std::io::Result<()>) -> Result<usize, String> {
    use std::sync::atomic::Ordering::Relaxed;
    progress.total.store(items.len() as u64, Relaxed);
    let mut failed = None;
    let mut n = 0;
    for item in items {
        if progress.stopped() {
            break;
        }
        match work(item) {
            Ok(()) => n += 1,
            Err(e) => failed = failed.or(Some(format!("{}: {e}", item.file_name().unwrap_or_default().to_string_lossy()))),
        }
        progress.done.fetch_add(1, Relaxed);
    }
    failed.map_or(Ok(n), Err)
}

/// Run a tool to its end, or until `progress` is stopped: whether it went
/// well, and the first line it complained with.
fn run_tool(cmd: &mut std::process::Command, progress: &Progress) -> Result<(), String> {
    use std::process::Stdio;
    let mut child = cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn().map_err(|e| format!("{}: {e}", cmd.get_program().to_string_lossy()))?;
    let errors = child.stderr.take();
    let reader = std::thread::spawn(move || {
        use std::io::{BufRead, BufReader};
        // All of it is read, or a tool with much to say would wait for ever.
        errors.map(|e| BufReader::new(e).split(b'\n').map_while(Result::ok).fold(None, |first: Option<Vec<u8>>, l| first.or(Some(l)))).unwrap_or_default().unwrap_or_default()
    });
    let ok = loop {
        if progress.stopped() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(t("Cancelled").to_string());
        }
        match child.try_wait() {
            Ok(Some(status)) => break status.success(),
            Ok(None) => std::thread::sleep(std::time::Duration::from_millis(40)),
            Err(e) => return Err(e.to_string()),
        }
    };
    let first = reader.join().unwrap_or_default();
    if ok {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&first).into_owned())
    }
}

fn paste_into(sources: Vec<PathBuf>, cut: bool, dir: &Path, progress: &Progress) -> JobDone {
    if !cut {
        let total = sources.iter().map(|s| leafy_core::fsio::size_of(s)).sum();
        progress.total.store(total, std::sync::atomic::Ordering::Relaxed);
    }
    let mut pairs = Vec::new();
    let back = |pairs: Vec<(PathBuf, PathBuf)>| (!pairs.is_empty()).then(|| if cut { Undo::Move(pairs) } else { Undo::Copies(pairs.into_iter().map(|p| p.1).collect()) });
    for (i, source) in sources.iter().enumerate() {
        let Some(name) = source.file_name().map(|n| n.to_string_lossy().into_owned()) else { continue };
        // Cut and pasted where it already is: it stays as it was.
        if !leafy_core::fsio::taken(source) || (cut && source.parent() == Some(dir)) {
            continue;
        }
        let target = leafy_core::fsio::free_copy_path(dir, &name);
        let r = if cut { leafy_core::fsio::relocate_with(source, &target, progress) } else { leafy_core::fsio::copy_with(source, &target, progress) };
        if let Err(e) = r {
            let status = if progress.stopped() { t("Cancelled").to_string() } else { format!("{}: {name}: {e}", t("Paste failed")) };
            return JobDone { status, left: if cut { sources[i..].to_vec() } else { Vec::new() }, sound: None, undo: back(pairs) };
        }
        pairs.push((source.clone(), target));
    }
    let count = leafy_core::i18n::counted(pairs.len(), ["item", "items"], ["element", "elementy", "elementów"]);
    JobDone { status: format!("{}: {count}", t(if cut { "Moved" } else { "Pasted" })), undo: back(pairs), ..Default::default() }
}

/// Always into a folder of its own, so nothing there is overwritten.
fn extract(archive: &Path, dir: &Path, progress: &Progress) -> Result<String, String> {
    let failed = |e: String| if progress.stopped() { e } else { format!("{}: {e}", t("Could not extract")) };
    let name = archive.file_name().unwrap_or_default().to_string_lossy();
    let folder = leafy_core::fsio::free_copy_path(dir, &archive_stem(&name));
    std::fs::create_dir(&folder).map_err(|e| failed(e.to_string()))?;
    let first = run_tool(std::process::Command::new("bsdtar").arg("-xf").arg(archive).arg("-C").arg(&folder), progress);
    let done = match first {
        Err(_) if !progress.stopped() => run_tool(std::process::Command::new("unzip").arg("-o").arg(archive).arg("-d").arg(&folder), progress).or(first),
        other => other,
    };
    match done {
        Ok(()) => Ok(format!("{}: {}", t("Extracted"), folder.file_name().unwrap_or_default().to_string_lossy())),
        Err(e) => {
            // Cancelled: the folder is ours and goes. After an error it keeps
            // what did come out; an empty folder is no use.
            let _ = if progress.stopped() { std::fs::remove_dir_all(&folder) } else { std::fs::remove_dir(&folder) };
            Err(failed(e))
        }
    }
}

fn pack(items: &[PathBuf], dir: &Path, progress: &Progress) -> Result<String, String> {
    let name = match items {
        [one] => one.file_name().unwrap_or_default().to_string_lossy().into_owned(),
        _ => t("Archive").to_string(),
    };
    let target = leafy_core::fsio::free_copy_path(dir, &format!("{name}.tar.gz"));
    let mut cmd = std::process::Command::new("tar");
    cmd.arg("-czf").arg(&target).arg("-C").arg(dir);
    // "./": a file called "--checkpoint-action=…" is a name, not an option.
    cmd.args(items.iter().filter_map(|p| p.file_name()).map(|n| Path::new(".").join(n)));
    if let Err(e) = run_tool(&mut cmd, progress) {
        let _ = std::fs::remove_file(&target);
        return Err(if progress.stopped() { e } else { format!("{}: {e}", t("Could not pack")) });
    }
    Ok(format!("{}: {}", t("Created"), target.file_name().unwrap_or_default().to_string_lossy()))
}

pub fn archive_kind(name: &str) -> Option<&'static str> {
    let lower = name.to_lowercase();
    if lower.ends_with(".tar.gz") || lower.ends_with(".tgz") {
        Some("tar.gz")
    } else if lower.ends_with(".tar.xz") || lower.ends_with(".txz") {
        Some("tar.xz")
    } else if lower.ends_with(".tar.bz2") || lower.ends_with(".tbz2") {
        Some("tar.bz2")
    } else if lower.ends_with(".tar.zst") {
        Some("tar.zst")
    } else if lower.ends_with(".zip") {
        Some("zip")
    } else if lower.ends_with(".7z") {
        Some("7z")
    } else if lower.ends_with(".rar") {
        Some("rar")
    } else if lower.ends_with(".tar") {
        Some("tar")
    } else {
        None
    }
}

pub fn archive_stem(name: &str) -> String {
    let lower = name.to_lowercase();
    for suffix in [
        ".tar.gz", ".tar.xz", ".tar.bz2", ".tar.zst", ".tgz", ".txz", ".tbz2", ".zip",
        ".7z", ".rar", ".tar",
    ] {
        if lower.ends_with(suffix) {
            return name[..name.len() - suffix.len()].to_string();
        }
    }
    name.to_string()
}

fn is_text(name: &str) -> bool {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_lowercase());
    matches!(
        ext.as_deref(),
        Some(
            "txt" | "md" | "json" | "py" | "sh" | "qml" | "lua" | "conf" | "log" | "csv"
                | "xml" | "html" | "css" | "js" | "ts" | "rs" | "c" | "h" | "toml" | "yaml"
                | "yml" | "ini" | "desktop" | "cfg"
        )
    )
}

fn list_dir(dir: &Path, show_hidden: bool, sort: SortBy) -> Result<Vec<FileEntry>, String> {
    let rd = std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let mut out = Vec::new();
    for ent in rd.flatten() {
        let path = ent.path();
        let md = ent.metadata().ok();
        let name = ent.file_name().to_string_lossy().into_owned();
        if !show_hidden && name.starts_with('.') {
            continue;
        }
        out.push(FileEntry {
            is_dir: md.as_ref().is_some_and(|m| m.is_dir()),
            size: md.as_ref().map(|m| m.len()),
            modified: md.as_ref().and_then(|m| m.modified().ok()),
            path,
            name,
        });
    }
    out.sort_by(|a, b| {
        b.is_dir.cmp(&a.is_dir).then_with(|| match sort {
            SortBy::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
            SortBy::Size => b.size.unwrap_or(0).cmp(&a.size.unwrap_or(0)),
            SortBy::Date => b.modified.cmp(&a.modified),
        })
    });
    Ok(out)
}

pub fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/"))
}

pub fn fmt_size(n: u64) -> String {
    if n < 1024 {
        format!("{n} B")
    } else if n < 1024 * 1024 {
        format!("{:.1} KiB", n as f64 / 1024.0)
    } else if n < 1024 * 1024 * 1024 {
        format!("{:.1} MiB", n as f64 / 1048576.0)
    } else {
        format!("{:.1} GiB", n as f64 / 1073741824.0)
    }
}

pub struct Place {
    pub label: &'static str,
    pub path: PathBuf,
}

pub fn places() -> Vec<Place> {
    let home = home_dir();
    let dir = leafy_core::paths::user_dir;
    vec![
        Place { label: "Home", path: home.clone() },
        Place { label: "Desktop", path: dir("DESKTOP", "Desktop") },
        Place { label: "Documents", path: dir("DOCUMENTS", "Documents") },
        Place { label: "Downloads", path: dir("DOWNLOAD", "Downloads") },
        Place { label: "Pictures", path: dir("PICTURES", "Pictures") },
        Place { label: "Music", path: dir("MUSIC", "Music") },
        Place { label: "Videos", path: dir("VIDEOS", "Videos") },
        Place { label: "Trash", path: leafy_core::fsio::home_trash().join("files") },
    ]
}

pub struct Layout {
    pub panel: Rect,
    pub close: Rect,
    pub back: Rect,
    pub fwd: Rect,
    pub up: Rect,
    pub new_btn: Rect,
    pub rename_btn: Rect,
    pub trash: Rect,
    pub copy: Rect,
    pub cut: Rect,
    pub paste: Rect,
    pub archive: Rect,
    pub search: Rect,
    pub sort: Rect,
    pub view: Rect,
    pub hidden: Rect,
    pub crumb: Rect,
    pub sidebar: Rect,
    pub places: Vec<Rect>,
    pub content: Rect,
    pub preview: Option<Rect>,
    pub status: Rect,
    pub scale: f32,
}

/// Places column metrics, as the settings' sidebar: rows of one group
/// touch, groups stand apart.
const SIDE_ROW: f32 = 46.0;
const SIDE_GAP: f32 = 2.0;
const SIDE_GROUP_GAP: f32 = 12.0;

/// `places()` index of the trash, a group of its own.
pub const TRASH_PLACE: usize = 7;

/// The places column's items where they are drawn (scrolled): the place
/// or drive, its card and, for a drive that can be unmounted, its eject
/// button. Places, then the trash, then the drives, each its own group.
pub fn side_rows(panel: &FilesPanel, layout: &Layout) -> Vec<(SideItem, Rect, Option<Rect>)> {
    let u = layout.scale;
    let col = layout.sidebar;
    let mut out = Vec::new();
    let mut y = col.y - panel.side_scroll;
    let row = |y: f32| Rect::new(col.x, y, col.w, SIDE_ROW * u);
    for i in 0..places().len() {
        if i == TRASH_PLACE {
            y += (SIDE_GROUP_GAP - SIDE_GAP) * u;
        }
        out.push((SideItem::Place(i), row(y), None));
        y += (SIDE_ROW + SIDE_GAP) * u;
    }
    y += (SIDE_GROUP_GAP - SIDE_GAP) * u;
    for (i, d) in panel.drives.iter().enumerate() {
        let r = row(y);
        let b = 32.0 * u;
        let eject = d.ejectable().then(|| Rect::new(r.right() - 7.0 * u - b, r.y + (r.h - b) * 0.5, b, b));
        out.push((SideItem::Drive(i), r, eject));
        y += (SIDE_ROW + SIDE_GAP) * u;
    }
    out
}

/// How far the places column can scroll.
pub fn side_max(panel: &FilesPanel, layout: &Layout) -> f32 {
    let rows = side_rows(panel, layout);
    let bottom = rows.last().map_or(0.0, |(_, r, _)| r.bottom() + panel.side_scroll);
    (bottom - layout.sidebar.bottom()).max(0.0)
}

/// The window's content: `screen` is the whole window (the compositor draws
/// the title bar above it).
pub fn layout_for(screen: Rect, scale: f32) -> Layout {
    let panel = screen;
    // glitter-files: 42 px round tools, a pill path bar and search, the
    // places in a 240 px column of 44 px rows; actions sit with the status.
    let pad = 14.0 * scale;
    let y = panel.y + pad;
    let bh = 42.0 * scale;
    let gap = 6.0 * scale;
    // Buttons that belong together touch like the top bar's modules.
    let join = SEG_GAP * scale;
    let mut x = panel.x + pad;
    let back = Rect::new(x, y, bh, bh);
    x += bh + join;
    let fwd = Rect::new(x, y, bh, bh);
    x += bh + join;
    let up = Rect::new(x, y, bh, bh);
    x += bh + gap * 2.0;
    let view = Rect::new(panel.right() - pad - bh, y, bh, bh);
    let sort = Rect::new(view.x - join - bh, y, bh, bh);
    let hidden = Rect::new(sort.x - join - bh, y, bh, bh);
    let new_btn = Rect::new(hidden.x - join - bh, y, bh, bh);
    let search_w = (200.0 * scale).min(((new_btn.x - gap * 2.0) - x) * 0.4);
    let search = Rect::new(new_btn.x - gap * 2.0 - search_w, y, search_w, bh);
    let crumb = Rect::new(x, y, (search.x - gap - x).max(80.0), bh);

    let sh = 40.0 * scale;
    let status = Rect::new(panel.x + pad, panel.bottom() - pad * 0.5 - sh, panel.w - pad * 2.0, sh);
    let ab = 36.0 * scale;
    let ay = status.y + (sh - ab) * 0.5;
    let mut ax = status.right() - ab;
    let mut next = |apart: bool| {
        let r = Rect::new(ax, ay, ab, ab);
        ax -= ab + if apart { gap * 2.0 } else { join };
        r
    };
    // Two groups: [copy cut paste] [rename archive trash].
    let trash = next(false);
    let archive = next(false);
    let rename_btn = next(true);
    let paste = next(false);
    let cut = next(false);
    let copy = next(false);

    let top = y + bh + 14.0 * scale;
    let sidebar_w = (220.0 * scale).min(panel.w * 0.28);
    let sidebar = Rect::new(panel.x + pad, top, sidebar_w, status.y - 8.0 * scale - top);
    let mut place_rects = Vec::new();
    let mut py = sidebar.y;
    for i in 0..places().len() {
        if i == TRASH_PLACE {
            py += (SIDE_GROUP_GAP - SIDE_GAP) * scale;
        }
        place_rects.push(Rect::new(sidebar.x, py, sidebar.w, SIDE_ROW * scale));
        py += (SIDE_ROW + SIDE_GAP) * scale;
    }
    let content = Rect::new(
        sidebar.right() + 12.0 * scale,
        sidebar.y,
        panel.right() - pad - (sidebar.right() + 12.0 * scale),
        sidebar.h,
    );
    // The preview is a side overlay, so the library keeps the full width when
    // it is hidden (Glitter only opens the side panel on demand).
    let preview = None;

    Layout {
        panel,
        close: Rect::default(),
        back,
        fwd,
        up,
        new_btn,
        rename_btn,
        trash,
        copy,
        cut,
        paste,
        archive,
        search,
        sort,
        view,
        hidden,
        crumb,
        sidebar,
        places: place_rects,
        content,
        preview,
        status,
        scale,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilesHit {
    Close,
    Back,
    Fwd,
    Up,
    New,
    Rename,
    Trash,
    Copy,
    Cut,
    Paste,
    Archive,
    Search,
    Sort,
    View,
    Hidden,
    Place(usize),
    /// `FilesPanel::drives[i]`: open it (mounting it first).
    Drive(usize),
    /// Unmount drive `i` (and power it off when removable).
    Eject(usize),
    Entry(usize),
    Outside,
    Chrome,
}

pub fn hit(panel: &FilesPanel, layout: &Layout, x: f32, y: f32) -> FilesHit {
    if !layout.panel.contains(x, y) {
        return FilesHit::Outside;
    }
    if layout.back.contains(x, y) {
        return FilesHit::Back;
    }
    if layout.fwd.contains(x, y) {
        return FilesHit::Fwd;
    }
    if layout.up.contains(x, y) {
        return FilesHit::Up;
    }
    if layout.new_btn.contains(x, y) {
        return FilesHit::New;
    }
    if panel.own_actions > 0.0 && layout.status.contains(x, y) {
        return FilesHit::Chrome;
    }
    if layout.rename_btn.contains(x, y) {
        return FilesHit::Rename;
    }
    if layout.trash.contains(x, y) {
        return FilesHit::Trash;
    }
    if layout.copy.contains(x, y) {
        return FilesHit::Copy;
    }
    if layout.cut.contains(x, y) {
        return FilesHit::Cut;
    }
    if layout.paste.contains(x, y) {
        return FilesHit::Paste;
    }
    if layout.archive.contains(x, y) {
        return FilesHit::Archive;
    }
    if layout.search.contains(x, y) {
        return FilesHit::Search;
    }
    if layout.sort.contains(x, y) {
        return FilesHit::Sort;
    }
    if layout.view.contains(x, y) {
        return FilesHit::View;
    }
    if layout.hidden.contains(x, y) {
        return FilesHit::Hidden;
    }
    if layout.search.contains(x, y) {
        return FilesHit::Search;
    }
    if layout.sidebar.contains(x, y) {
        for (item, rect, eject) in side_rows(panel, layout) {
            if eject.is_some_and(|e| e.contains(x, y)) {
                if let SideItem::Drive(i) = item {
                    return FilesHit::Eject(i);
                }
            }
            if rect.contains(x, y) {
                return match item {
                    SideItem::Place(i) => FilesHit::Place(i),
                    SideItem::Drive(i) => FilesHit::Drive(i),
                };
            }
        }
        return FilesHit::Chrome;
    }
    for (rect, visible) in &panel.rows {
        if rect.contains(x, y) {
            return FilesHit::Entry(*visible);
        }
    }
    FilesHit::Chrome
}

/// Space between the buttons of one group (the top bar's module spacing).
const SEG_GAP: f32 = 3.0;

/// Where a button sits in a row of connected buttons.
#[derive(Clone, Copy, PartialEq)]
enum Seg {
    Alone,
    First,
    Middle,
    Last,
}

impl Seg {
    /// The place of button `i` of `n` in a group.
    fn of(i: usize, n: usize) -> Self {
        match (i == 0, i + 1 == n) {
            (true, true) => Seg::Alone,
            (true, false) => Seg::First,
            (false, true) => Seg::Last,
            _ => Seg::Middle,
        }
    }

    /// Round outside (0.3 × height when switched on), the theme's inner
    /// radius where it meets a neighbour — as the top bar's modules.
    fn corners(self, rect: Rect, active: bool, theme: &Theme, scale: f32) -> leafy_render::Corners {
        let outer = if active { rect.h * 0.3 } else { rect.h * 0.5 };
        let inner = (theme.inner_radius() * scale).min(outer);
        let first = matches!(self, Seg::Alone | Seg::First);
        let last = matches!(self, Seg::Alone | Seg::Last);
        leafy_render::Corners::segment(outer, inner, first, last, false)
    }
}

/// The glass edge on a card, when the theme draws one (`Theme::rim`, the
/// settings' "edge" slider), as on every other Leafy surface.
fn rim(scene: &mut Scene, theme: &Theme, rect: Rect, corners: leafy_render::Corners) {
    if let Some(g) = theme.rim(1.0) {
        scene.push_glass_corners(rect, corners, g);
    }
}

/// A place's icon and the pastel hue of its circle.
fn place_look(index: usize) -> (char, f32) {
    match index {
        0 => (crate::icon::HOUSE, 260.0),
        1 => (crate::icon::DESKTOP, 205.0),
        2 => (crate::icon::FILE_TEXT, 235.0),
        3 => (crate::icon::DOWNLOAD, 145.0),
        4 => (crate::icon::IMAGE, 345.0),
        5 => (crate::icon::MUSIC_NOTES, 305.0),
        6 => (crate::icon::FILM_STRIP, 25.0),
        TRASH_PLACE => (crate::icon::TRASH, 55.0),
        _ => (crate::icon::FOLDER, 90.0),
    }
}

/// The places and drives as the settings' sidebar: cards in groups with
/// small inner corners, a pastel icon circle, the open one tonal; a drive
/// has its size on a second line and an eject button when it can go.
#[allow(clippy::too_many_arguments)]
fn paint_side(panel: &FilesPanel, layout: &Layout, theme: &Theme, text: &mut TextEngine, quads: &mut Vec<TextQuad>, scene: &mut Scene, scale: f32) {
    let col = layout.sidebar;
    let hover = panel.hover;
    let rows = side_rows(panel, layout);
    let group = |i: usize| match rows[i].0 {
        SideItem::Place(p) if p == TRASH_PLACE => 1,
        SideItem::Place(_) => 0,
        SideItem::Drive(_) => 2,
    };
    let places = places();
    // The drive the open folder is on (the deepest mount), unless a place
    // already stands for it.
    let on_place = places.iter().any(|p| p.path == panel.current) || panel.current.starts_with(home_dir());
    let on_drive = (!on_place)
        .then(|| {
            panel.drives.iter().enumerate().filter_map(|(i, d)| d.path.as_ref().filter(|p| panel.current.starts_with(p)).map(|p| (i, p.as_os_str().len()))).max_by_key(|(_, n)| *n).map(|(i, _)| i)
        })
        .flatten();
    for (i, (item, r, eject)) in rows.iter().enumerate() {
        // Cut at the column's edges, fading as it leaves.
        let v = ((r.bottom().min(col.bottom()) - r.y.max(col.y)) / r.h.max(1.0)).clamp(0.0, 1.0);
        if v <= 0.0 {
            continue;
        }
        let st = scene.cmds.len();
        let first = i == 0 || group(i - 1) != group(i);
        let last = i + 1 == rows.len() || group(i + 1) != group(i);
        let big = (r.h * 0.36).min(18.0 * scale);
        let small = 5.0 * scale;
        let corners = leafy_render::Corners::segment(big, small, first, last, true);
        let (glyph, hue, label, detail, here, mounted) = match *item {
            SideItem::Place(p) => {
                let (g, h) = place_look(p);
                (g, h, leafy_core::i18n::t(places[p].label).to_string(), None, panel.current == places[p].path, true)
            }
            SideItem::Drive(d) => {
                let dr = &panel.drives[d];
                (crate::icon::HARD_DRIVE, 110.0, dr.label.clone(), Some(dr.detail()), on_drive == Some(d), dr.path.is_some())
            }
        };
        let lit = over(hover, *r) && !eject.is_some_and(|e| over(hover, e));
        let bg = if here {
            theme.roles.secondary_container
        } else if lit {
            theme.roles.container_high.with_alpha(0.8)
        } else {
            theme.roles.container_low.with_alpha(0.55)
        };
        scene.push_solid_corners(*r, corners, bg);
        rim(scene, theme, *r, corners);
        let fg = if here { theme.roles.on_secondary_container } else { theme.roles.on_surface };
        let sub_fg = if here { theme.roles.on_secondary_container.with_alpha(0.75) } else { theme.roles.on_surface_variant };
        let circle = (r.h * 0.66).min(32.0 * scale);
        let (cx, cy) = (r.x + 10.0 * scale, r.y + (r.h - circle) * 0.5);
        let tint = Color::from_oklch(leafy_core::color::Oklch::from_hue_deg(0.82, 0.11, hue));
        let circle_r = Rect::new(cx, cy, circle, circle);
        scene.push_solid(circle_r, circle * 0.5, if mounted { tint } else { tint.with_alpha(0.5) });
        crate::icon::draw(scene, text, quads, circle_r, glyph, circle * 0.5, Color::rgb(34, 34, 48), "");
        let tx = cx + circle + 12.0 * scale;
        let room = eject.map_or(r.right(), |e| e.x) - tx - 10.0 * scale;
        quads.clear();
        let name = fit_line(text, &label, 1, 13.5 * scale, room);
        match &detail {
            Some(sub) => {
                text.layout(&name, 1, 13.5 * scale, tx, r.y + r.h * 0.42, fg, quads);
                let sub = fit_line(text, sub, 0, 11.0 * scale, room);
                text.layout(&sub, 0, 11.0 * scale, tx, r.y + r.h * 0.72, sub_fg, quads);
            }
            None => {
                text.layout(&name, 1, 13.5 * scale, tx, r.y + r.h * 0.5 + 4.5 * scale, fg, quads);
            }
        }
        scene.push_text(quads, Some(col));
        if let Some(e) = eject {
            let on = over(hover, *e);
            let c = if on { theme.roles.on_surface.with_alpha(0.1) } else { theme.roles.on_surface.with_alpha(0.0) };
            scene.push_solid(*e, e.h * 0.5, c);
            crate::icon::draw(scene, text, quads, *e, crate::icon::EJECT, 15.0 * scale, sub_fg, "^");
        }
        if v < 0.999 {
            scene.fade_from(st, v * v);
        }
    }
}

/// A 42 px toolbar button: round when off, tonal with M3's 0.3 × height
/// corners when switched on.
fn tool(scene: &mut Scene, rect: Rect, active: bool, theme: &Theme, hover: Option<(f32, f32)>) {
    tool_seg(scene, rect, Seg::Alone, active, theme, hover, 1.0);
}

/// A toolbar button in a connected group.
fn tool_seg(scene: &mut Scene, rect: Rect, seg: Seg, active: bool, theme: &Theme, hover: Option<(f32, f32)>, scale: f32) {
    let lit = hover.is_some_and(|(x, y)| rect.contains(x, y));
    let corners = seg.corners(rect, active, theme, scale);
    let c = if active {
        let c = theme.roles.primary_container;
        if lit { c.mix(theme.roles.primary, 0.12) } else { c }
    } else if lit {
        theme.roles.container_highest.with_alpha(0.95)
    } else {
        theme.roles.container_high.with_alpha(0.7)
    };
    scene.push_solid_corners(rect, corners, c);
    rim(scene, theme, rect, corners);
}

/// Whether the pointer is over `r`.
fn over(hover: Option<(f32, f32)>, r: Rect) -> bool {
    hover.is_some_and(|(x, y)| r.contains(x, y))
}

/// The path as "Home › Music › Album", trimmed from the left to fit.
#[allow(clippy::too_many_arguments)]
fn paint_crumbs(panel: &FilesPanel, bar: Rect, theme: &Theme, text: &mut TextEngine, quads: &mut Vec<TextQuad>, scene: &mut Scene, scale: f32) {
    let home = home_dir();
    let mut parts: Vec<String> = Vec::new();
    // A trash is a place, not the folders it is kept in.
    let bin = leafy_core::fsio::trash_of(&panel.current).map(|b| b.join("files")).filter(|b| panel.current.starts_with(b));
    let rest = if let Some(bin) = &bin {
        parts.push(t("Trash").to_string());
        panel.current.strip_prefix(bin).map(Path::to_path_buf).unwrap_or_default()
    } else { match panel.current.strip_prefix(&home) {
        Ok(rest) => {
            parts.push(leafy_core::i18n::t("Home").to_string());
            rest.to_path_buf()
        }
        Err(_) => {
            parts.push("/".to_string());
            panel.current.strip_prefix("/").map(|p| p.to_path_buf()).unwrap_or_default()
        }
    } };
    parts.extend(rest.components().map(|c| c.as_os_str().to_string_lossy().into_owned()));
    let px = 13.0 * scale;
    let sep = "  ›  ";
    let max_w = bar.w - 32.0 * scale;
    let mut first = 0;
    let width = |text: &TextEngine, from: usize| -> f32 {
        let mut w = if from > 0 { text.measure("…  ›  ", 0, px) } else { 0.0 };
        for (i, part) in parts.iter().enumerate().skip(from) {
            if i > from {
                w += text.measure(sep, 0, px);
            }
            w += text.measure(part, if i + 1 == parts.len() { 1 } else { 0 }, px);
        }
        w
    };
    while first + 1 < parts.len() && width(text, first) > max_w {
        first += 1;
    }
    quads.clear();
    let mut x = bar.x + 16.0 * scale;
    let base = bar.y + bar.h * 0.5 + 4.5 * scale;
    if first > 0 {
        x += text.layout("…  ›  ", 0, px, x, base, theme.roles.on_surface_variant, quads);
    }
    for (i, part) in parts.iter().enumerate().skip(first) {
        if i > first {
            x += text.layout(sep, 0, px, x, base, theme.roles.outline, quads);
        }
        let last = i + 1 == parts.len();
        let shown = if last { fit_line(text, part, 1, px, (bar.right() - 16.0 * scale - x).max(0.0)) } else { part.clone() };
        x += text.layout(&shown, if last { 1 } else { 0 }, px, x, base, if last { theme.roles.on_surface } else { theme.roles.on_surface_variant }, quads);
    }
    scene.push_text(quads, Some(bar));
}

/// The icon for a file, by its extension.
pub fn file_glyph(name: &str) -> char {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "bmp" | "avif" | "heic" | "tiff" => crate::icon::FILE_IMAGE,
        "mp3" | "flac" | "ogg" | "opus" | "wav" | "m4a" | "aac" => crate::icon::FILE_AUDIO,
        "mp4" | "mkv" | "webm" | "mov" | "avi" | "m4v" => crate::icon::FILE_VIDEO,
        "pdf" => crate::icon::FILE_PDF,
        "rs" | "py" | "js" | "ts" | "c" | "h" | "cpp" | "go" | "java" | "sh" | "qml" | "json" | "toml" | "yaml" | "yml" | "html" | "css" => crate::icon::FILE_CODE,
        _ if archive_kind(name).is_some() => crate::icon::FILE_ZIP,
        _ if is_text(name) => crate::icon::FILE_TEXT,
        _ => crate::icon::FILE,
    }
}

fn fit_line(text: &TextEngine, value: &str, font: u8, px: f32, max_width: f32) -> String {
    if text.measure(value, font, px) <= max_width {
        return value.to_string();
    }
    let mut out = String::new();
    for ch in value.chars() {
        if text.measure(&format!("{out}{ch}…"), font, px) > max_width {
            break;
        }
        out.push(ch);
    }
    format!("{out}…")
}

pub fn draw_folder(scene: &mut Scene, rect: Rect, theme: &Theme, scale: f32) {
    // Glitter's folder: a tab and a body, both scaled with the icon.
    let _ = scale;
    let (w, h) = (rect.w, rect.h);
    scene.push_solid(
        Rect::new(rect.x, rect.y + h * 0.06, w * 0.44, h * 0.34),
        w * 0.1,
        theme.roles.primary.mix(theme.roles.surface, 0.35),
    );
    scene.push_solid(Rect::new(rect.x, rect.y + h * 0.22, w, h * 0.78), w * 0.16, theme.roles.primary);
}

#[allow(clippy::too_many_arguments)]
pub fn paint(
    panel: &mut FilesPanel,
    screen: Rect,
    theme: &Theme,
    text: &mut TextEngine,
    quads: &mut Vec<TextQuad>,
    scene: &mut Scene,
    scale: f32,
) {
    if !panel.open {
        return;
    }
    let layout = layout_for(screen, scale);
    let hover = panel.hover;

    let can_back = !panel.back.is_empty();
    let can_fwd = !panel.fwd.is_empty();
    let can_up = panel.current.parent().is_some();
    for (i, (btn, glyph, label, enabled)) in [
        (layout.back, crate::icon::CARET_LEFT, "<", can_back),
        (layout.fwd, crate::icon::CARET_RIGHT, ">", can_fwd),
        (layout.up, crate::icon::ARROW_UP, "^", can_up),
    ]
    .into_iter()
    .enumerate()
    {
        tool_seg(scene, btn, Seg::of(i, 3), false, theme, if enabled { hover } else { None }, scale);
        let c = if enabled { theme.roles.on_surface } else { theme.roles.on_surface.with_alpha(0.35) };
        crate::icon::draw(scene, text, quads, btn, glyph, 16.0 * scale, c, label);
    }

    // Path bar: the folders as segments, the last one stronger.
    scene.push_solid(layout.crumb, layout.crumb.h * 0.5, theme.roles.container_high.with_alpha(0.7));
    rim(scene, theme, layout.crumb, leafy_render::Corners::uniform(layout.crumb.h * 0.5));
    paint_crumbs(panel, layout.crumb, theme, text, quads, scene, scale);

    // Search.
    let searching = !panel.query.is_empty();
    if panel.searching {
        scene.push_solid(layout.search, layout.search.h * 0.5, theme.roles.primary);
        let inner = Rect::new(layout.search.x + 2.0 * scale, layout.search.y + 2.0 * scale, layout.search.w - 4.0 * scale, layout.search.h - 4.0 * scale);
        scene.push_solid(inner, inner.h * 0.5, theme.roles.container_highest);
    } else {
        tool(scene, layout.search, false, theme, hover);
    }
    let glass_r = Rect::new(layout.search.x + 6.0 * scale, layout.search.y, 30.0 * scale, layout.search.h);
    crate::icon::draw(scene, text, quads, glass_r, crate::icon::MAGNIFYING_GLASS, 15.0 * scale, theme.roles.on_surface_variant, "");
    quads.clear();
    let typed = if panel.searching { format!("{}|", panel.query) } else { panel.query.clone() };
    let q = if searching || panel.searching { typed.as_str() } else { leafy_core::i18n::t("Search this folder") };
    let q_x = glass_r.right() + 2.0 * scale;
    let shown = fit_line(text, q, 0, 13.0 * scale, layout.search.right() - q_x - 14.0 * scale);
    text.layout(
        &shown,
        0,
        13.0 * scale,
        q_x,
        layout.search.y + layout.search.h * 0.5 + 4.5 * scale,
        if searching || panel.searching { theme.roles.on_surface } else { theme.roles.on_surface_variant },
        quads,
    );
    scene.push_text(quads, Some(layout.search));

    // Tools: new folder, hidden files, sort, grid/list. A switched-on tool
    // is a tonal square-ish button (radius 0.3 × height), off ones round.
    for (i, (btn, glyph, label, active)) in [
        (layout.new_btn, crate::icon::FOLDER_PLUS, "+", false),
        (layout.hidden, if panel.show_hidden { crate::icon::EYE } else { crate::icon::EYE_SLASH }, "H", panel.show_hidden),
        (layout.sort, crate::icon::ARROWS_DOWN_UP, "S", panel.sort != SortBy::Name),
        (layout.view, if panel.grid { crate::icon::SQUARES_FOUR } else { crate::icon::LIST }, "V", false),
    ]
    .into_iter()
    .enumerate()
    {
        tool_seg(scene, btn, Seg::of(i, 4), active, theme, hover, scale);
        let c = if active { theme.roles.on_primary_container } else { theme.roles.on_surface };
        crate::icon::draw(scene, text, quads, btn, glyph, 17.0 * scale, c, label);
    }

    paint_side(panel, &layout, theme, text, quads, scene, scale);

    // The listing on a card like the settings' rows.
    let card = leafy_render::Corners::uniform(18.0 * scale);
    scene.push_solid_corners(layout.content, card, theme.roles.container_low.with_alpha(0.55));
    rim(scene, theme, layout.content, card);
    panel.rows.clear();
    let start = scene.cmds.len();
    // The preview has its own column: it must not lie on the files.
    let mut listing = layout_for(screen, scale);
    listing.content = listing_area(panel, &layout);
    if panel.grid {
        paint_grid(panel, &listing, theme, text, quads, scene, scale);
    } else {
        paint_list(panel, &listing, theme, text, quads, scene, scale);
    }
    scene.clip_from(start, listing.content);
    if panel.scroll_max > 0.0 {
        let c = listing.content;
        let track = Rect::new(c.right() - 7.0 * scale, c.y + 10.0 * scale, 4.0 * scale, c.h - 20.0 * scale);
        let h = (track.h * c.h / (c.h + panel.scroll_max)).max(32.0 * scale);
        let y = track.y + (track.h - h) * (panel.drawn / panel.scroll_max);
        scene.push_solid(Rect::new(track.x, y, track.w, h), track.w * 0.5, theme.roles.on_surface_variant.with_alpha(0.4));
    }
    if let Some(r) = panel.drop {
        // Where the dragged files would land.
        let c = leafy_render::Corners::uniform(14.0 * scale);
        let i = 2.0 * scale;
        let hole = Rect::new(r.x + i, r.y + i, r.w - 2.0 * i, r.h - 2.0 * i);
        scene.push_solid_corners(r, c, theme.roles.primary.with_alpha(0.16));
        scene.push_ring_corners(r, c, hole, leafy_render::Corners::uniform(12.0 * scale), theme.roles.primary);
    }
    // The selection rectangle.
    if let Some((x0, y0, x1, y1)) = panel.band {
        let band = Rect::new(x0.min(x1), y0.min(y1), (x1 - x0).abs(), (y1 - y0).abs()).intersection(layout.content);
        if band.w > 1.0 && band.h > 1.0 {
            let r = 6.0 * scale;
            scene.push_solid(band, r, theme.roles.primary.with_alpha(0.16));
            let hole = Rect::new(band.x + 1.5 * scale, band.y + 1.5 * scale, (band.w - 3.0 * scale).max(0.0), (band.h - 3.0 * scale).max(0.0));
            scene.push_ring_corners(band, leafy_render::Corners::uniform(r), hole, leafy_render::Corners::uniform((r - 1.5 * scale).max(0.0)), theme.roles.primary.with_alpha(0.7));
        }
    }

    if let Some(draft) = &panel.renaming {
        let box_rect = Rect::new(
            layout.panel.x + layout.panel.w * 0.5 - 210.0 * scale,
            layout.status.y - 48.0 * scale,
            420.0 * scale,
            38.0 * scale,
        );
        scene.push_solid(box_rect, 12.0 * scale, theme.roles.container_high);
        quads.clear();
        text.layout(
            &format!("{}: {draft}", leafy_core::i18n::t("Rename")),
            0,
            12.0 * scale,
            box_rect.x + 12.0 * scale,
            box_rect.y + 24.0 * scale,
            theme.roles.on_surface,
            quads,
        );
        text.layout(
            leafy_core::i18n::t("Enter saves · Esc cancels"),
            1,
            9.0 * scale,
            box_rect.right() - 150.0 * scale,
            box_rect.y + 24.0 * scale,
            theme.roles.on_surface_variant,
            quads,
        );
        scene.push_text(quads, Some(box_rect));
    }

    // Actions on the selection, beside the status line.
    let picked = panel.selected_entry().is_some() || !panel.marked.is_empty();
    let can_paste = !panel.clipboard.is_empty();
    let shown = if panel.own_actions > 0.0 { 0 } else { 6 };
    for (i, (btn, glyph, label, enabled, danger)) in [
        (layout.copy, crate::icon::COPY, "C", picked, false),
        (layout.cut, crate::icon::SCISSORS, "X", picked, false),
        (layout.paste, crate::icon::CLIPBOARD, "V", can_paste, false),
        (layout.rename_btn, crate::icon::PENCIL, "R", picked, false),
        (layout.archive, crate::icon::FILE_ZIP, "Z", picked, false),
        (layout.trash, crate::icon::TRASH, "T", picked, true),
    ]
    .into_iter()
    .take(shown)
    .enumerate()
    {
        let lit = enabled && over(hover, btn);
        let bg = if danger && enabled {
            theme.roles.error.with_alpha(if lit { 0.26 } else { 0.14 })
        } else if lit {
            theme.roles.container_highest.with_alpha(0.95)
        } else {
            theme.roles.container_high.with_alpha(if enabled { 0.7 } else { 0.35 })
        };
        let corners = Seg::of(i % 3, 3).corners(btn, false, theme, scale);
        scene.push_solid_corners(btn, corners, bg);
        rim(scene, theme, btn, corners);
        let fg = if danger { theme.roles.error } else { theme.roles.on_surface };
        crate::icon::draw(scene, text, quads, btn, glyph, 15.0 * scale, if enabled { fg } else { fg.with_alpha(0.35) }, label);
    }
    let actions_x = if panel.own_actions > 0.0 { layout.status.right() - panel.own_actions } else { layout.copy.x };
    let status_w = (actions_x - 12.0 * scale - layout.status.x).max(0.0);
    let status_rect = Rect::new(layout.status.x, layout.status.y, status_w, layout.status.h);
    let line = if !panel.status.is_empty() {
        panel.status.clone()
    } else if panel.marked.len() > 1 {
        leafy_core::i18n::counted(panel.marked.len(), ["selected", "selected"], ["zaznaczony", "zaznaczone", "zaznaczonych"])
    } else {
        let count = leafy_core::i18n::counted(panel.visible.len(), ["item", "items"], ["element", "elementy", "elementów"]);
        match panel.free_space() {
            Some(free) => format!("{count} · {} {}", fmt_size(free), leafy_core::i18n::t("free")),
            None => count,
        }
    };
    quads.clear();
    text.layout(
        &fit_line(text, &line, 0, 12.5 * scale, status_w - 8.0 * scale),
        0,
        12.5 * scale,
        status_rect.x + 6.0 * scale,
        status_rect.y + status_rect.h * 0.5 + 4.5 * scale,
        theme.roles.on_surface_variant,
        quads,
    );
    scene.push_text(quads, Some(status_rect));

    let preview_rect = if listing.content.w < layout.content.w {
        Some(Rect::new(listing.content.right(), layout.content.y + 8.0 * scale, PREVIEW_W * scale - 8.0 * scale, layout.content.h - 16.0 * scale))
    } else {
        layout.preview
    };
    if let Some(preview_rect) = preview_rect {
        scene.push_solid(
            preview_rect,
            14.0 * scale,
            theme.roles.container_low.with_alpha(0.55),
        );
        quads.clear();
        text.layout(
            leafy_core::i18n::t("Preview"),
            1,
            10.5 * scale,
            preview_rect.x + 12.0 * scale,
            preview_rect.y + 20.0 * scale,
            theme.roles.on_surface_variant,
            quads,
        );
        let name = panel
            .selected
            .and_then(|sel| panel.visible.get(sel))
            .and_then(|idx| panel.entries.get(*idx))
            .map(|e| e.name.clone())
            .unwrap_or_default();
        text.layout(
            &fit_line(text, &name, 1, 12.0 * scale, preview_rect.w - 24.0 * scale),
            1,
            12.0 * scale,
            preview_rect.x + 12.0 * scale,
            preview_rect.y + 40.0 * scale,
            theme.roles.on_surface,
            quads,
        );
        scene.push_text(quads, Some(preview_rect));
        if !panel.preview.is_empty() {
            let mut y = preview_rect.y + 62.0 * scale;
            for line in panel.preview.lines().take(26) {
                quads.clear();
                text.layout(
                    &fit_line(text, line, 0, 9.5 * scale, preview_rect.w - 24.0 * scale),
                    0,
                    9.5 * scale,
                    preview_rect.x + 12.0 * scale,
                    y,
                    theme.roles.on_surface_variant,
                    quads,
                );
                scene.push_text(quads, Some(preview_rect));
                y += 13.0 * scale;
                if y > preview_rect.bottom() - 10.0 * scale {
                    break;
                }
            }
        }
    }

    if panel.visible.is_empty() {
        quads.clear();
        let label = t(if !panel.query.is_empty() {
            "No matching files"
        } else if leafy_core::fsio::trash_of(&panel.current).is_some() {
            "The Trash is empty"
        } else {
            "This folder is empty"
        });
        text.layout(
            label,
            0,
            12.0 * scale,
            layout.content.x + 16.0 * scale,
            layout.content.y + 30.0 * scale,
            theme.roles.on_surface_variant,
            quads,
        );
        scene.push_text(quads, Some(layout.content));
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_list(
    panel: &mut FilesPanel,
    layout: &Layout,
    theme: &Theme,
    text: &mut TextEngine,
    quads: &mut Vec<TextQuad>,
    scene: &mut Scene,
    scale: f32,
) {
    let row_h = 42.0 * scale;
    let view = layout.content.h - 12.0 * scale;
    if std::mem::take(&mut panel.reveal) {
        panel.ensure_visible(1, row_h, view);
    }
    panel.set_range(panel.visible.len(), row_h, view);
    let first = (panel.drawn / row_h) as usize;
    let mut y = layout.content.y + 6.0 * scale + first as f32 * row_h - panel.drawn;
    let fit = (view / row_h) as usize + 2;
    for (vi, &ei) in panel.visible.iter().enumerate().skip(first).take(fit) {
        let Some(e) = panel.entries.get(ei) else { continue };
        let row = Rect::new(
            layout.content.x + 6.0 * scale,
            y,
            layout.content.w - 12.0 * scale,
            row_h - 3.0 * scale,
        );
        panel.rows.push((row.intersection(layout.content), vi));
        if panel.is_marked(vi) {
            scene.push_solid(row, row.h * 0.5, theme.roles.secondary_container.with_alpha(0.9));
        } else if panel.band.is_none() && over(panel.hover, row) {
            scene.push_solid(row, row.h * 0.5, theme.roles.on_surface.with_alpha(0.06));
        }
        if e.is_dir {
            draw_folder(
                scene,
                Rect::new(row.x + 8.0 * scale, row.y + row.h * 0.5 - 8.0 * scale, 20.0 * scale, 16.0 * scale),
                theme,
                scale,
            );
        } else {
            let ic = Rect::new(row.x + 6.0 * scale, row.y, 22.0 * scale, row.h);
            crate::icon::draw(scene, text, quads, ic, file_glyph(&e.name), 16.0 * scale, theme.roles.on_surface_variant, "");
        }
        quads.clear();
        text.layout(
            &fit_line(text, &e.name, 0, 13.0 * scale, row.w - 160.0 * scale),
            0,
            13.0 * scale,
            row.x + 40.0 * scale,
            row.y + row.h * 0.5 + 4.0 * scale,
            theme.roles.on_surface,
            quads,
        );
        if !e.is_dir {
            let size = e.size.map(fmt_size).unwrap_or_default();
            let width = text.measure(&size, 0, 10.5 * scale);
            text.layout(
                &size,
                0,
                10.5 * scale,
                row.right() - width - 12.0 * scale,
                row.y + row.h * 0.5 + 4.0 * scale,
                theme.roles.on_surface_variant,
                quads,
            );
        }
        scene.push_text(quads, Some(row));
        y += row_h;
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_grid(
    panel: &mut FilesPanel,
    layout: &Layout,
    theme: &Theme,
    text: &mut TextEngine,
    quads: &mut Vec<TextQuad>,
    scene: &mut Scene,
    scale: f32,
) {
    let cell_h = 112.0 * scale;
    let (cols, _) = grid_shape(layout, true, scale);
    // The cells share the whole width: no strip left over at the right.
    let cell_w = (layout.content.w - 10.0 * scale) / cols as f32;
    let view = layout.content.h - 10.0 * scale;
    if std::mem::take(&mut panel.reveal) {
        panel.ensure_visible(cols, cell_h, view);
    }
    panel.set_range(panel.visible.len().div_ceil(cols), cell_h, view);
    let start_row = (panel.drawn / cell_h) as usize;
    let rows_fit = (view / cell_h) as usize + 2;
    for (vi, &ei) in panel.visible.iter().enumerate().skip(start_row * cols).take(cols * rows_fit) {
        let Some(e) = panel.entries.get(ei) else { continue };
        let slot = vi - start_row * cols;
        let col = slot % cols;
        let row_i = slot / cols;
        let cell = Rect::new(
            layout.content.x + 5.0 * scale + col as f32 * cell_w,
            layout.content.y + 5.0 * scale + (start_row + row_i) as f32 * cell_h - panel.drawn,
            cell_w - 6.0 * scale,
            cell_h - 6.0 * scale,
        );
        panel.rows.push((cell.intersection(layout.content), vi));
        if panel.is_marked(vi) {
            scene.push_solid(cell, 18.0 * scale, theme.roles.secondary_container.with_alpha(0.9));
        } else if panel.band.is_none() && over(panel.hover, cell) {
            scene.push_solid(cell, 18.0 * scale, theme.roles.on_surface.with_alpha(0.06));
        }
        if e.is_dir {
            draw_folder(
                scene,
                Rect::new(
                    cell.x + cell.w * 0.5 - 30.0 * scale,
                    cell.y + 12.0 * scale,
                    60.0 * scale,
                    50.0 * scale,
                ),
                theme,
                scale,
            );
        } else {
            // A tonal tile with the type's glyph (Glitter: radius 0.26 × w).
            let tile = Rect::new(cell.x + cell.w * 0.5 - 26.0 * scale, cell.y + 10.0 * scale, 52.0 * scale, 52.0 * scale);
            scene.push_solid(tile, tile.w * 0.26, theme.roles.container_high);
            crate::icon::draw(scene, text, quads, tile, file_glyph(&e.name), 24.0 * scale, theme.roles.primary, "");
        }
        quads.clear();
        let name = fit_line(text, &e.name, 0, 12.0 * scale, cell.w - 12.0 * scale);
        let width = text.measure(&name, 0, 12.0 * scale);
        text.layout(
            &name,
            0,
            12.0 * scale,
            cell.x + (cell.w - width) * 0.5,
            cell.y + 84.0 * scale,
            theme.roles.on_surface,
            quads,
        );
        scene.push_text(quads, Some(cell));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drives_are_read_from_lsblk_as_glitter_lists_them() {
        let json = r#"{"blockdevices": [
          {"name":"zram0","path":"/dev/zram0","pkname":null,"size":7884242944,"label":"zram0","mountpoint":"[SWAP]","mountpoints":["[SWAP]"],"fstype":"swap","type":"disk","rm":false,"hotplug":false},
          {"name":"nvme0n1","path":"/dev/nvme0n1","pkname":null,"size":256060514304,"label":null,"mountpoint":null,"mountpoints":[],"fstype":null,"type":"disk","rm":false,"hotplug":false,
           "children":[
            {"name":"nvme0n1p1","path":"/dev/nvme0n1p1","pkname":"nvme0n1","size":536870912,"label":null,"mountpoint":"/boot/efi","mountpoints":["/boot/efi"],"fstype":"vfat","type":"part","rm":false,"hotplug":false},
            {"name":"nvme0n1p2","path":"/dev/nvme0n1p2","pkname":"nvme0n1","size":255521509376,"label":null,"mountpoint":"/var/cache","mountpoints":["/var/cache","/var/log","/home","/"],"fstype":"btrfs","type":"part","rm":false,"hotplug":false}]},
          {"name":"sda","path":"/dev/sda","pkname":null,"size":64000000000,"label":null,"mountpoint":null,"mountpoints":[null],"fstype":null,"type":"disk","rm":true,"hotplug":true,
           "children":[
            {"name":"sda1","path":"/dev/sda1","pkname":"sda","size":63000000000,"label":"MIYOO","mountpoint":"/run/media/u/MIYOO","mountpoints":["/run/media/u/MIYOO"],"fstype":"vfat","type":"part","rm":true,"hotplug":true},
            {"name":"sda2","path":"/dev/sda2","pkname":"sda","size":900000000,"label":"DATA","mountpoint":null,"mountpoints":[null],"fstype":"ext4","type":"part","rm":true,"hotplug":true},
            {"name":"sda3","path":"/dev/sda3","pkname":"sda","size":1048576,"label":null,"mountpoint":null,"mountpoints":[null],"fstype":null,"type":"part","rm":true,"hotplug":true}]}
        ]}"#;
        let d = parse_drives(json);
        let names: Vec<&str> = d.iter().map(|d| d.label.as_str()).collect();
        // No swap, no EFI, no bare disk, no tiny unformatted partition.
        assert_eq!(names, ["File system", "MIYOO", "DATA"]);
        // A btrfs root mounted many times is the "/" one, and stays put.
        assert_eq!(d[0].path.as_deref(), Some(Path::new("/")));
        assert!(!d[0].ejectable());
        assert!(d[1].removable && d[1].ejectable() && d[1].disk == "/dev/sda");
        assert_eq!(d[2].path, None);
        assert!(!d[2].ejectable());
        assert!(d[2].detail().ends_with("Not mounted"), "{}", d[2].detail());
        assert!(parse_drives("not json").is_empty());
    }

    #[test]
    fn the_places_column_groups_scrolls_and_hits_drives() {
        let mut p = FilesPanel::default();
        let l = layout_for(Rect::new(0.0, 0.0, 900.0, 520.0), 1.0);
        p.drives = (0..6)
            .map(|i| Drive { label: format!("d{i}"), dev: format!("/dev/sd{i}"), path: Some(PathBuf::from(format!("/run/media/u/{i}"))), size: 1, fstype: "vfat".into(), removable: true, disk: String::new() })
            .collect();
        let rows = side_rows(&p, &l);
        assert_eq!(rows.len(), places().len() + 6);
        // The trash and the drives stand apart from the places.
        let gap = |a: usize, b: usize| rows[b].1.y - rows[a].1.bottom();
        assert!(gap(0, 1) < gap(TRASH_PLACE - 1, TRASH_PLACE));
        assert!(gap(0, 1) < gap(TRASH_PLACE, TRASH_PLACE + 1));
        // Too many for the column: it scrolls, and hits follow the scroll.
        let max = side_max(&p, &l);
        assert!(max > 0.0);
        p.side_scroll = max;
        let (item, r, eject) = side_rows(&p, &l).last().cloned().unwrap();
        assert_eq!(item, SideItem::Drive(5));
        assert!(r.bottom() <= l.sidebar.bottom() + 0.5);
        let e = eject.unwrap();
        assert_eq!(hit(&p, &l, e.x + 4.0, e.y + 4.0), FilesHit::Eject(5));
        assert_eq!(hit(&p, &l, r.x + 8.0, r.y + 8.0), FilesHit::Drive(5));
        assert!(e.right() <= r.right() && e.y >= r.y && e.bottom() <= r.bottom());
    }


    #[test]
    fn list_dir_sorts_dirs_first_and_hides_dotfiles() {
        let dir = std::env::temp_dir().join(format!("leafy-files-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("zeta")).unwrap();
        std::fs::write(dir.join("a.txt"), b"hi").unwrap();
        std::fs::write(dir.join(".hidden"), b"x").unwrap();
        let out = list_dir(&dir, false, SortBy::Name).unwrap();
        assert!(out[0].is_dir);
        assert_eq!(out.len(), 2);
        let file = out.iter().find(|e| e.name == "a.txt").unwrap();
        assert_eq!(file.size, Some(2));
        assert_eq!(list_dir(&dir, true, SortBy::Name).unwrap().len(), 3);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn layout_hit_up_and_places() {
        let mut p = FilesPanel::default();
        p.open = true;
        let screen = Rect::new(0.0, 0.0, 1600.0, 900.0);
        let l = layout_for(screen, 1.0);
        assert_eq!(hit(&p, &l, -5.0, 1.0), FilesHit::Outside);
        assert_eq!(hit(&p, &l, l.up.x + 4.0, l.up.y + 4.0), FilesHit::Up);
        assert_eq!(hit(&p, &l, l.places[0].x + 4.0, l.places[0].y + 4.0), FilesHit::Place(0));
    }

    #[test]
    fn rename_commits_on_disk() {
        let dir = std::env::temp_dir().join(format!("leafy-files-rename-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("old.txt"), b"x").unwrap();
        let mut p = FilesPanel::default();
        p.current = dir.clone();
        p.refresh();
        p.selected = p.visible.iter().position(|i| p.entries[*i].name == "old.txt");
        assert!(p.start_rename());
        p.renaming = Some("new.txt".into());
        p.commit_rename().unwrap();
        assert!(dir.join("new.txt").is_file());
        assert!(!dir.join("old.txt").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn copy_and_cut_paste_move_real_files() {
        let dir = std::env::temp_dir().join(format!("leafy-files-paste-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let src = dir.join("src");
        let dst = dir.join("dst");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::create_dir_all(&dst).unwrap();
        std::fs::write(src.join("note.txt"), b"hello").unwrap();
        let mut p = FilesPanel::default();
        p.current = src.clone();
        p.refresh();
        p.selected = p.visible.iter().position(|i| p.entries[*i].name == "note.txt");
        p.copy_selected(false);
        p.current = dst.clone();
        p.refresh();
        p.paste().unwrap();
        assert_eq!(std::fs::read(dst.join("note.txt")).unwrap(), b"hello");
        assert!(src.join("note.txt").exists());

        let mut p = FilesPanel::default();
        p.current = src.clone();
        p.refresh();
        p.selected = p.visible.iter().position(|i| p.entries[*i].name == "note.txt");
        p.copy_selected(true);
        p.current = dst.clone();
        p.refresh();
        p.paste().unwrap();
        assert!(!src.join("note.txt").exists());
        assert!(dst.join("note (copy).txt").exists());
        assert_eq!(p.status, "Moved: 1 item", "the result outlives the refresh");

        // Cut and pasted in place: nothing is renamed. Copied in place: twice.
        p.selected = p.visible.iter().position(|i| p.entries[*i].name == "note.txt");
        p.copy_selected(true);
        p.paste().unwrap();
        assert!(dst.join("note.txt").exists() && !dst.join("note (copy 2).txt").exists());
        p.copy_selected(false);
        p.paste().unwrap();
        assert!(dst.join("note (copy 2).txt").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_selection_follows_its_file_when_another_appears() {
        let dir = std::env::temp_dir().join(format!("leafy-files-follow-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for n in ["m", "n", "z"] {
            std::fs::write(dir.join(n), n).unwrap();
        }
        let mut p = FilesPanel::default();
        p.open_path(&dir);
        p.selected = Some(1);
        p.marked = [1, 2].into();
        std::fs::write(dir.join("a"), "").unwrap();
        p.refresh();
        let names: Vec<String> = p.picked().into_iter().map(|e| e.name).collect();
        assert_eq!(names, ["n", "z"]);
        assert_eq!(p.selected_entry().unwrap().name, "n");
        std::fs::remove_file(dir.join("n")).unwrap();
        p.refresh();
        assert!(p.selected_entry().is_none(), "not its neighbour");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_named_like_an_option_is_only_packed() {
        let dir = std::env::temp_dir().join(format!("leafy-files-opt-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let evil = "--checkpoint-action=exec=touch owned";
        for n in ["--checkpoint=1", evil, "b"] {
            std::fs::write(dir.join(n), n).unwrap();
        }
        let items: Vec<PathBuf> = ["--checkpoint=1", evil, "b"].iter().map(|n| dir.join(n)).collect();
        if pack(&items, &dir, &Progress::default()).is_ok() {
            assert!(!dir.join("owned").exists());
            assert!(dir.join("Archive.tar.gz").exists());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn archive_names_strip_every_supported_suffix() {
        assert_eq!(archive_stem("photos.tar.gz"), "photos");
        assert_eq!(archive_stem("docs.zip"), "docs");
        assert_eq!(archive_kind("docs.ZIP"), Some("zip"));
        assert_eq!(archive_stem("plain.txt"), "plain.txt");
        assert_eq!(archive_kind("plain.txt"), None);
    }

    #[test]
    fn history_and_new_folder() {
        let mut p = FilesPanel::default();
        let old = p.current.clone();
        p.current = std::env::temp_dir();
        p.refresh();
        p.go_up();
        p.go_back();
        assert!(!p.current.as_os_str().is_empty());
        let _ = old;
        let dir = std::env::temp_dir().join(format!("leafy-files-mk-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        p.current = dir.clone();
        p.refresh();
        p.new_folder().unwrap();
        assert!(dir.join("New folder").is_dir());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Width taken by the text preview, its margin included.
const PREVIEW_W: f32 = 278.0;

/// The part of the content the files are in: a text preview takes a column.
pub fn listing_area(panel: &FilesPanel, layout: &Layout) -> Rect {
    let c = layout.content;
    if panel.preview.is_empty() || c.w <= 560.0 * layout.scale {
        return c;
    }
    Rect::new(c.x, c.y, c.w - PREVIEW_W * layout.scale, c.h)
}

/// Entries per grid row and rows on screen for `layout` (for scrolling).
pub fn grid_shape(layout: &Layout, grid: bool, scale: f32) -> (usize, usize) {
    if grid {
        let cols = ((layout.content.w - 10.0 * scale) / (124.0 * scale)).floor().max(1.0) as usize;
        let rows = ((layout.content.h - 10.0 * scale) / (112.0 * scale)).floor().max(1.0) as usize;
        (cols, rows)
    } else {
        (1, ((layout.content.h - 12.0 * scale) / (42.0 * scale)).floor().max(1.0) as usize)
    }
}
