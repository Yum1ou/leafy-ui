//! Gallery: a real photo browser with background thumbnails.
//!
//! Photos are discovered under `~/Pictures` (or `$LEAFY_GALLERY_DIR`), newest
//! first. Thumbnails are rendered off the paint thread by
//! `ffmpegthumbnailer`, cached in `~/.cache/leafyui/gallery`, and decoded with
//! the same PNG loader as wallpapers. Double click opens a large preview.

use leafy_core::layout::Rect;
use leafy_core::theme::Theme;
use leafy_core::Color;
use leafy_render::{png, Scene, TextEngine, TextQuad};
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};

const EXTS: &[&str] = &[
    "png", "jpg", "jpeg", "webp", "gif", "bmp", "tif", "tiff", "avif", "heic", "jxl",
];

#[derive(Clone, Debug)]
struct ThumbRequest {
    source: PathBuf,
    cache: PathBuf,
    size: u32,
}

pub struct GalleryPanel {
    pub open: bool,
    pub root: PathBuf,
    pub images: Vec<PathBuf>,
    pub selected: usize,
    pub scroll: usize,
    pub viewer: Option<usize>,
    pub status: String,
    /// Full preview for the current viewer image.
    pub preview: Option<png::Image>,
    preview_for: Option<PathBuf>,
    thumbs: HashMap<PathBuf, png::Image>,
    requested: HashSet<PathBuf>,
    tx: Sender<ThumbRequest>,
    rx: Receiver<ThumbRequest>,
    done_tx: Sender<PathBuf>,
    done_rx: Receiver<PathBuf>,
    cells: Vec<(Rect, usize)>,
}

impl Default for GalleryPanel {
    fn default() -> Self {
        let (tx, rx) = channel();
        let (done_tx, done_rx) = channel();
        let mut panel = Self {
            open: false,
            root: gallery_root(),
            images: Vec::new(),
            selected: 0,
            scroll: 0,
            viewer: None,
            status: String::new(),
            preview: None,
            preview_for: None,
            thumbs: HashMap::new(),
            requested: HashSet::new(),
            tx,
            rx,
            done_tx,
            done_rx,
            cells: Vec::new(),
        };
        panel.start_worker();
        panel.load();
        panel
    }
}

fn gallery_root() -> PathBuf {
    if let Some(dir) = std::env::var_os("LEAFY_GALLERY_DIR") {
        return PathBuf::from(dir);
    }
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/"));
    let pictures = home.join("Pictures");
    if pictures.is_dir() {
        pictures
    } else {
        home
    }
}

fn cache_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("XDG_CACHE_HOME") {
        return PathBuf::from(dir).join("leafyui/gallery");
    }
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default()
        .join(".cache/leafyui/gallery")
}

fn is_image(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| EXTS.contains(&e.to_lowercase().as_str()))
        .unwrap_or(false)
}

fn walk(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if depth > 5 || out.len() >= 1200 {
        return;
    }
    let Ok(read) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in read.flatten() {
        if out.len() >= 1200 {
            break;
        }
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with('.') || name == "node_modules" || name == "target" {
            continue;
        }
        let path = entry.path();
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if meta.is_dir() {
            walk(&path, depth + 1, out);
        } else if is_image(&path) {
            out.push(path);
        }
    }
}

fn cache_path(source: &Path) -> PathBuf {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    source.hash(&mut hasher);
    if let Ok(meta) = std::fs::metadata(source) {
        meta.len().hash(&mut hasher);
        if let Ok(modified) = meta.modified() {
            modified.hash(&mut hasher);
        }
    }
    cache_dir().join(format!("{:016x}.png", hasher.finish()))
}

impl GalleryPanel {
    pub fn load(&mut self) {
        let mut images = Vec::new();
        walk(&self.root, 0, &mut images);
        images.sort_by_key(|p| {
            std::fs::metadata(p)
                .and_then(|m| m.modified())
                .unwrap_or(std::time::SystemTime::UNIX_EPOCH)
        });
        images.reverse();
        self.images = images;
        self.selected = self.selected.min(self.images.len().saturating_sub(1));
        self.scroll = 0;
        self.thumbs.clear();
        self.requested.clear();
        self.viewer = None;
        self.preview = None;
        self.preview_for = None;
        if self.images.is_empty() {
            self.status = format!("No photos in {}", self.root.display());
        } else {
            self.status.clear();
        }
    }

