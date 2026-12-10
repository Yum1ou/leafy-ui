//! Vector iconography built from SDF primitives.
//!
//! No icon theme, no SVG parser, no PNG decoding: every glyph here is a handful
//! of solid commands. That is why a LeafyUI bar costs a few hundred vertices
//! instead of megabytes of textures, and icons stay crisp at any scale.

use crate::Color;
use leafy_render::{Rect, Scene};

pub fn rect(scene: &mut Scene, r: Rect, radius: f32, color: Color) {
    scene.push_solid(r, radius, color);
}

pub fn dot(scene: &mut Scene, cx: f32, cy: f32, radius: f32, color: Color) {
    rect(
        scene,
        Rect::new(cx - radius, cy - radius, radius * 2.0, radius * 2.0),
        radius,
        color,
    );
}

/// Launcher mark: a leaf with two breeze strokes. The leaf is the union of two
/// overlapping discs (a vesica), which keeps the mark crisp without curves or
/// rotated geometry; the strokes suggest the air it is moving through.
pub fn logo(scene: &mut Scene, area: Rect, leaf: Color, wind: Color) {
    let s = area.w.min(area.h);
    let cx = area.x + area.w * 0.36;
    let cy = area.y + area.h * 0.50;
    let r = s * 0.235;
    // Vesica: two discs overlapping, pointed at both ends.
    dot(scene, cx - r * 0.42, cy, r, leaf);
    dot(scene, cx + r * 0.42, cy, r, leaf);
    // Stem, slightly below and left of the leaf tip.
    rect(
        scene,
        Rect::new(cx - s * 0.035, cy + r * 0.72, s * 0.07, s * 0.20),
        s * 0.035,
        leaf,
    );
    // Two breeze strokes, offset to read as motion at 16 px too.
    rect(
        scene,
        Rect::new(
            area.x + area.w * 0.63,
            area.y + area.h * 0.34,
            area.w * 0.28,
            s * 0.075,
        ),
        s * 0.0375,
        wind,
    );
    rect(
        scene,
        Rect::new(
            area.x + area.w * 0.70,
            area.y + area.h * 0.54,
            area.w * 0.20,
            s * 0.075,
        ),
        s * 0.0375,
        wind.with_alpha(0.7),
    );
}

/// Geometry of the workspace indicator, shared by painting and hit testing so
/// the two can never disagree.
pub fn workspace_rects(area: Rect, items: &[(u8, usize, bool)]) -> Vec<(u8, Rect)> {
    let count = items.len().max(1);
    let spacing = (area.w / count as f32).min(area.h * 0.9);
    let cx = area.x + area.w * 0.5;
    let start = cx - spacing * (count as f32 - 1.0) * 0.5;
    items
        .iter()
        .enumerate()
        .map(|(index, (id, _, _))| {
            let x = start + spacing * index as f32;
            (*id, Rect::new(x - spacing * 0.5, area.y, spacing, area.h))
        })
        .collect()
}

/// Workspace indicator: one dot per workspace, active one becomes a pill.
pub fn workspaces(
    scene: &mut Scene,
    area: Rect,
    items: &[(u8, usize, bool)],
    color: Color,
    active_color: Color,
) {
    let cy = area.y + area.h * 0.5;
    let r = (area.h * 0.085).clamp(1.5, 3.0);
    let rects = workspace_rects(area, items);
    for ((_, occupied, active), (_, item)) in items.iter().zip(rects.iter()) {
        let x = item.x + item.w * 0.5;
        if *active {
            let w = item.w * 0.62;
            rect(
                scene,
                Rect::new(x - w * 0.5, cy - r, w, r * 2.0),
                r,
                active_color,
            );
        } else {
            dot(
                scene,
                x,
                cy,
                if *occupied > 0 { r * 1.15 } else { r * 0.8 },
                color,
            );
        }
    }
}

