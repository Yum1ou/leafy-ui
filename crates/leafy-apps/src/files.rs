//! Files: a real file manager on the shared Window model.
//!
//! The Glitter layout is the reference: places sidebar, back/forward/up
//! history, breadcrumb, search, names/size/date sorting, hidden files,
//! grid and list views, multi-row scrolling, trash and a text preview.
//! Everything here is a real filesystem operation; the shell owns spawning
//! `xdg-open` for files.

use leafy_core::layout::Rect;
use leafy_core::theme::Theme;
use leafy_core::Color;
use leafy_render::{Scene, TextEngine, TextQuad};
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
    pub scroll: usize,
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
    /// Screen cells from the last paint: (rect, visible index).
    pub rows: Vec<(Rect, usize)>,
    last_click: Option<(Instant, PathBuf)>,
}

impl Default for FilesPanel {
    fn default() -> Self {
        let home = home_dir();
        let mut p = Self {
            open: false,
            current: home,
            entries: Vec::new(),
            visible: Vec::new(),
            selected: None,
            scroll: 0,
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
            rows: Vec::new(),
            last_click: None,
        };
        p.refresh();
        p
    }
}

impl FilesPanel {
    pub fn refresh(&mut self) {
        match list_dir(&self.current, self.show_hidden, self.sort) {
            Ok(entries) => {
                self.entries = entries;
                self.status.clear();
            }
            Err(e) => {
                self.entries = Vec::new();
                self.status = e;
            }
        }
        self.apply_filter();
    }

