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
/// the two can never disagree. Thick pills: idle 9, active 22, gap 6.
pub fn workspace_rects(area: Rect, items: &[(u8, usize, bool)]) -> Vec<(u8, Rect)> {
    let scale = (area.h / 38.0).clamp(0.5, 3.0);
    let (idle, active, gap) = (9.0 * scale, 22.0 * scale, 6.0 * scale);
    let has_active = items.iter().any(|w| w.2);
    let total_w: f32 = items.iter().map(|(_, _, a)| if *a { active } else { idle }).sum::<f32>()
        + gap * (items.len().saturating_sub(1) as f32);
    let _ = has_active;
    let mut x = area.x + (area.w - total_w) * 0.5;
    items
        .iter()
        .map(|(id, _, a)| {
            let w = if *a { active } else { idle };
            let r = Rect::new(x, area.y, w, area.h);
            x += w + gap;
            (*id, r)
        })
        .collect()
}

/// Workspace indicator: thick pills. Active = wide primary pill, occupied =
/// solid dot, empty = muted dot. Never the old 1.5px specks.
pub fn workspaces(
    scene: &mut Scene,
    area: Rect,
    items: &[(u8, usize, bool)],
    color: Color,
    active_color: Color,
) {
    let scale = (area.h / 38.0).clamp(0.5, 3.0);
    let cy = area.y + area.h * 0.5;
    for ((_, occupied, active), (_, item)) in items.iter().zip(workspace_rects(area, items).iter()) {
        let cx = item.x + item.w * 0.5;
        if *active {
            let h = 9.0 * scale;
            rect(scene, Rect::new(cx - item.w * 0.5, cy - h * 0.5, item.w, h), h * 0.5, active_color);
        } else {
            let r = 4.5 * scale;
            dot(scene, cx, cy, r, if *occupied > 0 { color } else { color.with_alpha(0.45) });
        }
    }
}

