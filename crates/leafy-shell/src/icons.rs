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

/// Glitter `StartTriangle.qml`: the project mark is two rounded four-point
/// sparkles, not a leaf or a chat bubble. Drawn as stacked tapered bars so the
/// renderer needs no rotation or curves; the gap between rows is under a pixel
/// at bar sizes, which reads as a solid star.
pub fn start_star(scene: &mut Scene, area: Rect, color: Color) {
    let s = area.w.min(area.h);
    let cx = area.x + area.w * 0.5;
    let cy = area.y + area.h * 0.5;
    sparkle(scene, cx - s * 0.06, cy + s * 0.10, s * 0.30, color);
    sparkle(scene, cx + s * 0.24, cy - s * 0.24, s * 0.16, color);
}

fn sparkle(scene: &mut Scene, cx: f32, cy: f32, r: f32, color: Color) {
    let rows = ((r * 2.0).ceil() as i32).max(6);
    let step = 2.0 * r / rows as f32;
    for i in 0..rows {
        let t = ((i as f32 + 0.5) / rows as f32) * 2.0 - 1.0;
        // Concave sides: a convex diamond reads as a blob at 40px.
        let half = r * (1.0 - t.abs()).max(0.0).powf(1.55);
        if half <= 0.2 {
            continue;
        }
        rect(
            scene,
            Rect::new(cx - half, cy - r + i as f32 * step, half * 2.0, step + 0.9),
            0.0,
            color,
        );
    }
}

