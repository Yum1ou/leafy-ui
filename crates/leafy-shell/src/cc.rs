//! Control Center panel (Glitter Popups.qml CC: 392 wide, grid gap 8, rowH 66,
//! large tile r26). Every tile maps to a real `settings::RowKind` so clicking
//! flips the same config field the settings window would.

use leafy_core::config::{Config, ModeSetting};
use leafy_core::layout::Rect;
use leafy_core::theme::Theme;
use leafy_render::{Scene, TextEngine, TextQuad};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CcHit {
    Toggle(CcKind),
    Close,
    Outside,
    Chrome,
}

// Re-exported Kind alias lives in settings; use it directly below.
pub use crate::settings::RowKind as CcKind;

pub struct ControlCenter {
    pub open: bool,
}

impl Default for ControlCenter {
    fn default() -> Self {
        Self { open: false }
    }
}

struct Tile {
    kind: CcKind,
    label: &'static str,
}

const TILES: &[Tile] = &[
    Tile { kind: CcKind::ThemeMode,   label: "Appearance" },
    Tile { kind: CcKind::Animations,  label: "Animations" },
    Tile { kind: CcKind::BarFloating, label: "Floating bar" },
    Tile { kind: CcKind::BarAutohide, label: "Autohide" },
    Tile { kind: CcKind::WindowMode,  label: "Window layout" },
    Tile { kind: CcKind::Radius,      label: "Corner radius" },
];

pub struct Layout {
    pub panel: Rect,
    pub close: Rect,
    pub tiles: Vec<(CcKind, Rect)>,
}

pub fn layout_for(screen: Rect, scale: f32) -> Layout {
    let w = (392.0 * scale).min(screen.w * 0.92);
    let pad = 16.0 * scale;
    let gap = 8.0 * scale;
    let row_h = 66.0 * scale;
    let cols = 2usize;
    let rows = (TILES.len() + cols - 1) / cols;
    let grid_w = w - pad * 2.0;
    let cell_w = (grid_w - gap * (cols as f32 - 1.0)) / cols as f32;
    let header = 44.0 * scale;
    let h = header + pad + rows as f32 * row_h + (rows.saturating_sub(1)) as f32 * gap + pad;
    let panel = Rect::new(screen.right() - w - 12.0 * scale, screen.y + 52.0 * scale, w, h);
    let close = Rect::new(panel.right() - 36.0 * scale, panel.y + 10.0 * scale, 26.0 * scale, 26.0 * scale);
    let mut tiles = Vec::new();
    for (i, t) in TILES.iter().enumerate() {
        let col = i % cols;
        let r = i / cols;
        let x = panel.x + pad + col as f32 * (cell_w + gap);
        let y = panel.y + header + r as f32 * (row_h + gap);
        tiles.push((t.kind, Rect::new(x, y, cell_w, row_h)));
    }
    Layout { panel, close, tiles }
}

pub fn hit(layout: &Layout, x: f32, y: f32) -> CcHit {
    if !layout.panel.contains(x, y) {
        return CcHit::Outside;
    }
    if layout.close.contains(x, y) {
        return CcHit::Close;
    }
    for (kind, rect) in &layout.tiles {
        if rect.contains(x, y) {
            return CcHit::Toggle(*kind);
        }
    }
    CcHit::Chrome
}

fn value_label(config: &Config, kind: CcKind) -> String {
    match kind {
        CcKind::ThemeMode => match config.theme.mode {
            ModeSetting::Dark => "Dark".into(),
            ModeSetting::Light => "Light".into(),
            ModeSetting::Auto => "Auto".into(),
        },
        CcKind::Animations => on_off(config.theme.animations),
        CcKind::BarFloating => on_off(config.bars.first().map_or(false, |b| b.floating)),
        CcKind::BarAutohide => on_off(config.bars.first().map_or(false, |b| b.autohide)),
        CcKind::WindowMode => config.window_mode.name().to_string(),
        CcKind::Radius => format!("{:.0}px", config.theme.radius),
        _ => String::new(),
    }
}

fn is_active(config: &Config, kind: CcKind) -> bool {
    match kind {
        CcKind::Animations => config.theme.animations,
        CcKind::BarFloating => config.bars.first().map_or(false, |b| b.floating),
        CcKind::BarAutohide => config.bars.first().map_or(false, |b| b.autohide),
        CcKind::ThemeMode => config.theme.mode == ModeSetting::Dark,
        _ => false,
    }
}

fn on_off(on: bool) -> String {
    if on { "On".into() } else { "Off".into() }
}

#[allow(clippy::too_many_arguments)]
pub fn paint(
    cc: &ControlCenter,
    config: &Config,
    screen: Rect,
    theme: &Theme,
    text: &mut TextEngine,
    quads: &mut Vec<TextQuad>,
    scene: &mut Scene,
    scale: f32,
) {
    if !cc.open {
        return;
    }
    let layout = layout_for(screen, scale);
    let rect = layout.panel;
    let corner = (26.0 * scale).max(10.0);
    scene.push_shadow(Rect::new(rect.x, rect.y + 8.0 * scale, rect.w, rect.h), corner, leafy_core::Color::BLACK.with_alpha(0.28), 18.0 * scale);
    scene.push_glass(rect, corner, crate::panel_glass(theme, theme.roles.container_high, 0.88));

    quads.clear();
    text.layout("Control Center", 1, 14.0 * scale, rect.x + 16.0 * scale, rect.y + 28.0 * scale, theme.roles.on_surface, quads);
    scene.push_text(quads, Some(rect));
    scene.push_solid(layout.close, layout.close.h * 0.5, theme.roles.container_low.with_alpha(0.8));
    quads.clear();
    text.layout("x", 1, 12.0 * scale, layout.close.x + 9.0 * scale, layout.close.y + 17.0 * scale, theme.roles.on_surface, quads);
    scene.push_text(quads, Some(rect));

    for (tile_def, (kind, tile)) in TILES.iter().zip(layout.tiles.iter()) {
        let active = is_active(config, *kind);
        let bg = if active { theme.roles.primary.with_alpha(0.18) } else { theme.roles.container_low.with_alpha(0.75) };
        scene.push_solid(*tile, 18.0 * scale, bg);
        let dot = Rect::new(tile.x + 12.0 * scale, tile.y + 12.0 * scale, 28.0 * scale, 28.0 * scale);
        scene.push_solid(dot, 14.0 * scale, if active { theme.roles.primary } else { theme.roles.container_high });
        quads.clear();
        text.layout(tile_def.label, 1, 12.0 * scale, tile.x + 12.0 * scale, tile.y + 52.0 * scale, theme.roles.on_surface, quads);
        text.layout(&value_label(config, *kind), 0, 10.5 * scale, tile.x + 46.0 * scale, tile.y + 30.0 * scale, theme.roles.on_surface_variant, quads);
        scene.push_text(quads, Some(*tile));
    }
}



#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_hits_inside_panel() {
        let screen = Rect::new(0.0, 0.0, 1600.0, 900.0);
        let l = layout_for(screen, 1.0);
        assert!((l.panel.w - 392.0).abs() < 0.01);
        assert_eq!(hit(&l, 1.0, 1.0), CcHit::Outside);
        let (kind, tile) = l.tiles[0];
        assert_eq!(hit(&l, tile.x + 2.0, tile.y + 2.0), CcHit::Toggle(kind));
    }
}