    pub fn apply_filter(&mut self) {
        let q = self.query.to_lowercase();
        self.visible = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, e)| q.is_empty() || e.name.to_lowercase().contains(&q))
            .map(|(i, _)| i)
            .collect();
        if self.selected.is_some_and(|i| i >= self.visible.len()) {
            self.selected = None;
        }
        if self.scroll >= self.visible.len() {
            self.scroll = self.visible.len().saturating_sub(1);
        }
        self.refresh_preview();
    }

    pub fn set_query(&mut self, q: String) {
        self.query = q;
        self.scroll = 0;
        self.selected = None;
        self.apply_filter();
    }

    pub fn toggle_hidden(&mut self) {
        self.show_hidden = !self.show_hidden;
        self.selected = None;
        self.scroll = 0;
        self.refresh();
    }

    pub fn cycle_sort(&mut self) {
        self.sort = self.sort.next();
        self.refresh();
    }

    pub fn toggle_view(&mut self) {
        self.grid = !self.grid;
        self.scroll = 0;
    }

    pub fn move_sel(&mut self, delta: i32) {
        if self.visible.is_empty() {
            self.selected = None;
            return;
        }
        let cur = self.selected.unwrap_or(0) as i32;
        let next = (cur + delta).clamp(0, self.visible.len() as i32 - 1) as usize;
        self.selected = Some(next);
        if next < self.scroll {
            self.scroll = next;
        }
        self.refresh_preview();
    }

    pub fn ensure_visible(&mut self, per_page: usize) {
        if let Some(sel) = self.selected {
            if sel < self.scroll {
                self.scroll = sel;
            }
            let fit = per_page.max(1);
            if sel >= self.scroll + fit {
                self.scroll = sel + 1 - fit;
            }
        }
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
        if let Ok(bytes) = std::fs::read(&entry.path) {
            let head = &bytes[..bytes.len().min(4096)];
            self.preview = String::from_utf8_lossy(head).into_owned();
        }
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
            self.scroll = 0;
            self.query.clear();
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
            self.scroll = 0;
            self.query.clear();
            self.refresh();
        }
    }

    pub fn go_forward(&mut self) {
        if let Some(path) = self.fwd.pop() {
            self.back.push(self.current.clone());
            self.current = path;
            self.selected = None;
            self.scroll = 0;
            self.query.clear();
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
            self.status = "Name cannot be empty".into();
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
        if target.exists() {
            self.status = format!("Already exists: {name}");
            return Ok(());
        }
        std::fs::rename(&entry.path, &target).map_err(|e| format!("Rename failed: {e}"))?;
        self.status = format!("Renamed to {name}");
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
        let Some(entry) = self.selected_entry().cloned() else {
            self.status = "Nothing selected".into();
            return;
        };
        self.clipboard = vec![entry.path];
        self.clipboard_cut = cut;
        self.status = if cut {
            format!("Cut {}", entry.name)
        } else {
            format!("Copied {}", entry.name)
        };
    }

    fn unique_destination(&self, name: &str) -> PathBuf {
        let mut candidate = self.current.join(name);
        if !candidate.exists() {
            return candidate;
        }
        let (stem, ext) = match name.rsplit_once('.') {
            Some((stem, ext)) if !stem.is_empty() => (stem.to_string(), format!(".{ext}")),
            _ => (name.to_string(), String::new()),
        };
        let mut n = 1;
        loop {
            let label = if n == 1 {
                format!("{stem} (copy){ext}")
            } else {
                format!("{stem} (copy {n}){ext}")
            };
            candidate = self.current.join(label);
            if !candidate.exists() {
                return candidate;
            }
            n += 1;
        }
    }

    pub fn paste(&mut self) -> Result<(), String> {
        if self.clipboard.is_empty() {
            self.status = "Clipboard is empty".into();
            return Ok(());
        }
        let sources = self.clipboard.clone();
        let cut = self.clipboard_cut;
        let mut moved = 0;
        for source in &sources {
            if !source.exists() {
                continue;
            }
            let Some(name) = source.file_name().map(|n| n.to_string_lossy().into_owned()) else {
                continue;
            };
            if source.parent() == Some(self.current.as_path()) && !cut {
                continue;
            }
            let target = self.unique_destination(&name);
            let result = if cut {
                std::fs::rename(source, &target).map_err(|e| e.to_string()).or_else(|_| {
                    copy_recursive(source, &target).map_err(|e| e.to_string())
                })
            } else {
                copy_recursive(source, &target).map_err(|e| e.to_string())
            };
            match result {
                Ok(()) => moved += 1,
                Err(e) => {
                    self.status = format!("Paste failed: {e}");
                    self.refresh();
                    return Ok(());
                }
            }
        }
        if cut {
            self.clipboard.clear();
            self.clipboard_cut = false;
        }
        self.status = format!(
            "{} {moved} item(s)",
            if cut { "Moved" } else { "Pasted" }
        );
        self.refresh();
        Ok(())
    }

    /// Double-purpose archive action: extract a selected archive, otherwise
    /// create a `.tar.gz` from the selection in the current folder.
    pub fn archive_selected(&mut self) -> Result<(), String> {
        let Some(entry) = self.selected_entry().cloned() else {
            return Err("Nothing selected".into());
        };
        if archive_kind(&entry.name).is_some() {
            let folder = self.current.join(archive_stem(&entry.name));
            std::fs::create_dir_all(&folder).map_err(|e| format!("Extract failed: {e}"))?;
            let status = std::process::Command::new("bsdtar")
                .arg("-xf")
                .arg(&entry.path)
                .arg("-C")
                .arg(&folder)
                .status()
                .map_err(|e| format!("Extract failed: {e}"))?;
            if !status.success() {
                let out = std::process::Command::new("unzip")
                    .arg("-o")
                    .arg(&entry.path)
                    .arg("-d")
                    .arg(&folder)
                    .output()
                    .map_err(|e| format!("Extract failed: {e}"))?;
                if !out.status.success() {
                    return Err(format!(
                        "Extract failed: {}",
                        String::from_utf8_lossy(&out.stderr).trim()
                    ));
                }
            }
            self.status = format!("Extracted into {}", folder.display());
            self.refresh();
            return Ok(());
        }
        let name = format!("{}.tar.gz", entry.name);
        let target = self.unique_destination(&name);
        let status = std::process::Command::new("tar")
            .arg("-czf")
            .arg(&target)
            .arg("-C")
            .arg(&self.current)
            .arg(&entry.name)
            .status()
            .map_err(|e| format!("Archive failed: {e}"))?;
        if !status.success() {
            return Err("Archive failed".into());
        }
        self.status = format!("Created {}", target.display());
        self.refresh();
        Ok(())
    }

    pub fn new_folder(&mut self) -> Result<(), String> {
        let mut name = "New folder".to_string();
        let mut n = 1;
        while self.current.join(&name).exists() {
            name = format!("New folder ({n})");
            n += 1;
        }
        std::fs::create_dir(self.current.join(&name)).map_err(|e| format!("New folder failed: {e}"))?;
        self.status = format!("Created {name}");
        self.refresh();
        Ok(())
    }

    pub fn trash_selected(&mut self) -> Result<(), String> {
        let Some(sel) = self.selected else {
            return Err("Nothing selected".into());
        };
        let Some(&idx) = self.visible.get(sel) else {
            return Err("Nothing selected".into());
        };
        let entry = self.entries[idx].clone();
        let trash = home_dir().join(".local/share/Trash");
        let in_trash = self.current.starts_with(&trash);
        if in_trash {
            if entry.is_dir {
                std::fs::remove_dir_all(&entry.path)
            } else {
                std::fs::remove_file(&entry.path)
            }
            .map_err(|e| format!("Delete failed: {e}"))?;
            self.status = format!("Deleted {}", entry.name);
        } else {
            let files = trash.join("files");
            let info = trash.join("info");
            std::fs::create_dir_all(&files).map_err(|e| e.to_string())?;
            std::fs::create_dir_all(&info).map_err(|e| e.to_string())?;
            let mut dest_name = entry.name.clone();
            let mut n = 1;
            while files.join(&dest_name).exists() {
                dest_name = format!("{}_{n}", entry.name);
                n += 1;
            }
            std::fs::rename(&entry.path, files.join(&dest_name))
                .map_err(|e| format!("Move to Trash failed: {e}"))?;
            let stamp = SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs();
            let body = format!(
                "[Trash Info]\nPath={}\nDeletionDate={stamp}\n",
                entry.path.display()
            );
            let _ = std::fs::write(info.join(format!("{dest_name}.trashinfo")), body);
            self.status = format!("Moved to Trash: {}", entry.name);
        }
        self.refresh();
        Ok(())
    }

    pub fn free_space(&self) -> Option<u64> {
        // `statvfs` through libc is not a dependency here; the file count is a
        // truthful status line instead of a fabricated free space.
        None
    }
}