/// Geometry of the workspace indicator, shared by painting and hit testing so
/// the two can never disagree. Glitter Bar.qml: idle 12×12 (r4), active
/// 26×12 (r6), gap 7.
pub fn workspace_rects(area: Rect, items: &[(u8, usize, bool)]) -> Vec<(u8, Rect)> {
    let scale = (area.h / 38.0).clamp(0.5, 3.0);
    let (idle, active, gap) = (12.0 * scale, 26.0 * scale, 7.0 * scale);
    let h = 12.0 * scale;
    let total_w: f32 = items.iter().map(|(_, _, a)| if *a { active } else { idle }).sum::<f32>()
        + gap * (items.len().saturating_sub(1) as f32);
    let mut x = area.x + (area.w - total_w) * 0.5;
    let y = area.y + (area.h - h) * 0.5;
    items
        .iter()
        .map(|(id, _, a)| {
            let w = if *a { active } else { idle };
            let r = Rect::new(x, y, w, h);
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
    for ((_, occupied, active), (_, item)) in items.iter().zip(workspace_rects(area, items).iter()) {
        if *active {
            // Wide pill: 26×12, radius 6.
            rect(scene, *item, 6.0 * scale, active_color);
        } else {
            // Rounded square: 12×12, radius 4 (Glitter's "thick pill" pager).
            rect(
                scene,
                *item,
                4.0 * scale,
                if *occupied > 0 { color } else { color.with_alpha(0.45) },
            );
        }
    }
}

/// Straight stroke from `(x0,y0)` to `(x1,y1)` made of round dots. The scene
/// has no line primitive; dots at ~0.55r spacing read as a clean capped line
/// at bar sizes (the old 7-dot chevron read as `>>` noise).
pub fn line(scene: &mut Scene, x0: f32, y0: f32, x1: f32, y1: f32, r: f32, color: Color) {
    let len = ((x1 - x0).powi(2) + (y1 - y0).powi(2)).sqrt();
    let steps = ((len / (r * 1.1)).ceil() as usize).max(2);
    for i in 0..=steps {
        let t = i as f32 / steps as f32;
        dot(scene, x0 + (x1 - x0) * t, y0 + (y1 - y0) * t, r, color);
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
    let s = area.w.min(area.h);
    let r = s * 0.23;
    let cx = area.x + area.w * 0.5;
    let cy = area.y + area.h * 0.5 + r * 0.12;
    // Crescent: 22 dots on an arc, skipping the top where the stem sits, so
    // the ring reads as a stroke instead of a dotted circle.
    let steps = 22;
    let dot_r = (s * 0.048).max(1.0);
    for i in 0..steps {
        let angle = std::f32::consts::PI * (-0.38 + 1.76 * i as f32 / (steps - 1) as f32);
        dot(
            scene,
            cx + angle.cos() * r,
            cy + angle.sin() * r,
            dot_r,
            color,
        );
    }
    rect(
        scene,
        Rect::new(cx - dot_r * 0.9, cy - r * 1.55, dot_r * 1.8, r * 1.1),
        dot_r * 0.9,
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
    // Glitter Bar.qml draws one 14×9 chevron with a 2px round stroke, not a
    // double `>>`; the double chevron read as an `XX` icon at bar size.
    let s = area.h.min(area.w);
    let cx = area.x + area.w * 0.5;
    let cy = area.y + area.h * 0.5;
    let half_w = s * 0.19;
    let half_h = s * 0.10;
    let r = (s * 0.045).max(1.0);
    line(scene, cx - half_w, cy - half_h, cx, cy + half_h, r, color);
    line(scene, cx, cy + half_h, cx + half_w, cy - half_h, r, color);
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

/// Which fallback mark an app gets when no PNG icon is installed. Glitter
/// ships a full icon pack; LeafyUI has no SVG decoder, so instead of a bare
/// letter every common category gets a real glyph drawn from primitives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppGlyph {
    Terminal,
    Files,
    Web,
    Generic,
}

pub fn app_glyph_kind(id: &str, name: &str) -> AppGlyph {
    let s = format!("{id} {name}").to_lowercase();
    if ["term", "kitty", "foot", "alacritty", "wezterm", "konsole", "console"]
        .iter()
        .any(|k| s.contains(k))
    {
        AppGlyph::Terminal
    } else if ["dolphin", "nautilus", "files", "pcmanfm", "thunar", "file manager"]
        .iter()
        .any(|k| s.contains(k))
    {
        AppGlyph::Files
    } else if ["firefox", "chrom", "browser", "webkit", "epiphany", "brave"]
        .iter()
        .any(|k| s.contains(k))
    {
        AppGlyph::Web
    } else {
        AppGlyph::Generic
    }
}

/// Draw the fallback mark centred in `area` (the dock tile).
pub fn app_glyph(scene: &mut Scene, area: Rect, kind: AppGlyph, color: Color) {
    let s = area.w.min(area.h);
    let cx = area.x + area.w * 0.5;
    let cy = area.y + area.h * 0.5;
    let r = (s * 0.045).max(1.0);
    match kind {
        AppGlyph::Terminal => {
            // `>_` prompt: chevron plus an underscore.
            let w = s * 0.20;
            let h = s * 0.11;
            line(scene, cx - w, cy - h, cx - w * 0.15, cy, r, color);
            line(scene, cx - w * 0.15, cy, cx - w, cy + h, r, color);
            rect(
                scene,
                Rect::new(cx + s * 0.02, cy + h * 0.55, s * 0.20, r * 2.0),
                r,
                color,
            );
        }
        AppGlyph::Files => {
            // Folder: tab + body, both rounded.
            let w = s * 0.46;
            let h = s * 0.34;
            rect(
                scene,
                Rect::new(cx - w * 0.5, cy - h * 0.62, w * 0.42, h * 0.34),
                h * 0.16,
                color,
            );
            rect(
                scene,
                Rect::new(cx - w * 0.5, cy - h * 0.36, w, h * 0.86),
                h * 0.20,
                color,
            );
        }
        AppGlyph::Web => {
            // Globe: ring of dots plus two latitude chords.
            let rad = s * 0.22;
            let steps = 22;
            for i in 0..steps {
                let a = i as f32 / steps as f32 * std::f32::consts::TAU;
                dot(scene, cx + a.cos() * rad, cy + a.sin() * rad, r, color);
            }
            for k in [-0.45f32, 0.45] {
                let y = cy + rad * k;
                let half = rad * (1.0 - k * k).sqrt();
                line(scene, cx - half, y, cx + half, y, r * 0.8, color);
            }
        }
        AppGlyph::Generic => {
            // Four rounded squares: a neutral "app" mark, not a letter.
            let d = s * 0.15;
            let gap = s * 0.055;
            for (dx, dy) in [(-1.0f32, -1.0f32), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
                rect(
                    scene,
                    Rect::new(
                        cx + dx * (d * 0.5 + gap * 0.5) - d * 0.5,
                        cy + dy * (d * 0.5 + gap * 0.5) - d * 0.5,
                        d,
                        d,
                    ),
                    d * 0.3,
                    color,
                );
            }
        }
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