/// Battery: Android 16/17 pill — fully rounded capsule, level filled with
/// the foreground colour, small nub on the right. No text (callers opt in).
pub fn battery(scene: &mut Scene, area: Rect, level: f32, color: Color) {
    let h = (area.h * 0.42).clamp(10.0, 18.0);
    let w = h * 1.9;
    let x = area.x + (area.w - w - 3.0) * 0.5;
    let y = area.y + (area.h - h) * 0.5;
    // Outer pill outline (track) then filled level inside it.
    rect(scene, Rect::new(x, y, w, h), h * 0.5, color.with_alpha(0.32));
    let inset = 2.0f32.max(h * 0.12);
    let inner_w = (w - inset * 2.0).max(1.0);
    let fill = inner_w * level.clamp(0.0, 1.0);
    if fill > 1.0 {
        rect(
            scene,
            Rect::new(x + inset, y + inset, fill, h - inset * 2.0),
            (h - inset * 2.0) * 0.5,
            color,
        );
    }
    // Nub.
    rect(
        scene,
        Rect::new(x + w + 1.0, y + h * 0.3, 2.5, h * 0.4),
        1.2,
        color.with_alpha(0.32),
    );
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

/// Network: Wi-Fi arcs built from dots along three concentric arcs plus the
/// origin dot. Dimmed when offline. Built from `dot` primitives only, like
/// every glyph in this file (the renderer has no line/arc primitives).
pub fn network(scene: &mut Scene, area: Rect, online: bool, color: Color) {
    let s = area.h.min(area.w).max(8.0);
    let cx = area.x + area.w * 0.5;
    let oy = area.y + area.h * 0.5 + s * 0.16;
    let col = if online { color } else { color.with_alpha(0.35) };
    let r = (s * 0.05).max(1.0);
    // Origin dot.
    dot(scene, cx, oy, r * 1.35, col);
    // Three arcs fanning upward (-160deg..-20deg around the origin).
    for (ring, radius) in [0.16f32, 0.26, 0.36].iter().enumerate() {
        let alpha = if online { 1.0 } else { 0.35 };
        let c = col.with_alpha(alpha * (0.65 + 0.17 * ring as f32));
        let rad = s * radius;
        let steps = 9;
        for i in 0..steps {
            let t = i as f32 / (steps - 1) as f32;
            let ang = (-160.0 + 140.0 * t).to_radians();
            dot(scene, cx + ang.cos() * rad, oy + ang.sin() * rad, r, c);
        }
    }
}

/// Volume: speaker glyph — cabinet block, a stepped cone flaring right,
/// and sound-wave arcs (dot strokes) that appear with the level:
/// 0 = silent speaker, low = one arc, mid/high = two/three arcs.
pub fn volume(scene: &mut Scene, area: Rect, level: f32, color: Color) {
    let s = area.h.min(area.w).max(8.0);
    let cy = area.y + area.h * 0.5;
    let x0 = area.x + area.w * 0.5 - s * 0.42;
    let cab_w = s * 0.16;
    let cab_h = s * 0.30;
    // Cabinet.
    rect(scene, Rect::new(x0, cy - cab_h * 0.5, cab_w, cab_h), s * 0.03, color);
    // Cone: horizontal strips that grow toward the middle row, in steps
    // (axis-aligned approximation of the flare, same trick as the power icon).
    let cone_x = x0 + cab_w;
    let cone_w = s * 0.20;
    let rows = 5;
    for i in 0..rows {
        let f = i as f32 / (rows - 1) as f32; // 0 top .. 1 bottom
        let grow = 1.0 - (f - 0.5).abs() * 2.0; // 0 at edges, 1 in middle
        let h = s * 0.055;
        let y = cy - s * 0.20 + f * s * 0.40;
        let len = cone_w * (0.25 + 0.75 * grow);
        rect(scene, Rect::new(cone_x, y - h * 0.5, len, h), h * 0.5, color);
    }
    // Wave arcs to the right of the cone, centred on the cone tip.
    let tip_x = cone_x + cone_w * 0.55;
    let r = (s * 0.045).max(1.0);
    let arcs = if level < 0.02 { 0 } else if level < 0.33 { 1 } else if level < 0.66 { 2 } else { 3 };
    for ring in 0..arcs {
        let rad = s * (0.14 + 0.11 * ring as f32);
        let alpha = 0.45 + 0.25 * ring as f32;
        let steps = 7;
        for i in 0..steps {
            let t = i as f32 / (steps - 1) as f32;
            let ang = (-55.0 + 110.0 * t).to_radians();
            dot(scene, tip_x + ang.cos() * rad, cy + ang.sin() * rad, r, color.with_alpha(alpha));
        }
    }
}

/// Tray expander: double chevron `>>` (Android status-bar overflow).
/// Built from dot strokes along two diagonals — no font glyph needed.
pub fn tray_arrow(scene: &mut Scene, area: Rect, color: Color) {
    let s = area.h.min(area.w);
    let cy = area.y + area.h * 0.5;
    let r = (s * 0.055).max(1.0);
    let half_h = s * 0.20;
    for chev in 0..2 {
        let tip_x = area.x + area.w * 0.5 + (chev as f32 - 0.5) * s * 0.24 + s * 0.10;
        let base_x = tip_x - s * 0.20;
        let steps = 7;
        for i in 0..steps {
            let t = i as f32 / (steps - 1) as f32;
            let x = base_x + (tip_x - base_x) * t;
            dot(scene, x, cy - half_h + 2.0 * half_h * t, r, color);
            dot(scene, x, cy + half_h - 2.0 * half_h * t, r, color);
        }
    }
}

/// Notifications bell with an optional primary badge dot (count > 0).
pub fn bell(scene: &mut Scene, area: Rect, color: Color, badge: Color, count: usize) {
    let s = area.h.min(area.w);
    let cx = area.x + area.w * 0.5;
    let cy = area.y + area.h * 0.5;
    let w = s * 0.52;
    // Dome.
    rect(scene, Rect::new(cx - w * 0.5, cy - s * 0.20, w, s * 0.34), w * 0.5, color);
    // Skirt.
    rect(scene, Rect::new(cx - w * 0.62, cy + s * 0.10, w * 1.24, s * 0.09), s * 0.045, color);
    // Clapper.
    dot(scene, cx, cy + s * 0.26, s * 0.055, color);
    // Knob.
    dot(scene, cx, cy - s * 0.26, s * 0.06, color);
    if count > 0 {
        dot(scene, cx + w * 0.52, cy - s * 0.26, s * 0.11, badge);
    }
}

/// Generic app tile: a letter on the uniform disc. The caller already
/// paints the disc (Glitter `IconShape`), so this only draws the glyph —
/// that keeps real icons and fallbacks on exactly the same circle, same
/// size, same clip, which is what stopped the preview looking pasted-together.
pub fn app_tile(
    scene: &mut Scene,
    area: Rect,
    _color: Color,
    glyph: char,
    text: &mut leafy_render::TextEngine,
    fg: Color,
) {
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
