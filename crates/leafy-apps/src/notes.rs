//! Notes: real text notes stored as files under
//! `$XDG_DATA_HOME/leafy-notes/` (fallback `~/.local/share/leafy-notes/`).
//! Nothing is kept only in RAM: `save` writes the file, `load` reads it back.

use leafy_core::layout::Rect;
use leafy_core::theme::Theme;
use leafy_core::Color;
use leafy_render::{Scene, TextEngine, TextQuad};
use std::path::PathBuf;
use std::time::SystemTime;

fn notes_dir() -> PathBuf {
    if let Some(x) = std::env::var_os("XDG_DATA_HOME") {
        if !x.is_empty() { return PathBuf::from(x).join("leafy-notes"); }
    }
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"));
    home.join(".local/share/leafy-notes")
}

#[derive(Clone, Debug)]
pub struct NoteMeta { pub id: String, pub title: String, pub path: PathBuf, pub modified: Option<SystemTime> }

#[derive(Clone, Debug)]
pub struct NotesPanel {
    pub open: bool,
    pub notes: Vec<NoteMeta>,
    pub selected: Option<usize>,
    pub title: String,
    pub body: String,
    pub editing_id: Option<String>,
    pub dirty: bool,
    pub status: String,
    pub rows: Vec<Rect>,
}

impl Default for NotesPanel {
    fn default() -> Self {
        let mut p = Self { open: false, notes: Vec::new(), selected: None, title: String::new(), body: String::new(), editing_id: None, dirty: false, status: String::new(), rows: Vec::new() };
        p.refresh();
        p
    }
}

impl NotesPanel {
    pub fn refresh(&mut self) {
        let dir = notes_dir();
        let _ = std::fs::create_dir_all(&dir);
        let mut out = Vec::new();
        if let Ok(rd) = std::fs::read_dir(&dir) {
            for ent in rd.flatten() {
                let path = ent.path();
                if path.extension().is_none_or(|e| e != "txt") { continue; }
                let id = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                let title = std::fs::read_to_string(&path).ok().and_then(|c| c.lines().next().map(|l| l.chars().take(48).collect::<String>())).filter(|t| !t.is_empty()).unwrap_or_else(|| id.clone());
                out.push(NoteMeta { id, title, path, modified: ent.metadata().ok().and_then(|m| m.modified().ok()) });
            }
        }
        out.sort_by(|a, b| b.modified.cmp(&a.modified));
        self.notes = out;
        if self.selected.is_some_and(|i| i >= self.notes.len()) { self.selected = None; }
    }
    pub fn new_note(&mut self) {
        self.title = "Untitled note".into();
        self.body = String::new();
        self.editing_id = None;
        self.dirty = true;
        self.selected = None;
        self.status = "New note — type, then Save".into();
    }
    pub fn select(&mut self, idx: usize) {
        let Some(meta) = self.notes.get(idx).cloned() else { return; };
        self.selected = Some(idx);
        self.editing_id = Some(meta.id.clone());
        match std::fs::read_to_string(&meta.path) {
            Ok(content) => {
                let first = content.lines().next().unwrap_or("").to_string();
                self.title = if first.is_empty() { "Untitled note".into() } else { first };
                self.body = content.lines().skip(1).collect::<Vec<_>>().join("\n");
                self.dirty = false;
                self.status = String::new();
            }
            Err(e) => { self.status = format!("Cannot open note: {e}"); }
        }
    }
    pub fn save(&mut self) -> Result<(), String> {
        let dir = notes_dir();
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let id = match &self.editing_id {
            Some(id) => id.clone(),
            None => {
                let secs = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().as_secs();
                let slug: String = self.title.to_lowercase().chars().map(|c| if c.is_alphanumeric() { c } else { '_' }).take(32).collect();
                let id = if slug.trim_matches('_').is_empty() { format!("note-{secs}") } else { format!("{slug}-{secs}") };
                self.editing_id = Some(id.clone());
                id
            }
        };
        let path = dir.join(format!("{id}.txt"));
        let content = if self.body.is_empty() { format!("{}\n", self.title) } else { format!("{}\n{}", self.title, self.body) };
        std::fs::write(&path, content).map_err(|e| format!("Save failed: {e}"))?;
        self.dirty = false;
        self.status = format!("Saved {}", path.display());
        self.refresh();
        // keep selection on the just-saved note
        if let Some(pos) = self.notes.iter().position(|n| n.id == id) { self.selected = Some(pos); }
        Ok(())
    }
    pub fn delete_selected(&mut self) -> Result<(), String> {
        let Some(i) = self.selected else { return Err("Select a note first".into()); };
        let Some(meta) = self.notes.get(i).cloned() else { return Err("No note selected".into()); };
        std::fs::remove_file(&meta.path).map_err(|e| format!("Delete failed: {e}"))?;
        self.selected = None; self.editing_id = None; self.title.clear(); self.body.clear(); self.dirty = false;
        self.status = "Note deleted".into();
        self.refresh();
        Ok(())
    }
    pub fn push_text(&mut self, s: &str) { self.body.push_str(s); self.dirty = true; }
    pub fn backspace(&mut self) { self.body.pop(); self.dirty = true; }
}