    fn start_worker(&mut self) {
        let rx = std::mem::replace(&mut self.rx, channel().1);
        let done = self.done_tx.clone();
        std::thread::spawn(move || {
            while let Ok(request) = rx.recv() {
                let _ = std::fs::create_dir_all(cache_dir());
                if !request.cache.exists() {
                    let status = std::process::Command::new("ffmpegthumbnailer")
                        .arg("-i")
                        .arg(&request.source)
                        .arg("-o")
                        .arg(&request.cache)
                        .arg("-s")
                        .arg(request.size.to_string())
                        .arg("-q")
                        .arg("8")
                        .arg("-f")
                        .stdout(std::process::Stdio::null())
                        .stderr(std::process::Stdio::null())
                        .status();
                    if !status.map(|s| s.success()).unwrap_or(false) {
                        let _ = std::process::Command::new("magick")
                            .arg(&request.source)
                            .arg("-auto-orient")
                            .arg("-thumbnail")
                            .arg(format!("{}x{}^", request.size, request.size))
                            .arg("-gravity")
                            .arg("center")
                            .arg("-extent")
                            .arg(format!("{}x{}", request.size, request.size))
                            .arg(&request.cache)
                            .status();
                    }
                }
                let _ = done.send(request.source);
            }
        });
    }

    fn request_thumb(&mut self, path: &Path, size: u32) {
        if self.thumbs.contains_key(path) || self.requested.contains(path) {
            return;
        }
        self.requested.insert(path.to_path_buf());
        let _ = self.tx.send(ThumbRequest {
            source: path.to_path_buf(),
            cache: cache_path(path),
            size,
        });
    }

    fn drain(&mut self) {
        while let Ok(source) = self.done_rx.try_recv() {
            let cache = cache_path(&source);
            self.requested.remove(&source);
            if let Some(image) = png::load_image(&cache) {
                self.thumbs.insert(source, image);
            }
        }
    }

    pub fn ensure_preview(&mut self) {
        let Some(index) = self.viewer else {
            self.preview = None;
            self.preview_for = None;
            return;
        };
        let Some(path) = self.images.get(index).cloned() else {
            return;
        };
        if self.preview_for.as_deref() == Some(path.as_path()) && self.preview.is_some() {
            return;
        }
        let cache = cache_path(&path);
        self.request_thumb(&path, 1400);
        if let Some(image) = png::load_image(&cache) {
            self.preview = Some(image);
            self.preview_for = Some(path.clone());
        }
    }

    pub fn move_sel(&mut self, delta: i32, cols: usize) {
        if self.images.is_empty() {
            return;
        }
        let n = self.images.len();
        let next = if delta == 1 && cols > 1 {
            self.selected + 1
        } else if delta == -1 && cols > 1 {
            self.selected.saturating_sub(1)
        } else {
            (self.selected as i32 + delta * cols as i32).clamp(0, n as i32 - 1) as usize
        };
        self.selected = next.min(n - 1);
        if self.selected < self.scroll {
            self.scroll = self.selected;
        }
    }

    pub fn ensure_visible(&mut self, per_page: usize) {
        if per_page == 0 {
            return;
        }
        if self.selected >= self.scroll + per_page {
            self.scroll = self.selected + 1 - per_page;
        }
        if self.selected < self.scroll {
            self.scroll = self.selected;
        }
    }
}

pub struct Layout {
    pub panel: Rect,
    pub close: Rect,
    pub back: Rect,
    pub header: Rect,
    pub content: Rect,
    pub status: Rect,
}

