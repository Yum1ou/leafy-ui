//! Search edge panel (Glitter Search.qml: button 54×54 r18, bar-mode 380×46
//! r23, hot-zone 12 px). Overlay at the right edge: collapsed is a 54×54
//! pill in the hot zone; open expands to the 380×46 bar with typed query;
//! Enter launches the top hit through the normal launcher results.

use leafy_core::glass::Glass;
use leafy_core::layout::Rect;
use leafy_core::theme::Theme;
use leafy_render::{Scene, TextEngine, TextQuad};

pub const HOT_ZONE: f32 = 12.0;
pub const EDGE_SIZE: f32 = 54.0;
pub const BAR_W: f32 = 380.0;
pub const BAR_H: f32 = 46.0;

#[derive(Clone, Debug)]
pub struct SearchPanel {
    pub open: bool,
    pub query: String,
    pub results: Vec<usize>,
}

impl Default for SearchPanel {
    fn default() -> Self {
        Self { open: false, query: String::new(), results: Vec::new() }
    }
}

pub struct Layout {
    pub edge: Rect,
    pub bar: Rect,
}

pub fn layout_for(screen: Rect, scale: f32, open: bool) -> Layout {
    let edge = Rect::new(
        screen.right() - EDGE_SIZE * scale - HOT_ZONE * scale,
        screen.y + HOT_ZONE * scale,
        EDGE_SIZE * scale,
        EDGE_SIZE * scale,
    );
    let bar_w = (BAR_W * scale).min(screen.w * 0.92);
    let _ = open;
    let bar = Rect::new(
        screen.right() - bar_w - HOT_ZONE * scale,
        screen.y + HOT_ZONE * scale,
        bar_w,
        BAR_H * scale,
    );
    Layout { edge, bar }
}

pub fn in_hot_zone(screen: Rect, x: f32, y: f32, scale: f32) -> bool {
    x >= screen.right() - HOT_ZONE * scale && y <= screen.y + HOT_ZONE * scale + EDGE_SIZE * scale
}

pub fn paint(
    panel: &SearchPanel,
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
    let l = layout_for(screen, scale, true);
    let r = (23.0 * scale).max(8.0);
    scene.push_shadow(Rect::new(l.bar.x, l.bar.y + 7.0 * scale, l.bar.w, l.bar.h), r, leafy_core::Color::BLACK.with_alpha(0.28), 16.0 * scale);
    let mut glass = Glass::default();
    glass.opacity = 0.55;
    scene.push_glass(l.bar, r, glass);
    quads.clear();
    let q = if panel.query.is_empty() { "Search…" } else { panel.query.as_str() };
    let col = if panel.query.is_empty() { theme.roles.on_surface_variant } else { theme.roles.on_surface };
    text.layout(q, 0, 14.0 * scale, l.bar.x + 16.0 * scale, l.bar.y + l.bar.h * 0.5 + 5.0 * scale, col, quads);
    scene.push_text(quads, Some(l.bar));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hot_zone_and_sizes() {
        let s = Rect::new(0.0, 0.0, 1600.0, 900.0);
        let l = layout_for(s, 1.0, true);
        assert!((l.edge.w - 54.0).abs() < 0.01);
        assert!((l.bar.w - 380.0).abs() < 0.01);
        assert!(in_hot_zone(s, 1595.0, 5.0, 1.0));
        assert!(!in_hot_zone(s, 1000.0, 400.0, 1.0));
    }
}
