//! Pointer pictures, drawn from distance fields like Glitter's
//! `make_cursor.py`: a rounded, not too pointy arrow and the rest of the set
//! (text, hand, grab, crosshair, resize, move, forbidden, help, busy), a fill
//! and an outline in the theme's colours, at any size. The arrow can have a
//! notch cut into its back and a tail; a flat PNG the user brings is turned
//! into a cursor the same way (its shape filled, an outline added).

use std::f32::consts::PI;

/// What the pointer shows (the app's `cursor-shape`, or the shell's arrow).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Shape {
    Arrow,
    Text,
    Hand,
    Grab,
    Grabbing,
    Crosshair,
    ResizeNs,
    ResizeEw,
    ResizeNesw,
    ResizeNwse,
    Move,
    NotAllowed,
    Help,
    /// Busy: the spinner, `frame` of [`FRAMES`].
    Wait,
    /// Working in the background: a small arrow with a spinner.
    Progress,
}

/// Frames of the busy spinner, 80 ms each.
pub const FRAMES: u32 = 12;
pub const FRAME_MS: u32 = 80;

/// Arrow options.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ArrowStyle {
    /// A notch cut into the back of the arrow.
    pub notch: bool,
    /// A tail, like the classic pointer's.
    pub tail: bool,
}

/// A drawn pointer: premultiplied RGBA rows, `size`², and its hotspot in
/// pixels.
pub struct Picture {
    pub size: u32,
    pub rgba: Vec<u8>,
    pub hot: (f32, f32),
}

type Sdf = Box<dyn Fn(f32, f32) -> f32>;