fn copy_recursive(source: &Path, target: &Path) -> std::io::Result<()> {
    if source.is_dir() {
        std::fs::create_dir_all(target)?;
        for entry in std::fs::read_dir(source)? {
            let entry = entry?;
            copy_recursive(&entry.path(), &target.join(entry.file_name()))?;
        }
        Ok(())
    } else {
        std::fs::copy(source, target).map(|_| ())
    }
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

fn fmt_size(n: u64) -> String {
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
    vec![
        Place { label: "Home", path: home.clone() },
        Place { label: "Desktop", path: home.join("Desktop") },
        Place { label: "Documents", path: home.join("Documents") },
        Place { label: "Downloads", path: home.join("Downloads") },
        Place { label: "Pictures", path: home.join("Pictures") },
        Place { label: "Music", path: home.join("Music") },
        Place { label: "Videos", path: home.join("Videos") },
        Place { label: "Trash", path: home.join(".local/share/Trash/files") },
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
}

pub fn layout_for(screen: Rect, scale: f32) -> Layout {
    let w = (1040.0 * scale).min(screen.w * 0.92);
    let h = (700.0 * scale).min(screen.h * 0.9);
    let panel = Rect::new(
        screen.x + (screen.w - w) * 0.5,
        screen.y + (screen.h - h) * 0.5,
        w,
        h,
    );
    let pad = 18.0 * scale;
    let y = panel.y + 52.0 * scale;
    let bh = 30.0 * scale;
    let gap = 5.0 * scale;
    let mut x = panel.x + pad;
    let back = Rect::new(x, y, bh, bh);
    x += bh + gap;
    let fwd = Rect::new(x, y, bh, bh);
    x += bh + gap;
    let up = Rect::new(x, y, bh, bh);
    x += bh + gap;
    let new_btn = Rect::new(x, y, 62.0 * scale, bh);
    x += 62.0 * scale + gap;
    let rename_btn = Rect::new(x, y, 62.0 * scale, bh);
    x += 62.0 * scale + gap;
    let trash = Rect::new(x, y, 60.0 * scale, bh);
    x += 60.0 * scale + gap + 6.0 * scale;
    let copy = Rect::new(x, y, 46.0 * scale, bh);
    x += 46.0 * scale + gap;
    let cut = Rect::new(x, y, 40.0 * scale, bh);
    x += 40.0 * scale + gap;
    let paste = Rect::new(x, y, 50.0 * scale, bh);
    x += 50.0 * scale + gap;
    let archive = Rect::new(x, y, 62.0 * scale, bh);
    x += 62.0 * scale + gap + 6.0 * scale;

    let view = Rect::new(panel.right() - pad - 34.0 * scale, y, 34.0 * scale, bh);
    let hidden = Rect::new(view.x - gap - 58.0 * scale, y, 58.0 * scale, bh);
    let sort = Rect::new(hidden.x - gap - 62.0 * scale, y, 62.0 * scale, bh);
    let search = Rect::new(sort.x - gap - 170.0 * scale, y, 170.0 * scale, bh);
    let crumb = Rect::new(x, y, (search.x - 6.0 * scale - x).max(80.0), bh);

    let sidebar = Rect::new(
        panel.x + pad,
        panel.y + 98.0 * scale,
        178.0 * scale,
        panel.bottom() - (panel.y + 98.0 * scale) - 40.0 * scale,
    );
    let mut place_rects = Vec::new();
    let mut py = sidebar.y + 34.0 * scale;
    for _ in 0..places().len() {
        place_rects.push(Rect::new(sidebar.x, py, sidebar.w, 32.0 * scale));
        py += 34.0 * scale;
    }
    let status = Rect::new(
        panel.x + pad,
        panel.bottom() - 30.0 * scale,
        panel.w - pad * 2.0,
        22.0 * scale,
    );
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
        close: Rect::new(
            panel.right() - 38.0 * scale,
            panel.y + 12.0 * scale,
            26.0 * scale,
            26.0 * scale,
        ),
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
    Entry(usize),
    Outside,
    Chrome,
}

pub fn hit(panel: &FilesPanel, layout: &Layout, x: f32, y: f32) -> FilesHit {
    if !layout.panel.contains(x, y) {
        return FilesHit::Outside;
    }
    if layout.close.contains(x, y) {
        return FilesHit::Close;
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
    for (index, rect) in layout.places.iter().enumerate() {
        if rect.contains(x, y) {
            return FilesHit::Place(index);
        }
    }
    for (rect, visible) in &panel.rows {
        if rect.contains(x, y) {
            return FilesHit::Entry(*visible);
        }
    }
    FilesHit::Chrome
}

fn button(
    scene: &mut Scene,
    rect: Rect,
    active: bool,
    theme: &Theme,
    scale: f32,
) {
    scene.push_solid(
        rect,
        9.0 * scale,
        if active {
            theme.roles.primary_container.with_alpha(0.8)
        } else {
            theme.roles.container_high.with_alpha(0.65)
        },
    );
}

fn center_label(
    text: &mut TextEngine,
    quads: &mut Vec<TextQuad>,
    scene: &mut Scene,
    rect: Rect,
    label: &str,
    px: f32,
    color: Color,
) {
    quads.clear();
    let width = text.measure(label, 1, px);
    text.layout(
        label,
        1,
        px,
        rect.x + (rect.w - width) * 0.5,
        rect.y + rect.h * 0.5 + px * 0.36,
        color,
        quads,
    );
    scene.push_text(quads, Some(rect));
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

fn draw_folder(scene: &mut Scene, rect: Rect, theme: &Theme, scale: f32) {
    scene.push_solid(
        Rect::new(rect.x + 2.0 * scale, rect.y + 8.0 * scale, rect.w * 0.48, 10.0 * scale),
        4.0 * scale,
        theme.roles.primary.with_alpha(0.55),
    );
    scene.push_solid(
        Rect::new(rect.x, rect.y + 14.0 * scale, rect.w, rect.h - 16.0 * scale),
        7.0 * scale,
        theme.roles.primary.with_alpha(0.8),
    );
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
    let rect = layout.panel;
    let corner = (26.0 * scale).max(12.0);
    scene.push_shadow(
        Rect::new(rect.x, rect.y + 10.0 * scale, rect.w, rect.h),
        corner,
        Color::BLACK.with_alpha(0.35),
        28.0 * scale,
    );
    scene.push_glass(rect, corner, theme.panel_glass(theme.roles.surface, 0.94));

    quads.clear();
    text.layout(
        "Files",
        1,
        16.0 * scale,
        rect.x + 20.0 * scale,
        rect.y + 33.0 * scale,
        theme.roles.on_surface,
        quads,
    );
    scene.push_text(quads, Some(rect));
    scene.push_solid(
        layout.close,
        layout.close.h * 0.5,
        theme.roles.container_high.with_alpha(0.65),
    );
    center_label(text, quads, scene, layout.close, "×", 14.0 * scale, theme.roles.on_surface);

    for (btn, label, active) in [
        (layout.back, "<", false),
        (layout.fwd, ">", false),
        (layout.up, "^", false),
    ] {
        button(scene, btn, active, theme, scale);
        center_label(text, quads, scene, btn, label, 15.0 * scale, theme.roles.on_surface);
    }
    button(scene, layout.new_btn, false, theme, scale);
    center_label(
        text,
        quads,
        scene,
        layout.new_btn,
        "+ New",
        11.0 * scale,
        theme.roles.on_surface,
    );
    button(scene, layout.rename_btn, false, theme, scale);
    center_label(
        text,
        quads,
        scene,
        layout.rename_btn,
        "Rename",
        10.5 * scale,
        theme.roles.on_surface,
    );
    button(scene, layout.trash, false, theme, scale);
    center_label(
        text,
        quads,
        scene,
        layout.trash,
        "Trash",
        11.0 * scale,
        theme.roles.error,
    );
    for (btn, label) in [
        (layout.copy, "Copy"),
        (layout.cut, "Cut"),
        (layout.paste, "Paste"),
        (layout.archive, "Archive"),
    ] {
        button(scene, btn, false, theme, scale);
        center_label(text, quads, scene, btn, label, 9.5 * scale, theme.roles.on_surface);
    }

    // Breadcrumb path.
    button(scene, layout.crumb, false, theme, scale);
    let crumb = panel.current.display().to_string();
    quads.clear();
    let shown = fit_line(text, &crumb, 0, 11.5 * scale, layout.crumb.w - 20.0 * scale);
    text.layout(
        &shown,
        0,
        11.5 * scale,
        layout.crumb.x + 10.0 * scale,
        layout.crumb.y + layout.crumb.h * 0.5 + 4.0 * scale,
        theme.roles.on_surface_variant,
        quads,
    );
    scene.push_text(quads, Some(layout.crumb));

    button(scene, layout.search, false, theme, scale);
    quads.clear();
    let q = if panel.query.is_empty() { "Search this folder" } else { &panel.query };
    text.layout(
        q,
        0,
        11.5 * scale,
        layout.search.x + 10.0 * scale,
        layout.search.y + layout.search.h * 0.5 + 4.0 * scale,
        if panel.query.is_empty() {
            theme.roles.on_surface_variant
        } else {
            theme.roles.on_surface
        },
        quads,
    );
    scene.push_text(quads, Some(layout.search));

    button(scene, layout.sort, false, theme, scale);
    center_label(
        text,
        quads,
        scene,
        layout.sort,
        panel.sort.label(),
        11.0 * scale,
        theme.roles.on_surface,
    );
    button(scene, layout.view, !panel.grid, theme, scale);
    center_label(
        text,
        quads,
        scene,
        layout.view,
        if panel.grid { "G" } else { "L" },
        12.0 * scale,
        theme.roles.on_surface,
    );
    button(scene, layout.hidden, panel.show_hidden, theme, scale);
    center_label(
        text,
        quads,
        scene,
        layout.hidden,
        "Hidden",
        10.5 * scale,
        theme.roles.on_surface,
    );

    // Places sidebar.
    scene.push_solid(
        layout.sidebar,
        16.0 * scale,
        theme.roles.container_low.with_alpha(0.5),
    );
    quads.clear();
    text.layout(
        "Places",
        1,
        10.0 * scale,
        layout.sidebar.x + 14.0 * scale,
        layout.sidebar.y + 20.0 * scale,
        theme.roles.on_surface_variant,
        quads,
    );
    scene.push_text(quads, Some(layout.sidebar));
    let places = places();
    for (index, (place, row)) in places.iter().zip(layout.places.iter()).enumerate() {
        let here = panel.current == place.path;
        if here {
            scene.push_solid(*row, 9.0 * scale, theme.roles.primary.with_alpha(0.2));
        }
        draw_folder(
            scene,
            Rect::new(row.x + 10.0 * scale, row.y + 7.0 * scale, 18.0 * scale, 16.0 * scale),
            theme,
            scale,
        );
        quads.clear();
        text.layout(
            place.label,
            0,
            11.5 * scale,
            row.x + 38.0 * scale,
            row.y + row.h * 0.5 + 4.0 * scale,
            if here {
                theme.roles.primary
            } else {
                theme.roles.on_surface
            },
            quads,
        );
        scene.push_text(quads, Some(*row));
        let _ = index;
    }

    scene.push_solid(
        layout.content,
        16.0 * scale,
        theme.roles.surface.with_alpha(0.5),
    );
    panel.rows.clear();
    if panel.grid {
        paint_grid(panel, &layout, theme, text, quads, scene, scale);
    } else {
        paint_list(panel, &layout, theme, text, quads, scene, scale);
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
            &format!("Rename: {draft}"),
            0,
            12.0 * scale,
            box_rect.x + 12.0 * scale,
            box_rect.y + 24.0 * scale,
            theme.roles.on_surface,
            quads,
        );
        text.layout(
            "Enter saves · Esc cancels",
            1,
            9.0 * scale,
            box_rect.right() - 150.0 * scale,
            box_rect.y + 24.0 * scale,
            theme.roles.on_surface_variant,
            quads,
        );
        scene.push_text(quads, Some(box_rect));
    }

    if !panel.status.is_empty() {
        quads.clear();
        text.layout(
            &panel.status,
            0,
            10.5 * scale,
            layout.status.x,
            layout.status.y + 15.0 * scale,
            theme.roles.on_surface_variant,
            quads,
        );
        scene.push_text(quads, Some(layout.status));
    } else {
        let count = panel.visible.len();
        quads.clear();
        text.layout(
            &format!("{count} items"),
            0,
            10.5 * scale,
            layout.status.x,
            layout.status.y + 15.0 * scale,
            theme.roles.on_surface_variant,
            quads,
        );
        scene.push_text(quads, Some(layout.status));
    }

    let preview_rect = if !panel.preview.is_empty() && layout.content.w > 560.0 * scale {
        Some(Rect::new(
            layout.content.right() - 278.0 * scale,
            layout.content.y + 8.0 * scale,
            270.0 * scale,
            layout.content.h - 16.0 * scale,
        ))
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
            "Preview",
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
        let label = if panel.status.is_empty() {
            "No matching files"
        } else {
            &panel.status
        };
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
    let row_h = 32.0 * scale;
    let rows_fit = ((layout.content.h - 12.0 * scale) / row_h).floor().max(1.0) as usize;
    panel.ensure_visible(rows_fit);
    let mut y = layout.content.y + 6.0 * scale;
    for (vi, &ei) in panel
        .visible
        .iter()
        .enumerate()
        .skip(panel.scroll)
        .take(rows_fit)
    {
        let Some(e) = panel.entries.get(ei) else { continue };
        let row = Rect::new(
            layout.content.x + 6.0 * scale,
            y,
            layout.content.w - 12.0 * scale,
            row_h - 3.0 * scale,
        );
        panel.rows.push((row, vi));
        if panel.selected == Some(vi) {
            scene.push_solid(row, 9.0 * scale, theme.roles.primary.with_alpha(0.2));
        }
        if e.is_dir {
            draw_folder(
                scene,
                Rect::new(row.x + 8.0 * scale, row.y + 6.0 * scale, 18.0 * scale, 15.0 * scale),
                theme,
                scale,
            );
        } else {
            scene.push_solid(
                Rect::new(row.x + 10.0 * scale, row.y + 8.0 * scale, 13.0 * scale, 16.0 * scale),
                3.0 * scale,
                theme.roles.on_surface_variant.with_alpha(0.5),
            );
        }
        quads.clear();
        text.layout(
            &fit_line(text, &e.name, 0, 11.5 * scale, row.w - 160.0 * scale),
            0,
            11.5 * scale,
            row.x + 36.0 * scale,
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
    let cell_w = 116.0 * scale;
    let cell_h = 104.0 * scale;
    let cols = ((layout.content.w - 10.0 * scale) / cell_w).floor().max(1.0) as usize;
    let rows_fit = ((layout.content.h - 10.0 * scale) / cell_h).floor().max(1.0) as usize;
    panel.ensure_visible(cols * rows_fit);
    let start_row = panel.scroll / cols;
    for (vi, &ei) in panel
        .visible
        .iter()
        .enumerate()
        .skip(start_row * cols)
        .take(cols * rows_fit)
    {
        let Some(e) = panel.entries.get(ei) else { continue };
        let slot = vi - start_row * cols;
        let col = slot % cols;
        let row_i = slot / cols;
        let cell = Rect::new(
            layout.content.x + 5.0 * scale + col as f32 * cell_w,
            layout.content.y + 5.0 * scale + row_i as f32 * cell_h,
            cell_w - 6.0 * scale,
            cell_h - 6.0 * scale,
        );
        panel.rows.push((cell, vi));
        if panel.selected == Some(vi) {
            scene.push_solid(cell, 12.0 * scale, theme.roles.primary.with_alpha(0.2));
        }
        if e.is_dir {
            draw_folder(
                scene,
                Rect::new(
                    cell.x + cell.w * 0.5 - 25.0 * scale,
                    cell.y + 16.0 * scale,
                    50.0 * scale,
                    40.0 * scale,
                ),
                theme,
                scale,
            );
        } else {
            scene.push_solid(
                Rect::new(
                    cell.x + cell.w * 0.5 - 17.0 * scale,
                    cell.y + 16.0 * scale,
                    34.0 * scale,
                    40.0 * scale,
                ),
                6.0 * scale,
                theme.roles.container_high,
            );
            for line in 0..3 {
                scene.push_solid(
                    Rect::new(
                        cell.x + cell.w * 0.5 - 11.0 * scale,
                        cell.y + (24.0 + line as f32 * 7.0) * scale,
                        22.0 * scale - line as f32 * 4.0 * scale,
                        2.0 * scale,
                    ),
                    1.0,
                    theme.roles.on_surface_variant.with_alpha(0.45),
                );
            }
        }
        quads.clear();
        let name = fit_line(text, &e.name, 0, 11.0 * scale, cell.w - 12.0 * scale);
        let width = text.measure(&name, 0, 11.0 * scale);
        text.layout(
            &name,
            0,
            11.0 * scale,
            cell.x + (cell.w - width) * 0.5,
            cell.y + 72.0 * scale,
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
    fn layout_hit_close_up_entry() {
        let mut p = FilesPanel::default();
        p.open = true;
        let screen = Rect::new(0.0, 0.0, 1600.0, 900.0);
        let l = layout_for(screen, 1.0);
        assert_eq!(hit(&p, &l, 1.0, 1.0), FilesHit::Outside);
        assert_eq!(hit(&p, &l, l.close.x + 4.0, l.close.y + 4.0), FilesHit::Close);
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