pub struct Layout { pub panel: Rect, pub close: Rect, pub new_btn: Rect, pub save_btn: Rect, pub delete_btn: Rect, pub list: Rect, pub editor: Rect }

pub fn layout_for(screen: Rect, scale: f32) -> Layout {
    let w = (880.0 * scale).min(screen.w * 0.9);
    let h = (600.0 * scale).min(screen.h * 0.84);
    let panel = Rect::new(screen.x + (screen.w - w) * 0.5, screen.y + (screen.h - h) * 0.5, w, h);
    let pad = 20.0 * scale;
    let list_w = 250.0 * scale;
    Layout {
        close: Rect::new(panel.right() - 40.0 * scale, panel.y + 12.0 * scale, 28.0 * scale, 28.0 * scale),
        new_btn: Rect::new(panel.x + pad, panel.y + 52.0 * scale, 84.0 * scale, 32.0 * scale),
        save_btn: Rect::new(panel.x + pad + 92.0 * scale, panel.y + 52.0 * scale, 84.0 * scale, 32.0 * scale),
        delete_btn: Rect::new(panel.x + pad + 184.0 * scale, panel.y + 52.0 * scale, 92.0 * scale, 32.0 * scale),
        list: Rect::new(panel.x + pad, panel.y + 96.0 * scale, list_w, panel.bottom() - (panel.y + 96.0 * scale) - pad),
        editor: Rect::new(panel.x + pad + list_w + 16.0 * scale, panel.y + 96.0 * scale, panel.w - pad * 2.0 - list_w - 16.0 * scale, panel.bottom() - (panel.y + 96.0 * scale) - pad),
        panel,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotesHit { Close, New, Save, Delete, Row(usize), Editor, Outside, Chrome }

pub fn hit(panel: &NotesPanel, layout: &Layout, x: f32, y: f32) -> NotesHit {
    if !layout.panel.contains(x, y) { return NotesHit::Outside; }
    if layout.close.contains(x, y) { return NotesHit::Close; }
    if layout.new_btn.contains(x, y) { return NotesHit::New; }
    if layout.save_btn.contains(x, y) { return NotesHit::Save; }
    if layout.delete_btn.contains(x, y) { return NotesHit::Delete; }
    if layout.editor.contains(x, y) { return NotesHit::Editor; }
    for (i, row) in panel.rows.iter().enumerate() { if row.contains(x, y) { return NotesHit::Row(i); } }
    NotesHit::Chrome
}

fn btn(scene: &mut Scene, rect: Rect, label: &str, _theme: &Theme, text: &mut TextEngine, quads: &mut Vec<TextQuad>, scale: f32, bg: Color, fg: Color) {
    scene.push_solid(rect, 10.0 * scale, bg);
    quads.clear();
    text.layout(label, 0, 12.0 * scale, rect.x + 12.0 * scale, rect.y + rect.h * 0.5 + 4.0 * scale, fg, quads);
    scene.push_text(quads, Some(rect));
}

#[allow(clippy::too_many_arguments)]
pub fn paint(panel: &mut NotesPanel, screen: Rect, theme: &Theme, text: &mut TextEngine, quads: &mut Vec<TextQuad>, scene: &mut Scene, scale: f32) {
    if !panel.open { return; }
    let layout = layout_for(screen, scale);
    let rect = layout.panel;
    let corner = (24.0 * scale).max(12.0);
    scene.push_shadow(Rect::new(rect.x, rect.y + 10.0 * scale, rect.w, rect.h), corner, Color::BLACK.with_alpha(0.35), 28.0 * scale);
    scene.push_glass(rect, corner, theme.panel_glass(theme.roles.container_high, 0.88));
    quads.clear();
    text.layout("Notes", 1, 15.0 * scale, rect.x + 20.0 * scale, rect.y + 32.0 * scale, theme.roles.on_surface, quads);
    scene.push_text(quads, Some(rect));
    scene.push_solid(layout.close, layout.close.h * 0.5, theme.roles.container_low.with_alpha(0.7));
    quads.clear();
    text.layout("x", 1, 12.0 * scale, layout.close.x + layout.close.w * 0.5 - 3.5 * scale, layout.close.y + layout.close.h * 0.5 + 4.5 * scale, theme.roles.on_surface, quads);
    scene.push_text(quads, Some(rect));
    btn(scene, layout.new_btn, "New", theme, text, quads, scale, theme.roles.primary_container.with_alpha(0.8), theme.roles.on_primary_container);
    btn(scene, layout.save_btn, if panel.dirty { "Save *" } else { "Save" }, theme, text, quads, scale, theme.roles.container_low.with_alpha(0.85), theme.roles.on_surface);
    btn(scene, layout.delete_btn, "Delete", theme, text, quads, scale, theme.roles.error.with_alpha(0.10), theme.roles.error);
    scene.push_solid(layout.list, 14.0 * scale, theme.roles.surface.with_alpha(0.55));
    scene.push_solid(layout.editor, 14.0 * scale, theme.roles.surface.with_alpha(0.55));
    panel.rows.clear();
    let row_h = 36.0 * scale;
    let mut y = layout.list.y + 8.0 * scale;
    for (i, n) in panel.notes.iter().enumerate() {
        if y + row_h > layout.list.bottom() - 4.0 * scale { break; }
        let row = Rect::new(layout.list.x + 8.0 * scale, y, layout.list.w - 16.0 * scale, row_h - 4.0 * scale);
        panel.rows.push(row);
        if panel.selected == Some(i) { scene.push_solid(row, 10.0 * scale, theme.roles.primary_container.with_alpha(0.75)); }
        quads.clear();
        text.layout(&n.title, 0, 12.5 * scale, row.x + 10.0 * scale, row.y + row.h * 0.5 + 4.5 * scale, theme.roles.on_surface, quads);
        scene.push_text(quads, Some(row));
        y += row_h;
    }
    if panel.notes.is_empty() {
        quads.clear();
        text.layout("No notes yet — press New", 0, 12.0 * scale, layout.list.x + 12.0 * scale, layout.list.y + 24.0 * scale, theme.roles.on_surface_variant, quads);
        scene.push_text(quads, Some(layout.list));
    }
    quads.clear();
    text.layout(&panel.title, 1, 14.0 * scale, layout.editor.x + 16.0 * scale, layout.editor.y + 24.0 * scale, theme.roles.on_surface, quads);
    let mut ey = layout.editor.y + 44.0 * scale;
    for line in panel.body.lines().take(14) {
        if ey > layout.editor.bottom() - 20.0 * scale { break; }
        text.layout(line, 0, 12.5 * scale, layout.editor.x + 16.0 * scale, ey, theme.roles.on_surface, quads);
        ey += 20.0 * scale;
    }
    if panel.body.is_empty() && panel.editing_id.is_none() {
        text.layout("Start typing after New", 0, 12.0 * scale, layout.editor.x + 16.0 * scale, ey, theme.roles.on_surface_variant, quads);
    }
    scene.push_text(quads, Some(layout.editor));
    if !panel.status.is_empty() {
        quads.clear();
        text.layout(&panel.status, 0, 11.5 * scale, layout.editor.x + 16.0 * scale, layout.editor.bottom() - 10.0 * scale, theme.roles.on_surface_variant, quads);
        scene.push_text(quads, Some(layout.editor));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    fn tmp_env(tag: &str) -> PathBuf {
        // serialized below via guard returned by lock_env in each test
        let _ = tag;
        let dir = std::env::temp_dir().join(format!("leafy-notes-test-{}-{tag}", std::process::id()));
        std::env::set_var("XDG_DATA_HOME", &dir);
        dir
    }
    #[test]
    fn save_and_reload_round_trips_on_disk() {
        let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let base = tmp_env("roundtrip");
        let _ = std::fs::remove_dir_all(&base);
        let mut p = NotesPanel::default();
        p.new_note();
        p.title = "Zakupy".into();
        p.push_text("mleko\nchleb");
        p.save().unwrap();
        assert!(!p.dirty);
        assert_eq!(p.notes.len(), 1);
        let path = p.notes[0].path.clone();
        assert!(path.exists());
        let on_disk = std::fs::read_to_string(&path).unwrap();
        assert!(on_disk.starts_with("Zakupy"));
        let mut q = NotesPanel::default();
        q.select(0);
        assert_eq!(q.title, "Zakupy");
        assert!(q.body.contains("chleb"));
        let _ = std::fs::remove_dir_all(&base);
    }
    #[test]
    fn delete_removes_file() {
        let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let base = tmp_env("delete");
        let _ = std::fs::remove_dir_all(&base);
        let mut p = NotesPanel::default();
        p.new_note(); p.title = "Do usuniecia".into(); p.push_text("x"); p.save().unwrap();
        let path = p.notes[0].path.clone();
        p.select(0); p.delete_selected().unwrap();
        assert!(!path.exists());
        assert!(p.notes.is_empty());
        let _ = std::fs::remove_dir_all(&base);
    }
}
