//! Minimal Files window: real directory listing on the shared Window model.
//!
//! Painted with the same Glass/container roles as Settings/Music so the app
//! reads as part of LeafyUI. Double-click handling lives in the shell (it
//! owns pointer edges); this module only lays out, hit-tests and paints.

use leafy_core::layout::Rect;
use leafy_core::theme::Theme;
use leafy_core::Color;
use leafy_render::{Scene, TextEngine, TextQuad};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileEntry {
    pub path: PathBuf,
    pub name: String,
    pub is_dir: bool,
    pub size: Option<u64>,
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
    pub rows: Vec<Rect>,
}

impl Default for FilesPanel {
    fn default() -> Self {
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"));
        let mut p = Self { open: false, current: home, entries: Vec::new(), visible: Vec::new(), selected: None, scroll: 0, query: String::new(), status: String::new(), rows: Vec::new() };
        p.refresh();
        p
    }
}

impl FilesPanel {
    pub fn refresh(&mut self) {
        match list_dir(&self.current) {
            Ok(entries) => { self.entries = entries; self.status = String::new(); }
            Err(e) => { self.entries = Vec::new(); self.status = e; }
        }
        self.apply_filter();
    }
    pub fn apply_filter(&mut self) {
        let q = self.query.to_lowercase();
        self.visible = self.entries.iter().enumerate().filter(|(_, e)| q.is_empty() || e.name.to_lowercase().contains(&q)).map(|(i, _)| i).collect();
        if self.selected.is_some_and(|i| i >= self.visible.len()) { self.selected = None; }
        if self.scroll >= self.visible.len() { self.scroll = self.visible.len().saturating_sub(1); }
    }
    pub fn set_query(&mut self, q: String) { self.query = q; self.scroll = 0; self.selected = None; self.apply_filter(); }
    pub fn move_sel(&mut self, delta: i32) {
        if self.visible.is_empty() { self.selected = None; return; }
        let cur = self.selected.unwrap_or(0) as i32;
        let next = (cur + delta).clamp(0, self.visible.len() as i32 - 1) as usize;
        self.selected = Some(next);
        if next < self.scroll { self.scroll = next; }
    }
    pub fn ensure_visible(&mut self, rows_fit: usize) {
        if let Some(sel) = self.selected {
            if sel < self.scroll { self.scroll = sel; }
            let fit = rows_fit.max(1);
            if sel >= self.scroll + fit { self.scroll = sel + 1 - fit; }
        }
    }
    pub fn trash_selected(&mut self) -> Result<(), String> {
        let Some(sel) = self.selected else { return Err("Nothing selected".into()); };
        let Some(&idx) = self.visible.get(sel) else { return Err("Nothing selected".into()); };
        let path = self.entries[idx].path.clone();
        // Real action: move to user trash dir (no fake delete claim).
        let home = std::env::var_os("HOME").map(PathBuf::from).ok_or_else(|| "No HOME".to_string())?;
        let trash = home.join(".local/share/Trash/files");
        std::fs::create_dir_all(&trash).map_err(|e| e.to_string())?;
        let name = path.file_name().ok_or_else(|| "bad name".to_string())?;
        let mut dest = trash.join(name);
        if dest.exists() { dest = trash.join(format!("{}_{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs(), name.to_string_lossy())); }
        std::fs::rename(&path, &dest).map_err(|e| format!("Move to Trash failed: {e}"))?;
        self.status = format!("Moved to Trash: {}", name.to_string_lossy());
        self.refresh();
        Ok(())
    }
    pub fn open_path(&mut self, path: &Path) -> Option<PathBuf> {
        if path.is_dir() {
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
        if let Some(parent) = self.current.parent() {
            self.current = parent.to_path_buf();
            self.selected = None;
            self.scroll = 0;
            self.query.clear();
            self.refresh();
        }
    }
}

fn list_dir(dir: &Path) -> Result<Vec<FileEntry>, String> {
    let rd = std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let mut out = Vec::new();
    for ent in rd.flatten() {
        let path = ent.path();
        let md = ent.metadata().ok();
        let name = ent.file_name().to_string_lossy().into_owned();
        out.push(FileEntry { is_dir: md.as_ref().is_some_and(|m| m.is_dir()), size: md.as_ref().map(|m| m.len()), path, name });
    }
    out.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    Ok(out)
}

pub fn home_dir() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"))
}

fn fmt_size(n: u64) -> String {
    if n < 1024 { format!("{n} B") }
    else if n < 1024 * 1024 { format!("{:.1} KiB", n as f64 / 1024.0) }
    else if n < 1024 * 1024 * 1024 { format!("{:.1} MiB", n as f64 / 1048576.0) }
    else { format!("{:.1} GiB", n as f64 / 1073741824.0) }
}

pub struct Layout { pub panel: Rect, pub close: Rect, pub up: Rect, pub trash: Rect, pub search: Rect, pub crumb: Rect, pub list: Rect }

pub fn layout_for(screen: Rect, scale: f32) -> Layout {
    let w = (920.0 * scale).min(screen.w * 0.9);
    let h = (600.0 * scale).min(screen.h * 0.84);
    let panel = Rect::new(screen.x + (screen.w - w) * 0.5, screen.y + (screen.h - h) * 0.5, w, h);
    let pad = 20.0 * scale;
    let top = panel.y + 52.0 * scale;
    Layout {
        close: Rect::new(panel.right() - 40.0 * scale, panel.y + 12.0 * scale, 28.0 * scale, 28.0 * scale),
        up: Rect::new(panel.x + pad, top, 72.0 * scale, 32.0 * scale),
        trash: Rect::new(panel.x + pad + 80.0 * scale, top, 90.0 * scale, 32.0 * scale),
        search: Rect::new(panel.x + pad + 178.0 * scale, top, 220.0 * scale, 32.0 * scale),
        crumb: Rect::new(panel.x + pad + 406.0 * scale, top, panel.w - pad * 2.0 - 406.0 * scale, 32.0 * scale),
        list: Rect::new(panel.x + pad, panel.y + 96.0 * scale, panel.w - pad * 2.0, panel.bottom() - (panel.y + 96.0 * scale) - pad),
        panel,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilesHit { Close, Up, Trash, Search, Entry(usize), Outside, Chrome }

pub fn hit(panel: &FilesPanel, layout: &Layout, x: f32, y: f32) -> FilesHit {
    if !layout.panel.contains(x, y) { return FilesHit::Outside; }
    if layout.close.contains(x, y) { return FilesHit::Close; }
    if layout.up.contains(x, y) { return FilesHit::Up; }
    if layout.trash.contains(x, y) { return FilesHit::Trash; }
    if layout.search.contains(x, y) { return FilesHit::Search; }
    for (i, row) in panel.rows.iter().enumerate() {
        if row.contains(x, y) { return FilesHit::Entry(i); }
    }
    FilesHit::Chrome
}

#[allow(clippy::too_many_arguments)]
pub fn paint(panel: &mut FilesPanel, screen: Rect, theme: &Theme, text: &mut TextEngine, quads: &mut Vec<TextQuad>, scene: &mut Scene, scale: f32) {
    if !panel.open { return; }
    let layout = layout_for(screen, scale);
    let rect = layout.panel;
    let corner = (24.0 * scale).max(12.0);
    scene.push_shadow(Rect::new(rect.x, rect.y + 10.0 * scale, rect.w, rect.h), corner, Color::BLACK.with_alpha(0.35), 28.0 * scale);
    scene.push_glass(rect, corner, theme.panel_glass(theme.roles.container_high, 0.88));
    quads.clear();
    text.layout("Files", 1, 15.0 * scale, rect.x + 20.0 * scale, rect.y + 32.0 * scale, theme.roles.on_surface, quads);
    scene.push_text(quads, Some(rect));
    scene.push_solid(layout.close, layout.close.h * 0.5, theme.roles.container_low.with_alpha(0.7));
    quads.clear();
    text.layout("x", 1, 12.0 * scale, layout.close.x + layout.close.w * 0.5 - 3.5 * scale, layout.close.y + layout.close.h * 0.5 + 4.5 * scale, theme.roles.on_surface, quads);
    scene.push_text(quads, Some(rect));
    scene.push_solid(layout.up, 10.0 * scale, theme.roles.container_low.with_alpha(0.8));
    scene.push_solid(layout.trash, 10.0 * scale, theme.roles.error.with_alpha(0.10));
    scene.push_solid(layout.search, 10.0 * scale, theme.roles.container_low.with_alpha(0.8));
    quads.clear();
    text.layout("Up", 0, 12.0 * scale, layout.up.x + 12.0 * scale, layout.up.y + layout.up.h * 0.5 + 4.0 * scale, theme.roles.on_surface, quads);
    text.layout("Trash", 0, 12.0 * scale, layout.trash.x + 12.0 * scale, layout.trash.y + layout.trash.h * 0.5 + 4.0 * scale, theme.roles.error, quads);
    let q = if panel.query.is_empty() { "Search..." } else { &panel.query };
    let qcol = if panel.query.is_empty() { theme.roles.on_surface_variant } else { theme.roles.on_surface };
    text.layout(q, 0, 12.0 * scale, layout.search.x + 10.0 * scale, layout.search.y + layout.search.h * 0.5 + 4.0 * scale, qcol, quads);
    let crumb = panel.current.display().to_string();
    text.layout(&crumb, 0, 12.0 * scale, layout.crumb.x, layout.crumb.y + layout.crumb.h * 0.5 + 4.0 * scale, theme.roles.on_surface_variant, quads);
    scene.push_text(quads, Some(rect));
    scene.push_solid(layout.list, 14.0 * scale, theme.roles.surface.with_alpha(0.55));
    panel.rows.clear();
    let row_h = 34.0 * scale;
    let rows_fit = ((layout.list.h - 16.0 * scale) / row_h).floor().max(1.0) as usize;
    panel.ensure_visible(rows_fit);
    if !panel.status.is_empty() {
        quads.clear();
        text.layout(&panel.status, 0, 11.5 * scale, layout.list.x + 16.0 * scale, layout.list.bottom() - 10.0 * scale, theme.roles.on_surface_variant, quads);
        scene.push_text(quads, Some(layout.list));
    }
    let mut y = layout.list.y + 8.0 * scale;
    for (vi, &ei) in panel.visible.iter().enumerate().skip(panel.scroll).take(rows_fit) {
        let Some(e) = panel.entries.get(ei) else { continue; };
        if y + row_h > layout.list.bottom() - 4.0 * scale { break; }
        let row = Rect::new(layout.list.x + 8.0 * scale, y, layout.list.w - 16.0 * scale, row_h - 4.0 * scale);
        panel.rows.push(row);
        if panel.selected == Some(vi) {
            scene.push_solid(row, 10.0 * scale, theme.roles.primary_container.with_alpha(0.75));
        }
        let glyph = if e.is_dir { "▸" } else { "·" };
        let size = if e.is_dir { String::new() } else { e.size.map(fmt_size).unwrap_or_default() };
        quads.clear();
        text.layout(glyph, 0, 13.0 * scale, row.x + 10.0 * scale, row.y + row.h * 0.5 + 4.5 * scale, theme.roles.primary, quads);
        text.layout(&e.name, 0, 12.5 * scale, row.x + 30.0 * scale, row.y + row.h * 0.5 + 4.5 * scale, theme.roles.on_surface, quads);
        if !size.is_empty() {
            let w = text.measure(&size, 0, 11.0 * scale);
            text.layout(&size, 0, 11.0 * scale, row.right() - w - 12.0 * scale, row.y + row.h * 0.5 + 4.0 * scale, theme.roles.on_surface_variant, quads);
        }
        scene.push_text(quads, Some(row));
        y += row_h;
    }
    if panel.visible.is_empty() {
        quads.clear();
        text.layout("No matching files", 0, 12.0 * scale, layout.list.x + 16.0 * scale, layout.list.y + 26.0 * scale, theme.roles.on_surface_variant, quads);
        scene.push_text(quads, Some(layout.list));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn list_dir_sorts_dirs_first() {
        let dir = std::env::temp_dir().join(format!("leafy-files-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("zeta")).unwrap();
        std::fs::write(dir.join("a.txt"), b"hi").unwrap();
        let mut out = list_dir(&dir).unwrap();
        assert!(out[0].is_dir);
        assert_eq!(out.len(), 2);
        let file = out.iter().find(|e| e.name == "a.txt").unwrap();
        assert_eq!(file.size, Some(2));
        let _ = std::fs::remove_dir_all(&dir);
        out.clear();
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
    }
}