pub fn layout_for(screen: Rect, scale: f32) -> Layout {
    let w = (1100.0 * scale).min(screen.w * 0.94);
    let h = (700.0 * scale).min(screen.h * 0.9);
    let panel = Rect::new(
        screen.x + (screen.w - w) * 0.5,
        screen.y + (screen.h - h) * 0.5,
        w,
        h,
    );
    let pad = 20.0 * scale;
    let y = panel.y + 52.0 * scale;
    Layout {
        close: Rect::new(
            panel.right() - 40.0 * scale,
            panel.y + 14.0 * scale,
            26.0 * scale,
            26.0 * scale,
        ),
        back: Rect::new(panel.x + pad, y, 34.0 * scale, 30.0 * scale),
        header: Rect::new(panel.x + pad + 44.0 * scale, y, panel.w - pad * 2.0 - 44.0 * scale, 30.0 * scale),
        content: Rect::new(panel.x + pad, y + 42.0 * scale, panel.w - pad * 2.0, panel.bottom() - (y + 42.0 * scale) - 38.0 * scale),
        status: Rect::new(panel.x + pad, panel.bottom() - 28.0 * scale, panel.w - pad * 2.0, 18.0 * scale),
        panel,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GalleryHit {
    Close,
    Back,
    Cell(usize),
    Viewer,
    Outside,
    Chrome,
}

pub fn hit(panel: &GalleryPanel, layout: &Layout, x: f32, y: f32) -> GalleryHit {
    if !layout.panel.contains(x, y) {
        return GalleryHit::Outside;
    }
    if layout.close.contains(x, y) {
        return GalleryHit::Close;
    }
    if panel.viewer.is_some() {
        return GalleryHit::Viewer;
    }
    if layout.back.contains(x, y) {
        return GalleryHit::Back;
    }
    for (rect, index) in &panel.cells {
        if rect.contains(x, y) {
            return GalleryHit::Cell(*index);
        }
    }
    GalleryHit::Chrome
}

fn fit(text: &TextEngine, value: &str, px: f32, max_width: f32) -> String {
    if text.measure(value, 0, px) <= max_width {
        return value.to_string();
    }
    let mut out = String::new();
    for ch in value.chars() {
        if text.measure(&format!("{out}{ch}…"), 0, px) > max_width {
            break;
        }
        out.push(ch);
    }
    format!("{out}…")
}

fn contain(rect: Rect, width: u32, height: u32) -> Rect {
    if width == 0 || height == 0 {
        return rect;
    }
    let image_ratio = width as f32 / height as f32;
    let box_ratio = rect.w / rect.h.max(1.0);
    if image_ratio > box_ratio {
        let h = rect.w / image_ratio;
        Rect::new(rect.x, rect.y + (rect.h - h) * 0.5, rect.w, h)
    } else {
        let w = rect.h * image_ratio;
        Rect::new(rect.x + (rect.w - w) * 0.5, rect.y, w, rect.h)
    }
}

pub fn paint(
    panel: &mut GalleryPanel,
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
    panel.drain();
    let layout = layout_for(screen, scale);
    let rect = layout.panel;
    let corner = (26.0 * scale).max(12.0);
    scene.push_shadow(
        Rect::new(rect.x, rect.y + 10.0 * scale, rect.w, rect.h),
        corner,
        Color::BLACK.with_alpha(0.38),
        28.0 * scale,
    );
    scene.push_glass(rect, corner, theme.panel_glass(theme.roles.surface, 0.95));

    quads.clear();
    text.layout(
        "Gallery",
        1,
        18.0 * scale,
        rect.x + 20.0 * scale,
        rect.y + 34.0 * scale,
        theme.roles.on_surface,
        quads,
    );
    let count = format!("{} photos", panel.images.len());
    text.layout(
        &count,
        0,
        11.0 * scale,
        rect.x + 20.0 * scale + text.measure("Gallery", 1, 18.0 * scale) + 14.0 * scale,
        rect.y + 34.0 * scale,
        theme.roles.on_surface_variant,
        quads,
    );
    scene.push_text(quads, Some(rect));
    scene.push_solid(
        layout.close,
        layout.close.h * 0.5,
        theme.roles.container_high.with_alpha(0.65),
    );
    quads.clear();
    let xw = text.measure("×", 1, 14.0 * scale);
    text.layout(
        "×",
        1,
        14.0 * scale,
        layout.close.x + (layout.close.w - xw) * 0.5,
        layout.close.y + layout.close.h * 0.5 + 5.0 * scale,
        theme.roles.on_surface,
        quads,
    );
    scene.push_text(quads, Some(layout.close));

    if let Some(index) = panel.viewer {
        panel.ensure_preview();
        let name = panel
            .images
            .get(index)
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        quads.clear();
        text.layout(
            &fit(text, &name, 12.0 * scale, rect.w - 120.0 * scale),
            0,
            12.0 * scale,
            rect.x + 20.0 * scale,
            rect.y + 34.0 * scale,
            theme.roles.on_surface_variant,
            quads,
        );
        scene.push_text(quads, Some(rect));
        let area = Rect::new(
            rect.x + 18.0 * scale,
            rect.y + 54.0 * scale,
            rect.w - 36.0 * scale,
            rect.h - 76.0 * scale,
        );
        scene.push_solid(area, 14.0 * scale, Color::BLACK.with_alpha(0.35));
        if let Some(image) = &panel.preview {
            let target = contain(area, image.width, image.height);
            scene.push_image(target, 8.0 * scale, image.clone());
        } else {
            quads.clear();
            text.layout(
                "Loading preview…",
                0,
                12.0 * scale,
                area.x + area.w * 0.5 - text.measure("Loading preview…", 0, 12.0 * scale) * 0.5,
                area.y + area.h * 0.5,
                theme.roles.on_surface_variant,
                quads,
            );
            scene.push_text(quads, Some(area));
        }
        return;
    }

    scene.push_solid(
        layout.back,
        9.0 * scale,
        theme.roles.container_high.with_alpha(0.65),
    );
    quads.clear();
    let bw = text.measure("<", 1, 14.0 * scale);
    text.layout(
        "<",
        1,
        14.0 * scale,
        layout.back.x + (layout.back.w - bw) * 0.5,
        layout.back.y + layout.back.h * 0.5 + 5.0 * scale,
        theme.roles.on_surface,
        quads,
    );
    let shown = panel.root.display().to_string();
    text.layout(
        &fit(text, &shown, 11.0 * scale, layout.header.w - 40.0 * scale),
        0,
        11.0 * scale,
        layout.header.x + 10.0 * scale,
        layout.header.y + layout.header.h * 0.5 + 4.0 * scale,
        theme.roles.on_surface_variant,
        quads,
    );
    scene.push_text(quads, Some(layout.header));

    let gap = 12.0 * scale;
    let target = 198.0 * scale;
    let cols = ((layout.content.w + gap) / (target + gap)).floor().max(1.0) as usize;
    let cell_w = (layout.content.w - gap * (cols as f32 - 1.0)) / cols as f32;
    let cell_h = cell_w + 30.0 * scale;
    let rows = ((layout.content.h + gap) / (cell_h + gap)).floor().max(1.0) as usize;
    let per_page = (cols * rows).max(1);
    panel.ensure_visible(per_page);
    panel.cells.clear();
    let start = (panel.scroll / cols).max(0) * cols;
    let end = (start + per_page).min(panel.images.len());
    for index in start..end {
        let Some(path) = panel.images.get(index).cloned() else {
            continue;
        };
        let slot = index - start;
        let col = slot % cols;
        let row = slot / cols;
        let cell = Rect::new(
            layout.content.x + col as f32 * (cell_w + gap),
            layout.content.y + row as f32 * (cell_h + gap),
            cell_w,
            cell_w,
        );
        panel.cells.push((cell, index));
        panel.request_thumb(&path, 320);
        scene.push_solid(
            cell,
            13.0 * scale,
            theme.roles.container_low.with_alpha(0.7),
        );
        if let Some(image) = panel.thumbs.get(&path) {
            scene.push_image(cell, 13.0 * scale, image.clone());
        } else {
            let icon = Rect::new(
                cell.x + cell.w * 0.5 - 16.0 * scale,
                cell.y + cell.h * 0.5 - 16.0 * scale,
                32.0 * scale,
                32.0 * scale,
            );
            scene.push_solid(icon, 8.0 * scale, theme.roles.container_high);
        }
        if index == panel.selected {
            let edge = 2.5 * scale;
            for strip in [
                Rect::new(cell.x, cell.y - edge, cell.w, edge),
                Rect::new(cell.x, cell.bottom(), cell.w, edge),
                Rect::new(cell.x - edge, cell.y, edge, cell.h),
                Rect::new(cell.right(), cell.y, edge, cell.h),
            ] {
                scene.push_solid(strip, edge * 0.5, theme.roles.primary);
            }
        }
        quads.clear();
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        text.layout(
            &fit(text, &name, 10.5 * scale, cell.w - 8.0 * scale),
            0,
            10.5 * scale,
            cell.x + 4.0 * scale,
            cell.bottom() + 17.0 * scale,
            if index == panel.selected {
                theme.roles.on_surface
            } else {
                theme.roles.on_surface_variant
            },
            quads,
        );
        scene.push_text(quads, Some(cell));
    }

    if !panel.status.is_empty() {
        quads.clear();
        text.layout(
            &panel.status,
            0,
            10.0 * scale,
            layout.status.x,
            layout.status.y + 10.0 * scale,
            theme.roles.on_surface_variant,
            quads,
        );
        scene.push_text(quads, Some(layout.status));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_extensions_are_recognised() {
        assert!(is_image(Path::new("a.JPG")));
        assert!(is_image(Path::new("b.png")));
        assert!(!is_image(Path::new("c.txt")));
    }

    #[test]
    fn contain_keeps_aspect_ratio() {
        let area = Rect::new(0.0, 0.0, 400.0, 300.0);
        let wide = contain(area, 800, 200);
        assert_eq!(wide.w, 400.0);
        assert!((wide.h - 100.0).abs() < 0.01);
        let tall = contain(area, 200, 800);
        assert_eq!(tall.h, 300.0);
        assert!((tall.w - 75.0).abs() < 0.01);
    }

    #[test]
    fn layout_stays_inside_the_screen() {
        let l = layout_for(Rect::new(0.0, 0.0, 1600.0, 900.0), 1.0);
        assert!(l.content.right() <= l.panel.right());
        assert!(l.content.bottom() <= l.status.y);
        assert!(l.close.right() <= l.panel.right());
    }
}