fn seg(px: f32, py: f32, a: (f32, f32), b: (f32, f32)) -> f32 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let t = (((px - a.0) * dx + (py - a.1) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
    (px - (a.0 + t * dx)).hypot(py - (a.1 + t * dy))
}

fn capsule(a: (f32, f32), b: (f32, f32), r: f32) -> Sdf {
    Box::new(move |x, y| seg(x, y, a, b) - r)
}

fn circle(c: (f32, f32), r: f32) -> Sdf {
    Box::new(move |x, y| (x - c.0).hypot(y - c.1) - r)
}

fn ring(c: (f32, f32), r: f32, t: f32) -> Sdf {
    Box::new(move |x, y| ((x - c.0).hypot(y - c.1) - r).abs() - t)
}

fn rbox(c: (f32, f32), hw: f32, hh: f32, r: f32) -> Sdf {
    Box::new(move |x, y| {
        let (qx, qy) = ((x - c.0).abs() - (hw - r), (y - c.1).abs() - (hh - r));
        qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r
    })
}

fn poly(pts: Vec<(f32, f32)>, rnd: f32) -> Sdf {
    Box::new(move |x, y| {
        let n = pts.len();
        let mut d = f32::MAX;
        let mut inside = false;
        let mut j = n - 1;
        for i in 0..n {
            d = d.min(seg(x, y, pts[i], pts[(i + 1) % n]));
            let (xi, yi) = pts[i];
            let (xj, yj) = pts[j];
            if (yi > y) != (yj > y) && x < (xj - xi) * (y - yi) / (yj - yi) + xi {
                inside = !inside;
            }
            j = i;
        }
        (if inside { -d } else { d }) - rnd
    })
}

fn union(fs: Vec<Sdf>) -> Sdf {
    Box::new(move |x, y| fs.iter().map(|f| f(x, y)).fold(f32::MAX, f32::min))
}

fn rot(f: Sdf, deg: f32) -> Sdf {
    let a = (-deg).to_radians();
    let (ca, sa) = (a.cos(), a.sin());
    Box::new(move |x, y| {
        let (dx, dy) = (x - 0.5, y - 0.5);
        f(0.5 + dx * ca - dy * sa, 0.5 + dx * sa + dy * ca)
    })
}

/// Scaled by `s` about (0, 0), then moved by (`ox`, `oy`).
fn xf(f: Sdf, s: f32, ox: f32, oy: f32) -> Sdf {
    Box::new(move |x, y| s * f((x - ox) / s, (y - oy) / s))
}

/// Glitter's arrow: about 45° at the tip, well rounded.
const ARROW_TIP: (f32, f32) = (0.22, 0.14);
const ARROW_LEFT: (f32, f32) = (0.22, 0.76);
const ARROW_RIGHT: (f32, f32) = (0.66, 0.60);
const ARROW_HOT: (f32, f32) = (0.145, 0.075);
const ROUND: f32 = 0.085;

fn arrow(style: ArrowStyle) -> Sdf {
    // The notch: the back edge pulled in toward the tip at its middle.
    let back = ((ARROW_LEFT.0 + ARROW_RIGHT.0) * 0.5, (ARROW_LEFT.1 + ARROW_RIGHT.1) * 0.5);
    let axis = {
        let (dx, dy) = (back.0 - ARROW_TIP.0, back.1 - ARROW_TIP.1);
        let l = dx.hypot(dy);
        (dx / l, dy / l)
    };
    // A third of the way in: the rounding fills a shallower one back up.
    let notch = (back.0 - axis.0 * 0.19, back.1 - axis.1 * 0.19);
    let body = if style.notch {
        poly(vec![ARROW_TIP, ARROW_LEFT, notch, ARROW_RIGHT], ROUND)
    } else {
        poly(vec![ARROW_TIP, ARROW_LEFT, ARROW_RIGHT], ROUND)
    };
    if !style.tail {
        return body;
    }
    // The tail leaves the back along the arrow's axis.
    let start = (back.0 - axis.0 * 0.16, back.1 - axis.1 * 0.16);
    let end = (back.0 + axis.0 * 0.19, back.1 + axis.1 * 0.19);
    union(vec![body, capsule(start, end, 0.068)])
}

fn head(tip: (f32, f32), ang: f32) -> Sdf {
    let size = 0.15;
    let a = ang.to_radians();
    let (dx, dy) = (a.sin(), -a.cos());
    let (px, py) = (-dy, dx);
    let (bx, by) = (tip.0 - dx * size, tip.1 - dy * size);
    poly(vec![tip, (bx + px * size * 0.9, by + py * size * 0.9), (bx - px * size * 0.9, by - py * size * 0.9)], 0.025)
}

fn double_arrow() -> Sdf {
    union(vec![capsule((0.5, 0.26), (0.5, 0.74), 0.03), head((0.5, 0.11), 0.0), head((0.5, 0.89), 180.0)])
}

fn spinner(cx: f32, cy: f32, s: f32, phase: f32) -> Sdf {
    union(
        (0..8)
            .map(|i| {
                let a = phase - i as f32 * (PI / 5.0);
                let r = (0.075 - i as f32 * 0.007) * s;
                circle((cx + a.cos() * 0.28 * s, cy + a.sin() * 0.28 * s), r)
            })
            .collect(),
    )
}

/// The distance field of `shape` (unit square, negative inside) and its
/// hotspot (unit square).
fn shape_sdf(shape: Shape, style: ArrowStyle, frame: u32) -> (Sdf, (f32, f32)) {
    let phase = 2.0 * PI * (frame % FRAMES) as f32 / FRAMES as f32;
    let c = (0.5, 0.5);
    match shape {
        Shape::Arrow => (arrow(style), ARROW_HOT),
        Shape::Text => (
            union(vec![
                capsule((0.5, 0.2), (0.5, 0.8), 0.03),
                capsule((0.38, 0.2), (0.62, 0.2), 0.03),
                capsule((0.38, 0.8), (0.62, 0.8), 0.03),
            ]),
            c,
        ),
        Shape::Hand => (union(vec![capsule((0.40, 0.16), (0.40, 0.52), 0.07), rbox((0.54, 0.64), 0.21, 0.17, 0.09)]), (0.40, 0.10)),
        Shape::Grab => (
            union(vec![
                rbox((0.5, 0.58), 0.25, 0.20, 0.10),
                capsule((0.32, 0.36), (0.32, 0.48), 0.06),
                capsule((0.44, 0.30), (0.44, 0.46), 0.06),
                capsule((0.56, 0.30), (0.56, 0.46), 0.06),
                capsule((0.68, 0.36), (0.68, 0.48), 0.06),
            ]),
            c,
        ),
        Shape::Grabbing => (
            union(vec![
                rbox((0.5, 0.58), 0.25, 0.18, 0.10),
                circle((0.32, 0.42), 0.065),
                circle((0.44, 0.39), 0.065),
                circle((0.56, 0.39), 0.065),
                circle((0.68, 0.42), 0.065),
            ]),
            c,
        ),
        Shape::Crosshair => (union(vec![capsule((0.5, 0.18), (0.5, 0.82), 0.035), capsule((0.18, 0.5), (0.82, 0.5), 0.035)]), c),
        Shape::ResizeNs => (double_arrow(), c),
        Shape::ResizeEw => (rot(double_arrow(), 90.0), c),
        Shape::ResizeNesw => (rot(double_arrow(), 45.0), c),
        Shape::ResizeNwse => (rot(double_arrow(), -45.0), c),
        Shape::Move => (union(vec![double_arrow(), rot(double_arrow(), 90.0)]), c),
        Shape::NotAllowed => (union(vec![ring(c, 0.30, 0.05), capsule((0.29, 0.29), (0.71, 0.71), 0.05)]), c),
        // A question mark in a ring: the hook as a chain of short strokes.
        Shape::Help => {
            let hook = [(0.40, 0.40), (0.42, 0.33), (0.5, 0.29), (0.58, 0.33), (0.60, 0.40), (0.56, 0.46), (0.5, 0.50), (0.5, 0.56)];
            let mut parts: Vec<Sdf> = hook.windows(2).map(|w| capsule(w[0], w[1], 0.042)).collect();
            parts.push(ring(c, 0.34, 0.04));
            parts.push(circle((0.5, 0.67), 0.05));
            (union(parts), c)
        }
        Shape::Wait => (spinner(0.5, 0.5, 1.0, phase), c),
        Shape::Progress => (
            union(vec![xf(arrow(style), 0.72, 0.03, 0.03), spinner(0.70, 0.70, 0.55, phase)]),
            (0.03 + ARROW_HOT.0 * 0.72, 0.03 + ARROW_HOT.1 * 0.72),
        ),
    }
}

/// Outline width in pixels at `size` (Glitter: 4.5 % of the size, at
/// least 1.3 px).
fn outline_width(size: u32) -> f32 {
    (0.045 * size as f32).max(1.3)
}

fn put(out: &mut [u8], i: usize, fill: [u8; 3], outline: [u8; 3], cover: f32, fill_cover: f32) {
    let mix = |o: u8, f: u8| o as f32 * (1.0 - fill_cover) + f as f32 * fill_cover;
    let a = cover.clamp(0.0, 1.0);
    out[i] = (mix(outline[0], fill[0]) * a).round() as u8;
    out[i + 1] = (mix(outline[1], fill[1]) * a).round() as u8;
    out[i + 2] = (mix(outline[2], fill[2]) * a).round() as u8;
    out[i + 3] = (a * 255.0).round() as u8;
}

/// Draw `shape` at `size` px: `fill` inside, `outline` around it.
pub fn draw(shape: Shape, style: ArrowStyle, size: u32, fill: [u8; 3], outline: [u8; 3], frame: u32) -> Picture {
    let size = size.clamp(8, 512);
    let (f, hot) = shape_sdf(shape, style, frame);
    let n = size as f32;
    let w = outline_width(size);
    let mut rgba = vec![0u8; (size * size * 4) as usize];
    for y in 0..size {
        for x in 0..size {
            let s = f((x as f32 + 0.5) / n, (y as f32 + 0.5) / n) * n;
            let cover = (w - s + 0.5).clamp(0.0, 1.0);
            if cover <= 0.0 {
                continue;
            }
            let fill_cover = (-s + 0.5).clamp(0.0, 1.0);
            put(&mut rgba, ((y * size + x) * 4) as usize, fill, outline, cover, fill_cover);
        }
    }
    Picture { size, rgba, hot: (hot.0 * n, hot.1 * n) }
}

/// A flat picture (only its shape counts: alpha, straight RGBA) turned
/// into a cursor of `size` px: fitted in the square, filled, outlined. The
/// hotspot is its top-left-most opaque pixel unless `hot` (0..1 of the
/// square) is given.
pub fn from_image(width: u32, height: u32, rgba: &[u8], size: u32, fill: [u8; 3], outline: [u8; 3], hot: Option<(f32, f32)>) -> Picture {
    let size = size.clamp(8, 512);
    let n = size as usize;
    let w = outline_width(size);
    // Room for the outline all round.
    let pad = w.ceil() + 1.0;
    let inner = (size as f32 - pad * 2.0).max(1.0);
    let k = (inner / width.max(1) as f32).min(inner / height.max(1) as f32);
    let dw = width as f32 * k;
    let (ox, oy) = ((size as f32 - dw) * 0.5, pad);
    // Coverage: the picture's alpha averaged over each target pixel (4×4
    // samples).
    let mut cover = vec![0f32; n * n];
    for y in 0..n {
        for x in 0..n {
            let mut acc = 0.0;
            for sy in 0..4 {
                for sx in 0..4 {
                    let fx = (x as f32 + (sx as f32 + 0.5) / 4.0 - ox) / k;
                    let fy = (y as f32 + (sy as f32 + 0.5) / 4.0 - oy) / k;
                    if fx < 0.0 || fy < 0.0 || fx >= width as f32 || fy >= height as f32 {
                        continue;
                    }
                    let i = ((fy as u32 * width + fx as u32) * 4 + 3) as usize;
                    acc += rgba.get(i).copied().unwrap_or(0) as f32 / 255.0;
                }
            }
            cover[y * n + x] = acc / 16.0;
        }
    }
    // Distance to the shape (pixels), two-pass chamfer.
    let mut dist: Vec<f32> = cover.iter().map(|&c| if c >= 0.5 { 0.0 } else { f32::MAX }).collect();
    let d2 = std::f32::consts::SQRT_2;
    for y in 0..n {
        for x in 0..n {
            let mut d = dist[y * n + x];
            if x > 0 {
                d = d.min(dist[y * n + x - 1] + 1.0);
            }
            if y > 0 {
                d = d.min(dist[(y - 1) * n + x] + 1.0);
                if x > 0 {
                    d = d.min(dist[(y - 1) * n + x - 1] + d2);
                }
                if x + 1 < n {
                    d = d.min(dist[(y - 1) * n + x + 1] + d2);
                }
            }
            dist[y * n + x] = d;
        }
    }
    for y in (0..n).rev() {
        for x in (0..n).rev() {
            let mut d = dist[y * n + x];
            if x + 1 < n {
                d = d.min(dist[y * n + x + 1] + 1.0);
            }
            if y + 1 < n {
                d = d.min(dist[(y + 1) * n + x] + 1.0);
                if x + 1 < n {
                    d = d.min(dist[(y + 1) * n + x + 1] + d2);
                }
                if x > 0 {
                    d = d.min(dist[(y + 1) * n + x - 1] + d2);
                }
            }
            dist[y * n + x] = d;
        }
    }
    let mut out = vec![0u8; n * n * 4];
    for i in 0..n * n {
        let c = cover[i];
        let ring = (w - dist[i] + 0.5).clamp(0.0, 1.0);
        let total = c.max(ring);
        if total <= 0.0 {
            continue;
        }
        put(&mut out, i * 4, fill, outline, total, (c / total.max(1e-3)).clamp(0.0, 1.0));
    }
    let hot = match hot {
        Some((hx, hy)) => (hx.clamp(0.0, 1.0) * size as f32, hy.clamp(0.0, 1.0) * size as f32),
        None => (0..n * n)
            .find(|&i| cover[i] >= 0.5)
            .map_or((0.0, 0.0), |i| ((i % n) as f32 + 0.5, (i / n) as f32 + 0.5)),
    };
    Picture { size, rgba: out, hot }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alpha_at(p: &Picture, x: f32, y: f32) -> u8 {
        let (x, y) = ((x * p.size as f32) as u32, (y * p.size as f32) as u32);
        p.rgba[((y * p.size + x) * 4 + 3) as usize]
    }

    #[test]
    fn the_notch_and_the_tail_change_the_back_of_the_arrow() {
        let fill = [30, 30, 46];
        let outline = [200, 210, 240];
        let plain = draw(Shape::Arrow, ArrowStyle::default(), 64, fill, outline, 0);
        let notch = draw(Shape::Arrow, ArrowStyle { notch: true, tail: false }, 64, fill, outline, 0);
        let tail = draw(Shape::Arrow, ArrowStyle { notch: false, tail: true }, 64, fill, outline, 0);
        // The middle of the back edge is solid on the plain arrow and cut
        // away with the notch.
        assert_eq!(alpha_at(&plain, 0.44, 0.68), 255);
        assert_eq!(alpha_at(&notch, 0.44, 0.68), 0);
        // Below the back only the tail reaches.
        assert_eq!(alpha_at(&plain, 0.52, 0.86), 0);
        assert!(alpha_at(&tail, 0.50, 0.84) > 200);
        // The hotspot is at the tip.
        assert!(plain.hot.0 < 12.0 && plain.hot.1 < 8.0);
    }

    #[test]
    fn every_shape_draws_something_inside_its_square() {
        for shape in [
            Shape::Arrow,
            Shape::Text,
            Shape::Hand,
            Shape::Grab,
            Shape::Grabbing,
            Shape::Crosshair,
            Shape::ResizeNs,
            Shape::ResizeEw,
            Shape::ResizeNesw,
            Shape::ResizeNwse,
            Shape::Move,
            Shape::NotAllowed,
            Shape::Help,
            Shape::Wait,
            Shape::Progress,
        ] {
            let p = draw(shape, ArrowStyle::default(), 32, [0, 0, 0], [255, 255, 255], 3);
            let solid = p.rgba.chunks(4).filter(|px| px[3] > 128).count();
            assert!(solid > 20, "{shape:?}: {solid}");
            // Nothing touches the border (the outline is not cut off).
            let n = p.size as usize;
            for i in 0..n {
                for (x, y) in [(i, 0), (i, n - 1), (0, i), (n - 1, i)] {
                    assert!(p.rgba[(y * n + x) * 4 + 3] < 200, "{shape:?} at {x},{y}");
                }
            }
        }
    }

    #[test]
    fn a_flat_picture_gets_filled_and_outlined() {
        // A white 10×10 square.
        let rgba = vec![255u8; 10 * 10 * 4];
        let p = from_image(10, 10, &rgba, 32, [10, 20, 30], [250, 240, 230], None);
        let n = p.size as usize;
        let mid = (n / 2 * n + n / 2) * 4;
        assert_eq!(&p.rgba[mid..mid + 4], &[10, 20, 30, 255], "filled with the fill colour");
        // The outline sits just outside the shape: find a pixel left of it
        // that is the outline colour.
        let row = n / 2;
        let first = (0..n).find(|&x| p.rgba[(row * n + x) * 4 + 3] > 128).unwrap();
        let px = &p.rgba[(row * n + first) * 4..(row * n + first) * 4 + 4];
        assert!(px[0] > 200, "outline at the edge: {px:?}");
        assert!(p.hot.0 < n as f32 / 2.0 && p.hot.1 < n as f32 / 2.0);
    }
}

#[cfg(test)]
mod sheet {
    use super::*;

    /// `LEAFY_CURSOR_SHEET=out.png cargo test -p leafy-render cursor_sheet`
    #[test]
    fn cursor_sheet() {
        let Some(path) = std::env::var_os("LEAFY_CURSOR_SHEET") else { return };
        let n = 64u32;
        let shapes = [
            Shape::Arrow, Shape::Text, Shape::Hand, Shape::Grab, Shape::Grabbing, Shape::Crosshair, Shape::ResizeNs, Shape::ResizeEw,
            Shape::ResizeNesw, Shape::ResizeNwse, Shape::Move, Shape::NotAllowed, Shape::Help, Shape::Wait, Shape::Progress,
        ];
        let styles = [ArrowStyle::default(), ArrowStyle { notch: true, tail: false }, ArrowStyle { notch: false, tail: true }, ArrowStyle { notch: true, tail: true }];
        let (cols, rows) = (8u32, 2 + styles.len() as u32);
        let (w, h) = (cols * n, rows * n);
        let mut img = vec![0u8; (w * h * 4) as usize];
        for px in img.chunks_mut(4) {
            px.copy_from_slice(&[0xa6, 0xad, 0xc8, 255]);
        }
        let mut blit = |p: &Picture, cx: u32, cy: u32| {
            for y in 0..p.size {
                for x in 0..p.size {
                    let s = ((y * p.size + x) * 4) as usize;
                    let d = (((cy + y) * w + cx + x) * 4) as usize;
                    let a = p.rgba[s + 3] as u32;
                    for c in 0..3 {
                        img[d + c] = (p.rgba[s + c] as u32 + img[d + c] as u32 * (255 - a) / 255) as u8;
                    }
                }
            }
        };
        let fill = [0x1e, 0x1e, 0x2e];
        let outline = [0xcb, 0xa6, 0xf7];
        for (i, s) in shapes.iter().enumerate() {
            let p = draw(*s, ArrowStyle::default(), n, fill, outline, 2);
            blit(&p, (i as u32 % cols) * n, (i as u32 / cols) * n);
        }
        for (r, st) in styles.iter().enumerate() {
            for (c, size) in [24u32, 32, 48, 64].iter().enumerate() {
                let p = draw(Shape::Arrow, *st, *size, fill, outline, 0);
                blit(&p, c as u32 * n, (2 + r as u32) * n);
            }
        }
        std::fs::write(path, crate::png::encode_png(w, h, &img)).unwrap();
    }
}
