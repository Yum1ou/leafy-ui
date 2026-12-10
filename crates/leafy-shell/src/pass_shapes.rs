//! PassShapes (Glitter103 `PassShapes.qml`): the 16-shape PIN-pad decoration.
//!
//! LeafyUI has no session-lock/PAM screen yet, so this is a drawing module
//! only — it is NOT wired to a fake login. Shapes are drawn with rects/circles
//! because `Scene` has no rotation: star/diamond approximations are axis-aligned
//! rects (documented divergence, spec §8). Animations from QML (OutBack scale,
//! opacity/rotation tweens) are not reproduced; static shapes only.

use leafy_core::layout::Rect;
use leafy_core::Color;
use leafy_render::Scene;

/// QML: `kind = (index*5+2) % 6`, model 16.
pub fn kind_for(index: usize) -> usize { (index * 5 + 2) % 6 }

/// Cells for `count` shapes (clamped 0..=16) in a row/grid starting at `origin`.
/// unit=20dp cells, spacing=6dp (QML PassShapes), scaled by `scale`.
pub fn cells(origin: Rect, count: usize, scale: f32) -> Vec<Rect> {
    let n = count.min(16);
    let unit = 20.0 * scale;
    let gap = 6.0 * scale;
    let cols = 8usize;
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let col = (i % cols) as f32;
        let row = (i / cols) as f32;
        out.push(Rect::new(origin.x + col * (unit + gap), origin.y + row * (unit + gap), unit, unit));
    }
    out
}

fn circle(scene: &mut Scene, c: Rect, d: f32, col: Color) {
    let r = d * 0.5;
    scene.push_solid(Rect::new(c.x + (c.w - d) * 0.5, c.y + (c.h - d) * 0.5, d, d), r, col);
}

/// Draw one shape kind (0..5) centred in `cell`. `k` is the QML `unit` multiplier (1.0 here).
pub fn paint_shape(scene: &mut Scene, cell: Rect, kind: usize, k: f32, col: Color) {
    let u = cell.w.min(cell.h);
    match kind % 6 {
        0 => circle(scene, cell, 18.0 * k * u / 20.0, col), // circle 18k r/2
        1 => { // square 18k r/3 (axis-aligned approx of rounded square)
            let d = 18.0 * k * u / 20.0;
            scene.push_solid(Rect::new(cell.x + (cell.w - d) * 0.5, cell.y + (cell.h - d) * 0.5, d, d), d / 3.0, col);
        }
        2 => { // star 13k: centre square + 4 small rects (no rotation in Scene)
            let d = 13.0 * k * u / 20.0;
            let cx = cell.x + cell.w * 0.5; let cy = cell.y + cell.h * 0.5;
            scene.push_solid(Rect::new(cx - d * 0.5, cy - d * 0.5, d, d), d * 0.3, col);
            let arm = d * 0.45; let t = d * 0.28;
            scene.push_solid(Rect::new(cx - t * 0.5, cy - d * 0.65, t, arm), t * 0.5, col);
            scene.push_solid(Rect::new(cx - t * 0.5, cy + d * 0.2, t, arm), t * 0.5, col);
            scene.push_solid(Rect::new(cx - d * 0.65, cy - t * 0.5, arm, t), t * 0.5, col);
            scene.push_solid(Rect::new(cx + d * 0.2, cy - t * 0.5, arm, t), t * 0.5, col);
        }
        3 => { // diamond 14k rot45: stacked rects approximating a rotated square
            let d = 14.0 * k * u / 20.0;
            let cx = cell.x + cell.w * 0.5; let cy = cell.y + cell.h * 0.5;
            scene.push_solid(Rect::new(cx - d * 0.32, cy - d * 0.5, d * 0.64, d), d * 0.28, col);
            scene.push_solid(Rect::new(cx - d * 0.5, cy - d * 0.32, d, d * 0.64), d * 0.28, col);
        }
        4 => { // clover: 4 circles 10k at quadrant offsets
            let d = 10.0 * k * u / 20.0;
            let off = d * 0.42;
            for (dx, dy) in [(-off, -off), (off, -off), (-off, off), (off, off)] {
                let sub = Rect::new(cell.x + dx, cell.y + dy, cell.w, cell.h);
                // shift centre by translating cell: draw circle centred in offset cell
                let c2 = Rect::new(sub.x, sub.y, cell.w, cell.h);
                circle(scene, c2, d, col);
            }
        }
        _ => { // pill 20x12k
            let w = 20.0 * k * u / 20.0; let h = 12.0 * k * u / 20.0;
            scene.push_solid(Rect::new(cell.x + (cell.w - w) * 0.5, cell.y + (cell.h - h) * 0.5, w, h), h * 0.5, col);
        }
    }
}

/// Draw `count` (0..=16) shapes from `origin`. Returns cells painted.
pub fn paint(scene: &mut Scene, origin: Rect, count: usize, scale: f32, col: Color) -> usize {
    let cs = cells(origin, count, scale);
    for (i, cell) in cs.iter().enumerate() {
        paint_shape(scene, *cell, kind_for(i), 1.0, col);
    }
    cs.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn kind_sequence_matches_qml() {
        let got: Vec<usize> = (0..6).map(kind_for).collect();
        assert_eq!(got, vec![2, 1, 0, 5, 4, 3]);
        assert_eq!(kind_for(15), 5);
    }
    #[test]
    fn count_is_clamped() {
        let o = Rect::new(0.0, 0.0, 200.0, 100.0);
        assert_eq!(cells(o, 99, 1.0).len(), 16);
        assert_eq!(cells(o, 0, 1.0).len(), 0);
    }
    #[test]
    fn paint_emits_commands() {
        let mut scene = Scene::new(); scene.clear(300.0, 200.0);
        let n = paint(&mut scene, Rect::new(10.0, 10.0, 200.0, 100.0), 4, 1.0, Color::WHITE);
        assert_eq!(n, 4);
        assert!(!scene.cmds.is_empty());
    }
}