/// Battery: rounded body, cap, and a fill proportional to charge.
pub fn battery(scene: &mut Scene, area: Rect, level: f32, color: Color) {
    let h = (area.h * 0.42).clamp(8.0, 16.0);
    let w = h * 1.75;
    let x = area.x + (area.w - w) * 0.5 - 1.0;
    let y = area.y + (area.h - h) * 0.5;
    let radius = h * 0.32;
    rect(scene, Rect::new(x, y, w, h), radius, color.with_alpha(0.35));
    let cap = h * 0.36;
    rect(
        scene,
        Rect::new(x + w + 1.0, y + h * 0.28, cap * 0.55, h * 0.44),
        1.0,
        color.with_alpha(0.35),
    );
    let inset = (h * 0.16).max(1.0);
    let fill = (w - inset * 2.0) * level.clamp(0.0, 1.0);
    if fill > 0.5 {
        rect(
            scene,
            Rect::new(x + inset, y + inset, fill, h - inset * 2.0),
            (radius - inset * 0.5).max(0.5),
            color,
        );
    }
}

/// Power: a ring approximated by a thick ring segment plus a stem. Uses one
/// rounded square with a hole drawn in the surface colour by the caller's
/// background — instead we draw a stem and a crescent of three dots.
pub fn power(scene: &mut Scene, area: Rect, color: Color) {
    let r = area.h * 0.22;
    let cx = area.x + area.w * 0.5;
    let cy = area.y + area.h * 0.5 + r * 0.15;
    // Crescent: dots on an arc, skipping the top where the stem sits.
    let steps = 10;
    for i in 0..steps {
        let angle = std::f32::consts::PI * (-0.35 + 1.7 * i as f32 / (steps - 1) as f32);
        dot(
            scene,
            cx + angle.cos() * r,
            cy + angle.sin() * r,
            r * 0.16,
            color,
        );
    }
    rect(
        scene,
        Rect::new(cx - r * 0.09, cy - r * 1.45, r * 0.18, r * 0.95),
        r * 0.09,
        color,
    );
}

/// Network: three ascending dots, muted when offline.
pub fn network(scene: &mut Scene, area: Rect, online: bool, color: Color) {
    let cx = area.x + area.w * 0.5;
    let cy = area.y + area.h * 0.5;
    let r = area.h * 0.07;
    for (i, height) in [-1.0f32, 0.0, 1.0].iter().enumerate() {
        let a = if online {
            color
        } else if i == 0 {
            color.with_alpha(0.5)
        } else {
            color.with_alpha(0.18)
        };
        dot(
            scene,
            cx + (i as f32 - 1.0) * r * 3.0,
            cy + height * r * 1.1,
            r,
            a,
        );
    }
}

/// Volume: three bars, filled proportionally.
pub fn volume(scene: &mut Scene, area: Rect, level: f32, color: Color) {
    let cx = area.x + area.w * 0.5;
    let cy = area.y + area.h * 0.5;
    let w = (area.h * 0.11).max(1.5);
    let gap = w * 1.9;
    let max_h = area.h * 0.36;
    for i in 0..3 {
        let h = max_h * (0.45 + 0.275 * i as f32);
        let x = cx + (i as f32 - 1.0) * gap - w * 0.5;
        let filled = level >= (i as f32 + 0.5) / 3.0;
        rect(
            scene,
            Rect::new(x, cy - h * 0.5, w, h),
            w * 0.5,
            if filled {
                color
            } else {
                color.with_alpha(0.22)
            },
        );
    }
}

/// Generic app tile: circular themed background with a letter. Matches the
/// Glitter dock's circular icon tile (uniform iconBg, not per-app rainbow).
pub fn app_tile(
    scene: &mut Scene,
    area: Rect,
    color: Color,
    glyph: char,
    text: &mut leafy_render::TextEngine,
    fg: Color,
) {
    rect(scene, area, area.w * 0.5, color);
    if glyph.is_ascii_alphanumeric() {
        let size = area.h * 0.44;
        let mut quads = Vec::new();
        text.layout(
            &glyph.to_uppercase().to_string(),
            2,
            size,
            area.x + area.w * 0.5 - size * 0.32,
            area.y + area.h * 0.5 + size * 0.34,
            fg,
            &mut quads,
        );
        scene.push_text(&quads, None);
    }
}
