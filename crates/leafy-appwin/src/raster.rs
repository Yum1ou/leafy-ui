//! The drawing apps' engine: a document of RGBA layers, strokes and shapes
//! as coverage masks, undo by changed area, adjustments and effects, and
//! OpenRaster files (Krita and GIMP open them too).

use leafy_render::png::{decode_png_limit, encode_png, Image};
use std::path::Path;
use std::sync::Arc;

pub type Rgba = [u8; 4];
/// Left, top, right, bottom (exclusive), in document pixels.
pub type Area = [i32; 4];

pub const MAX_PIXELS: u64 = 64 << 20;
const MAX_UNDO_BYTES: usize = 192 << 20;

pub fn meet(a: Area, b: Area) -> Area {
    let r = [a[0].max(b[0]), a[1].max(b[1]), a[2].min(b[2]), a[3].min(b[3])];
    if r[2] <= r[0] || r[3] <= r[1] { [0; 4] } else { r }
}

pub fn join(a: Area, b: Area) -> Area {
    if a[2] <= a[0] {
        b
    } else if b[2] <= b[0] {
        a
    } else {
        [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])]
    }
}

fn is_empty(a: Area) -> bool {
    a[2] <= a[0] || a[3] <= a[1]
}

#[derive(Clone)]
pub struct Layer {
    pub name: String,
    pub visible: bool,
    pub opacity: f32,
    pub blend: Blend,
    pub px: Arc<Vec<u8>>,
}

/// How a layer mixes with what lies under it.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum Blend {
    #[default]
    Normal,
    Multiply,
    Screen,
    Overlay,
    Add,
    Darken,
    Lighten,
    Difference,
}

/// (name, what OpenRaster calls it)
pub const BLENDS: [(Blend, &str, &str); 8] = [
    (Blend::Normal, "Normal", "svg:src-over"),
    (Blend::Multiply, "Multiply", "svg:multiply"),
    (Blend::Screen, "Lighten softly", "svg:screen"),
    (Blend::Overlay, "Overlay", "svg:overlay"),
    (Blend::Add, "Add", "svg:plus"),
    (Blend::Darken, "Darker one", "svg:darken"),
    (Blend::Lighten, "Lighter one", "svg:lighten"),
    (Blend::Difference, "Difference", "svg:difference"),
];

impl Blend {
    fn one(self, top: u32, under: u32) -> u32 {
        match self {
            Blend::Normal => top,
            Blend::Multiply => top * under / 255,
            Blend::Screen => 255 - (255 - top) * (255 - under) / 255,
            Blend::Overlay if under < 128 => 2 * top * under / 255,
            Blend::Overlay => 255 - 2 * (255 - top) * (255 - under) / 255,
            Blend::Add => (top + under).min(255),
            Blend::Darken => top.min(under),
            Blend::Lighten => top.max(under),
            Blend::Difference => top.abs_diff(under),
        }
    }
    /// The colour that, laid plainly, gives this mix.
    fn mixed(self, top: &[u8], under: &[u8]) -> Rgba {
        let a = under[3] as u32;
        let f = |i: usize| ((top[i] as u32 * (255 - a) + self.one(top[i] as u32, under[i] as u32) * a) / 255) as u8;
        [f(0), f(1), f(2), 0]
    }
}

#[derive(Clone)]
struct State {
    w: i32,
    h: i32,
    layers: Vec<Layer>,
    active: usize,
}

enum Step {
    /// Pixels a layer had in an area.
    Patch(usize, Area, Vec<u8>),
    All(Box<State>),
}

impl Step {
    fn bytes(&self) -> usize {
        match self {
            Step::Patch(_, _, b) => b.len(),
            // Untouched layers are shared; counted as if one was not.
            Step::All(s) => (s.w * s.h * 4) as usize,
        }
    }
}

pub struct Doc {
    pub w: i32,
    pub h: i32,
    /// Bottom first.
    pub layers: Vec<Layer>,
    pub active: usize,
    /// The box around what is selected…
    pub selection: Option<Area>,
    /// …and its shape, when it is not the whole box: a byte for every pixel
    /// of the picture. Set both with [`Doc::select`].
    pub chosen: Option<Arc<Vec<u8>>>,
    /// Clear pixels stay clear under paint.
    pub locked: bool,
    /// What the next step is called.
    pub label: &'static str,
    undo: Vec<(&'static str, Step)>,
    redo: Vec<(&'static str, Step)>,
    /// All layers together.
    pub flat: Image,
    /// Part of `flat` changed since [`Doc::take_dirty`].
    dirty: Area,
    /// The active layer before the stroke under way, and where it reached.
    base: Option<Arc<Vec<u8>>>,
    touched: Area,
    mask: Vec<u8>,
    pub changed: bool,
    /// Steps ever taken: tells a new one from none.
    pub pushes: u32,
}

/// Colour over colour, both straight alpha.
pub(crate) fn over(top: Rgba, a: u32, under: &mut [u8]) {
    if a == 0 {
        return;
    }
    if a == 255 {
        under[..3].copy_from_slice(&top[..3]);
        under[3] = 255;
        return;
    }
    let ua = under[3] as u32 * (255 - a) / 255;
    let out = a + ua;
    for i in 0..3 {
        under[i] = ((top[i] as u32 * a + under[i] as u32 * ua + out / 2) / out) as u8;
    }
    under[3] = out as u8;
}

impl Doc {
    pub fn new(w: i32, h: i32, fill: Option<Rgba>) -> Doc {
        let image = Image { width: w as u32, height: h as u32, rgba: fill.unwrap_or([0; 4]).repeat((w * h) as usize) };
        let mut d = Doc::from_image(image, "1");
        if fill.is_some() {
            let px = vec![0; (w * h * 4) as usize];
            d.layers.push(Layer { name: "2".into(), visible: true, opacity: 1.0, blend: Blend::Normal, px: Arc::new(px) });
            d.active = 1;
        }
        d
    }

    pub fn from_image(img: Image, name: &str) -> Doc {
        let (w, h) = (img.width as i32, img.height as i32);
        let layer = Layer { name: name.into(), visible: true, opacity: 1.0, blend: Blend::Normal, px: Arc::new(img.rgba) };
        Doc::from_state(State { w, h, layers: vec![layer], active: 0 })
    }

    fn from_state(s: State) -> Doc {
        let mut d = Doc {
            w: s.w,
            h: s.h,
            layers: s.layers,
            active: s.active,
            selection: None,
            chosen: None,
            locked: false,
            label: "",
            undo: Vec::new(),
            redo: Vec::new(),
            flat: Image { width: 0, height: 0, rgba: Vec::new() },
            dirty: [0; 4],
            base: None,
            touched: [0; 4],
            mask: Vec::new(),
            changed: false,
            pushes: 0,
        };
        d.refresh();
        d
    }

    pub fn full(&self) -> Area {
        [0, 0, self.w, self.h]
    }
    /// Where drawing may land.
    pub fn bounds(&self) -> Area {
        self.selection.map_or(self.full(), |s| meet(s, self.full()))
    }
    pub fn select(&mut self, area: Option<Area>, shape: Option<Arc<Vec<u8>>>) {
        // Its edge is drawn on the picture.
        for a in [self.chosen.as_ref().and(self.selection), shape.as_ref().and(area)].into_iter().flatten() {
            self.dirty = join(self.dirty, [a[0] - 1, a[1] - 1, a[2] + 1, a[3] + 1]);
        }
        (self.selection, self.chosen) = (area.filter(|a| !is_empty(*a)), shape.filter(|_| area.is_some_and(|a| !is_empty(a))));
    }
    /// Select by a mask; an empty one selects nothing.
    pub fn select_mask(&mut self, mask: Vec<u8>) {
        let w = self.w as usize;
        let mut a = [i32::MAX, i32::MAX, 0, 0];
        for (y, row) in mask.chunks_exact(w).enumerate() {
            if let Some(l) = row.iter().position(|v| *v > 0) {
                let r = row.iter().rposition(|v| *v > 0).unwrap_or(l);
                a = [a[0].min(l as i32), a[1].min(y as i32), a[2].max(r as i32 + 1), y as i32 + 1];
            }
        }
        if a[0] == i32::MAX {
            return self.select(None, None);
        }
        let whole = (a[1]..a[3]).all(|y| mask[y as usize * w + a[0] as usize..y as usize * w + a[2] as usize].iter().all(|v| *v > 0));
        self.select(Some(a), (!whole).then(|| Arc::new(mask)));
    }
    /// The selection as a mask of the whole picture.
    pub fn mask(&self) -> Vec<u8> {
        if let Some(m) = &self.chosen {
            return m.to_vec();
        }
        let mut m = vec![0; (self.w * self.h) as usize];
        if let Some(a) = self.selection {
            let a = meet(a, self.full());
            for y in a[1]..a[3] {
                m[(y * self.w + a[0]) as usize..(y * self.w + a[2]) as usize].fill(255);
            }
        }
        m
    }
    pub fn select_rest(&mut self) {
        let m = if self.selection.is_none() { Vec::new() } else { self.mask() };
        if m.is_empty() {
            return self.select(Some(self.full()), None);
        }
        self.select_mask(m.into_iter().map(|v| 255 - v).collect());
    }
    /// The area inside a hand-drawn line.
    pub fn select_line(&mut self, line: &[(f32, f32)]) {
        let mut m = vec![0; (self.w * self.h) as usize];
        let mut cuts: Vec<f32> = Vec::new();
        for y in 0..self.h {
            let v = y as f32 + 0.5;
            cuts.clear();
            for (i, a) in line.iter().enumerate() {
                let b = line[(i + 1) % line.len()];
                if (a.1 <= v) != (b.1 <= v) {
                    cuts.push(a.0 + (v - a.1) / (b.1 - a.1) * (b.0 - a.0));
                }
            }
            cuts.sort_by(f32::total_cmp);
            for c in cuts.chunks_exact(2) {
                let (l, r) = (c[0].round().clamp(0.0, self.w as f32) as usize, c[1].round().clamp(0.0, self.w as f32) as usize);
                m[y as usize * self.w as usize..][l..r.max(l)].fill(255);
            }
        }
        self.select_mask(m);
    }
    /// The magic wand; `add` keeps what was selected.
    pub fn wand(&mut self, x: i32, y: i32, tolerance: u8, everywhere: bool, add: bool) {
        let old = add.then(|| self.mask());
        self.select(None, None);
        if x < 0 || y < 0 || x >= self.w || y >= self.h {
            return;
        }
        self.begin();
        self.flood(x, y, tolerance, everywhere);
        let mut m = std::mem::take(&mut self.mask);
        self.base = None;
        if let Some(old) = old {
            m.iter_mut().zip(old).for_each(|(a, b)| *a = (*a).max(b));
        }
        self.select_mask(m);
    }

    pub fn layer(&self) -> &Layer {
        &self.layers[self.active]
    }

    /// Recompute everything seen.
    pub fn refresh(&mut self) {
        if self.flat.width as i32 != self.w || self.flat.height as i32 != self.h {
            self.flat = Image { width: self.w as u32, height: self.h as u32, rgba: vec![0; (self.w * self.h * 4) as usize] };
        }
        self.flatten(self.full());
    }

    fn flatten(&mut self, area: Area) {
        let a = meet(area, self.full());
        if is_empty(a) {
            return;
        }
        let n = ((a[2] - a[0]) * 4) as usize;
        for y in a[1]..a[3] {
            let o = ((y * self.w + a[0]) * 4) as usize;
            let row = &mut self.flat.rgba[o..o + n];
            row.fill(0);
            for l in self.layers.iter().filter(|l| l.visible && l.opacity > 0.0) {
                let k = (l.opacity * 255.0).round() as u32;
                for (d, s) in row.chunks_exact_mut(4).zip(l.px[o..o + n].chunks_exact(4)) {
                    let c = if l.blend == Blend::Normal { [s[0], s[1], s[2], 0] } else { l.blend.mixed(s, d) };
                    over(c, s[3] as u32 * k / 255, d);
                }
            }
        }
        self.dirty = join(self.dirty, a);
    }

    pub fn take_dirty(&mut self) -> Area {
        std::mem::take(&mut self.dirty)
    }

    // ---- undo

    fn push(&mut self, s: Step) {
        self.undo.push((self.label, s));
        self.redo.clear();
        self.pushes = self.pushes.wrapping_add(1);
        self.changed = true;
        while self.undo.len() > 1 && self.undo.iter().map(|s| s.1.bytes()).sum::<usize>() > MAX_UNDO_BYTES {
            self.undo.remove(0);
        }
    }
    fn state(&self) -> State {
        State { w: self.w, h: self.h, layers: self.layers.clone(), active: self.active }
    }
    /// Before a change to the layers or the size.
    pub fn remember(&mut self) {
        let s = self.state();
        self.push(Step::All(Box::new(s)));
    }
    pub fn forget_redo(&mut self) {
        self.redo.clear();
    }
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }
    fn swap(&mut self, step: Step) -> Step {
        match step {
            Step::Patch(layer, a, old) => {
                let now = self.copy_area(layer, a);
                self.active = layer.min(self.layers.len() - 1);
                self.put(layer, a, &old);
                self.flatten(a);
                Step::Patch(layer, a, now)
            }
            Step::All(s) => {
                let now = self.state();
                (self.w, self.h, self.layers, self.active) = (s.w, s.h, s.layers, s.active);
                self.select(None, None);
                self.refresh();
                Step::All(Box::new(now))
            }
        }
    }
    /// The names of the steps, and how many of them are done.
    pub fn history(&self) -> (Vec<&'static str>, usize) {
        (self.undo.iter().chain(self.redo.iter().rev()).map(|s| s.0).collect(), self.undo.len())
    }
    /// Undo or redo until `n` steps are done.
    pub fn go(&mut self, n: usize) {
        self.finish();
        while self.undo.len() > n {
            self.undo();
        }
        while self.undo.len() < n && !self.redo.is_empty() {
            self.redo();
        }
    }
    pub fn undo(&mut self) {
        self.finish();
        if let Some((name, s)) = self.undo.pop() {
            let back = (name, self.swap(s));
            self.redo.push(back);
            self.changed = true;
        }
    }
    pub fn redo(&mut self) {
        if let Some((name, s)) = self.redo.pop() {
            let back = (name, self.swap(s));
            self.undo.push(back);
            self.changed = true;
        }
    }

    fn copy_area(&self, layer: usize, a: Area) -> Vec<u8> {
        cut(&self.layers[layer].px, self.w, a)
    }
    fn put(&mut self, layer: usize, a: Area, bytes: &[u8]) {
        let n = ((a[2] - a[0]) * 4) as usize;
        let w = self.w;
        let px = Arc::make_mut(&mut self.layers[layer].px);
        for (i, y) in (a[1]..a[3]).enumerate() {
            let o = ((y * w + a[0]) * 4) as usize;
            px[o..o + n].copy_from_slice(&bytes[i * n..(i + 1) * n]);
        }
    }

    // ---- strokes and shapes

    /// Start changing the active layer; what [`Doc::finish`] ends.
    pub fn begin(&mut self) {
        self.finish();
        self.base = Some(self.layers[self.active].px.clone());
        self.touched = [0; 4];
        self.mask.clear();
        self.mask.resize((self.w * self.h) as usize, 0);
    }
    pub fn busy(&self) -> bool {
        self.base.is_some()
    }

    /// Keep the change as one undo step.
    pub fn finish(&mut self) {
        let Some(base) = self.base.take() else { return };
        self.mask = Vec::new();
        if !is_empty(self.touched) {
            let old = cut(&base, self.w, self.touched);
            self.push(Step::Patch(self.active, self.touched, old));
        }
    }

    /// Forget the change.
    pub fn cancel(&mut self) {
        if let Some(base) = self.base.take() {
            self.layers[self.active].px = base;
            self.mask = Vec::new();
            self.flatten(self.touched);
        }
    }

    /// Drop the mask (a shape being dragged is drawn anew each time).
    pub fn restart(&mut self) {
        let a = self.touched;
        if is_empty(a) {
            return;
        }
        for y in a[1]..a[3] {
            self.mask[(y * self.w + a[0]) as usize..(y * self.w + a[2]) as usize].fill(0);
        }
        if let Some(base) = &self.base {
            let old = cut(base, self.w, a);
            self.put(self.active, a, &old);
            self.flatten(a);
        }
        self.touched = [0; 4];
    }

    /// Cover pixels of `area`: `cover(x, y)` 0..1 at a pixel's centre; a
    /// pixel keeps the most it ever got. Then lay `ink` through the mask.
    pub fn stamp(&mut self, area: Area, ink: Ink, cover: impl Fn(f32, f32) -> f32) {
        let a = meet(area, self.bounds());
        if is_empty(a) || self.base.is_none() {
            return;
        }
        for y in a[1]..a[3] {
            let row = (y * self.w) as usize;
            for x in a[0]..a[2] {
                let c = (cover(x as f32 + 0.5, y as f32 + 0.5).clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                let m = &mut self.mask[row + x as usize];
                *m = (*m).max(c);
            }
        }
        self.lay(a, ink);
    }

    fn lay(&mut self, a: Area, ink: Ink) {
        let Some(base) = self.base.clone() else { return };
        let (w, h) = (self.w, self.h);
        let (chosen, locked) = (self.chosen.clone(), self.locked);
        let px = Arc::make_mut(&mut self.layers[self.active].px);
        for y in a[1]..a[3] {
            for x in a[0]..a[2] {
                let i = (y * w + x) as usize;
                let m = chosen.as_ref().map_or(self.mask[i] as u32, |c| self.mask[i] as u32 * c[i] as u32 / 255);
                let o = i * 4;
                let d = &mut px[o..o + 4];
                d.copy_from_slice(&base[o..o + 4]);
                match ink {
                    Ink::Paint(c) => over(c, m * c[3] as u32 / 255, d),
                    Ink::Erase(k) => d[3] = (d[3] as u32 * (255 - m * k as u32 / 255) / 255) as u8,
                    Ink::Clone(dx, dy, k) => {
                        let (sx, sy) = (x + dx, y + dy);
                        if sx >= 0 && sy >= 0 && sx < w && sy < h {
                            let s = ((sy * w + sx) * 4) as usize;
                            let c = [base[s], base[s + 1], base[s + 2], base[s + 3]];
                            over(c, m * c[3] as u32 / 255 * k as u32 / 255, d);
                        }
                    }
                    Ink::Recolour(from, to, tolerance) => {
                        if d[3] > 0 && (0..3).all(|i| d[i].abs_diff(from[i]) <= tolerance) {
                            let k = (m * to[3] as u32 / 255) as i32;
                            // Lighter and darker spots stay so.
                            (0..3).for_each(|i| {
                                let want = (to[i] as i32 + d[i] as i32 - from[i] as i32).clamp(0, 255);
                                d[i] = (d[i] as i32 + (want - d[i] as i32) * k / 255) as u8;
                            });
                        }
                    }
                }
                if locked && !matches!(ink, Ink::Erase(_)) {
                    d[3] = base[o + 3];
                }
            }
        }
        self.touched = join(self.touched, a);
        self.flatten(a);
    }

    /// A round brush dragged from `p` to `q` (x, y, radius).
    pub fn segment(&mut self, p: (f32, f32, f32), q: (f32, f32, f32), hard: f32, ink: Ink) {
        let r = p.2.max(q.2) + 1.0;
        let area = [(p.0.min(q.0) - r).floor() as i32, (p.1.min(q.1) - r).floor() as i32, (p.0.max(q.0) + r).ceil() as i32, (p.1.max(q.1) + r).ceil() as i32];
        let (dx, dy) = (q.0 - p.0, q.1 - p.1);
        let len2 = dx * dx + dy * dy;
        self.stamp(area, ink, |x, y| {
            let t = if len2 > 0.0 { (((x - p.0) * dx + (y - p.1) * dy) / len2).clamp(0.0, 1.0) } else { 0.0 };
            let d = (x - p.0 - t * dx).hypot(y - p.1 - t * dy);
            let r = p.2 + (q.2 - p.2) * t;
            let soft = (r * (1.0 - hard)).max(0.5);
            let k = ((r + 0.5 - d) / (soft + 0.5)).clamp(0.0, 1.0);
            if hard < 0.95 { k * k * (3.0 - 2.0 * k) } else { k }
        });
    }

    /// Whole square pixels from `p` to `q`, `size` wide.
    pub fn pixels(&mut self, p: (f32, f32), q: (f32, f32), size: i32, ink: Ink) {
        let (mut x, mut y) = (p.0.floor() as i32, p.1.floor() as i32);
        let (x1, y1) = (q.0.floor() as i32, q.1.floor() as i32);
        let (dx, dy) = ((x1 - x).abs(), -(y1 - y).abs());
        let (sx, sy) = ((x1 - x).signum(), (y1 - y).signum());
        let mut err = dx + dy;
        loop {
            let (l, t) = (x - (size - 1) / 2, y - (size - 1) / 2);
            self.stamp([l, t, l + size, t + size], ink, |_, _| 1.0);
            if (x, y) == (x1, y1) {
                break;
            }
            let e2 = 2 * err;
            if e2 >= dy {
                err += dy;
                x += sx;
            }
            if e2 <= dx {
                err += dx;
                y += sy;
            }
        }
    }

    pub fn shape(&mut self, kind: Shape, p: (f32, f32), q: (f32, f32), width: f32, filled: bool, ink: Ink) {
        let half = width * 0.5;
        if kind == Shape::Line {
            return self.segment((p.0, p.1, half), (q.0, q.1, half), 1.0, ink);
        }
        let g = half + 1.0;
        if let Shape::Form(n) = kind {
            let (at, size) = ((p.0.min(q.0), p.1.min(q.1)), ((q.0 - p.0).abs(), (q.1 - p.1).abs()));
            let line: Vec<(f32, f32)> = outline(FORMS[n as usize % FORMS.len()].1).into_iter().map(|v| (at.0 + v.0 * size.0, at.1 + v.1 * size.1)).collect();
            let area = [(at.0 - g).floor() as i32, (at.1 - g).floor() as i32, (at.0 + size.0 + g).ceil() as i32, (at.1 + size.1 + g).ceil() as i32];
            return self.stamp(area, ink, |x, y| {
                let (mut d, mut inside) = (f32::MAX, false);
                for (i, a) in line.iter().enumerate() {
                    let b = line[(i + 1) % line.len()];
                    let (ex, ey) = (b.0 - a.0, b.1 - a.1);
                    let t = (((x - a.0) * ex + (y - a.1) * ey) / (ex * ex + ey * ey).max(1e-6)).clamp(0.0, 1.0);
                    d = d.min((x - a.0 - t * ex).hypot(y - a.1 - t * ey));
                    if (a.1 <= y) != (b.1 <= y) && x < a.0 + (y - a.1) / (b.1 - a.1) * ex {
                        inside = !inside;
                    }
                }
                if filled { 0.5 + if inside { d } else { -d } } else { half + 0.5 - d }
            });
        }
        let (l, t, r, b) = (p.0.min(q.0), p.1.min(q.1), p.0.max(q.0), p.1.max(q.1));
        let (cx, cy, hw, hh) = ((l + r) * 0.5, (t + b) * 0.5, (r - l) * 0.5, (b - t) * 0.5);
        let area = [(l - g).floor() as i32, (t - g).floor() as i32, (r + g).ceil() as i32, (b + g).ceil() as i32];
        self.stamp(area, ink, |x, y| {
            let (dx, dy) = ((x - cx).abs(), (y - cy).abs());
            let d = if kind == Shape::Rect {
                let (ox, oy) = (dx - hw, dy - hh);
                ox.max(0.0).hypot(oy.max(0.0)) + ox.max(oy).min(0.0)
            } else {
                // Distance to an ellipse, by the gradient of its equation.
                let (a, b) = (hw.max(0.5), hh.max(0.5));
                let k0 = (dx / a).hypot(dy / b);
                let k1 = (dx / (a * a)).hypot(dy / (b * b));
                if k1 == 0.0 { -a.min(b) } else { k0 * (k0 - 1.0) / k1 }
            };
            if filled { 0.5 - d } else { half + 0.5 - d.abs() }
        });
    }

    /// From colour `c` at `p` to `e` at `q`, over the selection.
    pub fn gradient(&mut self, p: (f32, f32), q: (f32, f32), c: Rgba, e: Rgba) {
        let Some(base) = self.base.clone() else { return };
        let a = self.bounds();
        let (dx, dy) = (q.0 - p.0, q.1 - p.1);
        let len2 = (dx * dx + dy * dy).max(0.01);
        let w = self.w;
        let px = Arc::make_mut(&mut self.layers[self.active].px);
        for y in a[1]..a[3] {
            for x in a[0]..a[2] {
                let t = (((x as f32 + 0.5 - p.0) * dx + (y as f32 + 0.5 - p.1) * dy) / len2).clamp(0.0, 1.0);
                let m: Rgba = std::array::from_fn(|i| (c[i] as f32 + (e[i] as f32 - c[i] as f32) * t + 0.5) as u8);
                let i = (y * w + x) as usize;
                let o = i * 4;
                px[o..o + 4].copy_from_slice(&base[o..o + 4]);
                over(m, m[3] as u32 * self.chosen.as_ref().map_or(255, |c| c[i] as u32) / 255, &mut px[o..o + 4]);
                if self.locked {
                    px[o + 3] = base[o + 3];
                }
            }
        }
        self.touched = a;
        self.flatten(a);
    }

    /// The bucket: the patch of like colour at (x, y).
    pub fn fill(&mut self, x: i32, y: i32, tolerance: u8, everywhere: bool, c: Rgba) {
        let b = self.bounds();
        if x < b[0] || y < b[1] || x >= b[2] || y >= b[3] {
            return;
        }
        self.begin();
        let area = self.flood(x, y, tolerance, everywhere);
        self.lay(area, Ink::Paint(c));
        self.finish();
    }

    /// Mark the pixels like the one at (x, y): those it reaches, or all.
    fn flood(&mut self, x: i32, y: i32, tolerance: u8, everywhere: bool) -> Area {
        let b = self.bounds();
        let w = self.w;
        let px = self.layers[self.active].px.clone();
        let at = |x: i32, y: i32| {
            let o = ((y * w + x) * 4) as usize;
            [px[o], px[o + 1], px[o + 2], px[o + 3]]
        };
        let want = at(x, y);
        let like = |x: i32, y: i32| {
            let p = at(x, y);
            // Clear pixels are alike whatever colour they hide.
            (p[3] == 0 && want[3] == 0) || (0..4).all(|i| p[i].abs_diff(want[i]) <= tolerance)
        };
        if everywhere {
            for y in b[1]..b[3] {
                for x in b[0]..b[2] {
                    if like(x, y) {
                        self.mask[(y * w + x) as usize] = 255;
                    }
                }
            }
            return b;
        }
        let mut area = [x, y, x + 1, y + 1];
        let mut stack = vec![(x, y)];
        while let Some((sx, y)) = stack.pop() {
            if self.mask[(y * w + sx) as usize] != 0 || !like(sx, y) {
                continue;
            }
            let mut l = sx;
            while l > b[0] && self.mask[(y * w + l - 1) as usize] == 0 && like(l - 1, y) {
                l -= 1;
            }
            let mut r = l;
            let (mut up, mut down) = (false, false);
            while r < b[2] && self.mask[(y * w + r) as usize] == 0 && like(r, y) {
                self.mask[(y * w + r) as usize] = 255;
                for (ny, on) in [(y - 1, &mut up), (y + 1, &mut down)] {
                    let open = ny >= b[1] && ny < b[3] && self.mask[(ny * w + r) as usize] == 0 && like(r, ny);
                    if open && !*on {
                        stack.push((r, ny));
                    }
                    *on = open;
                }
                r += 1;
            }
            area = join(area, [l, y, r, y + 1]);
        }
        area
    }

    pub fn pick(&self, x: i32, y: i32) -> Option<Rgba> {
        if x < 0 || y < 0 || x >= self.w || y >= self.h {
            return None;
        }
        let o = ((y * self.w + x) * 4) as usize;
        let p = &self.flat.rgba[o..o + 4];
        (p[3] > 0).then(|| [p[0], p[1], p[2], 255])
    }

    // ---- pieces

    /// The selected part of the active layer (or all of it).
    pub fn copy(&self) -> Image {
        let a = self.bounds();
        let mut rgba = self.copy_area(self.active, a);
        if let Some(m) = &self.chosen {
            for (p, m) in rgba.chunks_exact_mut(4).zip(shape_in(m, self.w, a)) {
                p[3] = (p[3] as u32 * m as u32 / 255) as u8;
            }
        }
        Image { width: (a[2] - a[0]) as u32, height: (a[3] - a[1]) as u32, rgba }
    }

    /// Put `img` over the active layer, its corner at (x, y), in one step.
    pub fn stamp_image(&mut self, img: &Image, x: i32, y: i32) {
        let single = self.base.is_none();
        if single {
            self.begin();
        }
        let a = meet([x, y, x + img.width as i32, y + img.height as i32], self.full());
        if !is_empty(a) {
            let w = self.w;
            let px = Arc::make_mut(&mut self.layers[self.active].px);
            for yy in a[1]..a[3] {
                for xx in a[0]..a[2] {
                    let s = (((yy - y) * img.width as i32 + xx - x) * 4) as usize;
                    let o = ((yy * w + xx) * 4) as usize;
                    let c = &img.rgba[s..s + 4];
                    over([c[0], c[1], c[2], 0], c[3] as u32, &mut px[o..o + 4]);
                }
            }
            self.touched = join(self.touched, a);
            self.flatten(a);
        }
        if single {
            self.finish();
        }
    }

    /// Clear the selection (or the layer), within a change under way or as
    /// its own step.
    pub fn clear(&mut self) {
        let single = self.base.is_none();
        if single {
            self.begin();
        }
        let a = self.bounds();
        let rest = match &self.chosen {
            None => vec![0; ((a[2] - a[0]) * (a[3] - a[1]) * 4) as usize],
            Some(m) => {
                let mut px = self.copy_area(self.active, a);
                for (p, m) in px.chunks_exact_mut(4).zip(shape_in(m, self.w, a)) {
                    p[3] = (p[3] as u32 * (255 - m as u32) / 255) as u8;
                }
                px
            }
        };
        self.put(self.active, a, &rest);
        self.touched = join(self.touched, a);
        self.flatten(a);
        if single {
            self.finish();
        }
    }

    pub fn fill_all(&mut self, c: Rgba) {
        self.begin();
        self.stamp(self.bounds(), Ink::Paint(c), |_, _| 1.0);
        self.finish();
    }

    /// The box around what the active layer holds.
    pub fn content(&self) -> Area {
        let mut a = [i32::MAX, i32::MAX, 0, 0];
        for (y, row) in self.layer().px.chunks_exact(self.w as usize * 4).enumerate() {
            let full = |p: &[u8]| p[3] > 0;
            if let Some(l) = row.chunks_exact(4).position(full) {
                let r = row.chunks_exact(4).rposition(full).unwrap_or(l);
                a = [a[0].min(l as i32), a[1].min(y as i32), a[2].max(r as i32 + 1), y as i32 + 1];
            }
        }
        if a[0] == i32::MAX { [0; 4] } else { a }
    }

    /// `img` stretched to w × h and turned by `angle` around (cx, cy).
    #[allow(clippy::too_many_arguments)]
    pub fn stamp_turned(&mut self, img: &Image, cx: f32, cy: f32, w: f32, h: f32, angle: f32, sharp: bool) {
        let (iw, ih) = (img.width as i32, img.height as i32);
        if angle == 0.0 && w == iw as f32 && h == ih as f32 {
            return self.stamp_image(img, (cx - w * 0.5).round() as i32, (cy - h * 0.5).round() as i32);
        }
        let (s, c) = angle.sin_cos();
        let (rx, ry) = ((w * c).abs() * 0.5 + (h * s).abs() * 0.5, (w * s).abs() * 0.5 + (h * c).abs() * 0.5);
        let a = meet([(cx - rx).floor() as i32, (cy - ry).floor() as i32, (cx + rx).ceil() as i32, (cy + ry).ceil() as i32], self.full());
        if is_empty(a) || self.base.is_none() {
            return;
        }
        let (kx, ky) = (iw as f32 / w, ih as f32 / h);
        let dw = self.w;
        let px = Arc::make_mut(&mut self.layers[self.active].px);
        for y in a[1]..a[3] {
            for x in a[0]..a[2] {
                let (dx, dy) = (x as f32 + 0.5 - cx, y as f32 + 0.5 - cy);
                let (u, v) = (dx * c + dy * s + w * 0.5, dy * c - dx * s + h * 0.5);
                let edge = u.min(v).min(w - u).min(h - v);
                if edge <= if sharp { 0.0 } else { -0.5 } {
                    continue;
                }
                let p = if sharp {
                    let o = ((((v * ky) as i32).min(ih - 1) * iw + ((u * kx) as i32).min(iw - 1)) * 4) as usize;
                    [img.rgba[o], img.rgba[o + 1], img.rgba[o + 2], img.rgba[o + 3]]
                } else {
                    sample(&img.rgba, iw, ih, u * kx - kx * 0.5, v * ky - ky * 0.5, kx, ky)
                };
                let k = if sharp || (angle == 0.0 && edge > 0.0) { 1.0 } else { (edge + 0.5).min(1.0) };
                let o = ((y * dw + x) * 4) as usize;
                over(p, (p[3] as f32 * k) as u32, &mut px[o..o + 4]);
            }
        }
        self.touched = join(self.touched, a);
        self.flatten(a);
    }

    /// The colours used most, at most `n`, light ones last in every hue.
    pub fn palette(&self, n: usize) -> Vec<Rgba> {
        let skip = (self.flat.rgba.len() / 4 / 200_000 + 1) * 4;
        let mut count: std::collections::HashMap<[u8; 3], usize> = Default::default();
        for p in self.flat.rgba.chunks_exact(4).step_by(skip / 4).filter(|p| p[3] > 128) {
            *count.entry([p[0], p[1], p[2]]).or_default() += 1;
        }
        if count.len() > 256 {
            // A photograph: like colours together.
            let mut near: std::collections::HashMap<[u8; 3], ([usize; 3], usize)> = Default::default();
            for (c, k) in count.drain() {
                let e = near.entry(c.map(|v| v >> 5)).or_default();
                (0..3).for_each(|i| e.0[i] += c[i] as usize * k);
                e.1 += k;
            }
            count = near.into_values().map(|(c, k)| (c.map(|v| (v / k) as u8), k)).collect();
        }
        let mut list: Vec<([u8; 3], usize)> = count.into_iter().collect();
        list.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        list.truncate(n);
        let key = |c: &[u8; 3]| {
            let (hi, lo) = (*c.iter().max().unwrap() as i32, *c.iter().min().unwrap() as i32);
            let d = hi - lo;
            let [r, g, b] = c.map(|v| v as i32);
            let hue = if d < 24 { -1 } else if hi == r { (((g - b) * 60 / d) + 360) % 360 } else if hi == g { (b - r) * 60 / d + 120 } else { (r - g) * 60 / d + 240 };
            (if hue < 0 { -1 } else { (hue + 15) % 360 / 30 }, r * 2 + g * 5 + b)
        };
        list.sort_by_key(|c| key(&c.0));
        list.into_iter().map(|(c, _)| [c[0], c[1], c[2], 255]).collect()
    }

    // ---- layers

    fn blank(&self) -> Arc<Vec<u8>> {
        Arc::new(vec![0; (self.w * self.h * 4) as usize])
    }
    fn next_name(&self) -> String {
        let n = self.layers.iter().filter_map(|l| l.name.parse::<u32>().ok()).max().unwrap_or(0);
        (n + 1).to_string()
    }
    pub fn add_layer(&mut self) {
        self.remember();
        let l = Layer { name: self.next_name(), visible: true, opacity: 1.0, blend: Blend::Normal, px: self.blank() };
        self.active += 1;
        self.layers.insert(self.active, l);
    }
    /// A new layer with `img` in the middle.
    pub fn add_image(&mut self, img: &Image) {
        let (x, y) = ((self.w - img.width as i32) / 2, (self.h - img.height as i32) / 2);
        self.add_image_at(img, x, y, None);
    }
    pub fn add_image_at(&mut self, img: &Image, x: i32, y: i32, name: Option<&str>) {
        self.finish();
        self.add_layer();
        if let Some(n) = name {
            self.layers[self.active].name = n.chars().take(40).collect();
        }
        let keep = self.undo.len();
        self.select(None, None);
        self.stamp_image(img, x, y);
        // One step, not two.
        self.undo.truncate(keep);
    }
    pub fn copy_layer(&mut self) {
        self.remember();
        let mut l = self.layers[self.active].clone();
        l.name = self.next_name();
        self.active += 1;
        self.layers.insert(self.active, l);
        self.refresh();
    }
    pub fn remove_layer(&mut self) {
        if self.layers.len() > 1 {
            self.remember();
            self.layers.remove(self.active);
            self.active = self.active.saturating_sub(1);
            self.refresh();
        }
    }
    pub fn move_layer(&mut self, up: bool) {
        let to = if up { self.active + 1 } else { self.active.wrapping_sub(1) };
        if to < self.layers.len() {
            self.remember();
            self.layers.swap(self.active, to);
            self.active = to;
            self.refresh();
        }
    }
    pub fn merge_down(&mut self) {
        if self.active == 0 {
            return;
        }
        self.remember();
        let top = self.layers.remove(self.active);
        self.active -= 1;
        let l = &mut self.layers[self.active];
        let (kt, kb) = if top.visible { ((top.opacity * 255.0) as u32, l.opacity) } else { (0, l.opacity) };
        for (d, s) in Arc::make_mut(&mut l.px).chunks_exact_mut(4).zip(top.px.chunks_exact(4)) {
            d[3] = (d[3] as f32 * kb + 0.5) as u8;
            let c = if top.blend == Blend::Normal { [s[0], s[1], s[2], 0] } else { top.blend.mixed(s, d) };
            over(c, s[3] as u32 * kt / 255, d);
        }
        l.opacity = 1.0;
        self.refresh();
    }
    pub fn flatten_all(&mut self) {
        if self.layers.len() > 1 {
            self.remember();
            self.layers = vec![Layer { name: "1".into(), visible: true, opacity: 1.0, blend: Blend::Normal, px: Arc::new(self.flat.rgba.clone()) }];
            self.active = 0;
            self.refresh();
        }
    }

    // ---- the whole picture

    fn each(&mut self, w: i32, h: i32, f: impl Fn(&[u8]) -> Vec<u8>) {
        self.finish();
        self.remember();
        for l in &mut self.layers {
            l.px = Arc::new(f(&l.px));
        }
        self.select(None, None);
        (self.w, self.h) = (w, h);
        self.refresh();
    }

    /// Scale to w × h; `sharp` keeps pixels square.
    pub fn resize(&mut self, w: i32, h: i32, sharp: bool) {
        if !sane(w, h) {
            return;
        }
        let (ow, oh) = (self.w, self.h);
        self.each(w, h, |px| {
            let mut out = vec![0; (w * h * 4) as usize];
            let (kx, ky) = (ow as f32 / w as f32, oh as f32 / h as f32);
            for y in 0..h {
                for x in 0..w {
                    let o = ((y * w + x) * 4) as usize;
                    let c = if sharp {
                        let i = (((y as f32 + 0.5) * ky) as i32 * ow + ((x as f32 + 0.5) * kx) as i32) as usize * 4;
                        [px[i], px[i + 1], px[i + 2], px[i + 3]]
                    } else {
                        sample(px, ow, oh, x as f32 * kx, y as f32 * ky, kx, ky)
                    };
                    out[o..o + 4].copy_from_slice(&c);
                }
            }
            out
        });
    }

    /// Another canvas without scaling: `area` of the old one, which may
    /// reach outside it.
    pub fn crop(&mut self, area: Area) {
        let (w, h) = (area[2] - area[0], area[3] - area[1]);
        if !sane(w, h) {
            return;
        }
        let (ow, full) = (self.w, self.full());
        self.each(w, h, |px| {
            let mut out = vec![0; (w * h * 4) as usize];
            let a = meet(area, full);
            let n = ((a[2] - a[0]) * 4) as usize;
            for y in a[1]..a[3] {
                let o = (((y - area[1]) * w + a[0] - area[0]) * 4) as usize;
                let i = ((y * ow + a[0]) * 4) as usize;
                out[o..o + n].copy_from_slice(&px[i..i + n]);
            }
            out
        });
    }

    fn remap(&mut self, w: i32, h: i32, from: impl Fn(i32, i32) -> (i32, i32)) {
        let ow = self.w;
        self.each(w, h, |px| {
            let mut out = Vec::with_capacity(px.len());
            for y in 0..h {
                for x in 0..w {
                    let (sx, sy) = from(x, y);
                    let i = ((sy * ow + sx) * 4) as usize;
                    out.extend_from_slice(&px[i..i + 4]);
                }
            }
            out
        });
    }
    /// Clockwise quarter turns.
    pub fn rotate(&mut self, quarters: u8) {
        let (w, h) = (self.w, self.h);
        match quarters {
            1 => self.remap(h, w, |x, y| (y, h - 1 - x)),
            2 => self.remap(w, h, |x, y| (w - 1 - x, h - 1 - y)),
            _ => self.remap(h, w, |x, y| (w - 1 - y, x)),
        }
    }
    pub fn flip(&mut self, vertical: bool) {
        let (w, h) = (self.w, self.h);
        self.remap(w, h, |x, y| if vertical { (x, h - 1 - y) } else { (w - 1 - x, y) });
    }

    /// Change the active layer (inside the selection).
    #[cfg(test)]
    pub fn effect(&mut self, e: Effect) {
        self.begin();
        self.try_effect(e);
        self.finish();
    }
    /// Show the effect within a change under way; another try starts from
    /// the picture as it was.
    pub fn try_effect(&mut self, e: Effect) {
        let Some(base) = self.base.clone() else { return };
        let a = self.bounds();
        let (w, h) = (a[2] - a[0], a[3] - a[1]);
        let mut px = cut(&base, self.w, a);
        apply(&mut px, w, h, e);
        if let Some(m) = &self.chosen {
            let old = cut(&base, self.w, a);
            for ((p, o), m) in px.chunks_exact_mut(4).zip(old.chunks_exact(4)).zip(shape_in(m, self.w, a)) {
                if m < 128 {
                    p.copy_from_slice(o);
                }
            }
        }
        self.put(self.active, a, &px);
        self.touched = a;
        self.flatten(a);
    }

    // ---- files

    pub fn png(&self) -> Vec<u8> {
        encode_png(self.w as u32, self.h as u32, &self.flat.rgba)
    }

    /// OpenRaster: a zip with a PNG per layer.
    pub fn ora(&self) -> Vec<u8> {
        let mut z = Zip::default();
        z.add("mimetype", b"image/openraster");
        let mut stack = String::new();
        for (i, l) in self.layers.iter().enumerate().rev() {
            let name: String = l.name.chars().map(|c| if matches!(c, '<' | '>' | '&' | '"') { ' ' } else { c }).collect();
            stack += &format!("<layer name=\"{name}\" src=\"data/{i}.png\" opacity=\"{:.3}\" visibility=\"{}\" x=\"0\" y=\"0\" composite-op=\"{}\"{}/>", l.opacity, if l.visible { "visible" } else { "hidden" }, BLENDS[l.blend as usize].2, if i == self.active { " selected=\"true\"" } else { "" });
            z.add(&format!("data/{i}.png"), &encode_png(self.w as u32, self.h as u32, &l.px));
        }
        let xml = format!("<?xml version='1.0' encoding='UTF-8'?><image version=\"0.0.3\" w=\"{}\" h=\"{}\"><stack>{stack}</stack></image>", self.w, self.h);
        z.add("stack.xml", xml.as_bytes());
        let png = self.png();
        z.add("mergedimage.png", &png);
        z.add("Thumbnails/thumbnail.png", &png);
        z.end()
    }

    pub fn open_ora(bytes: &[u8]) -> Option<Doc> {
        let xml = String::from_utf8(unzip(bytes, "stack.xml")?).ok()?;
        let tag = |t: &str, k: &str| -> Option<String> {
            let i = t.find(&format!(" {k}=\"")).map(|i| i + k.len() + 3).or_else(|| t.find(&format!(" {k}='")).map(|i| i + k.len() + 3))?;
            t[i..].split(['"', '\'']).next().map(str::to_string)
        };
        let head = xml.split("<image").nth(1)?;
        let (w, h) = (tag(head, "w")?.parse().ok()?, tag(head, "h")?.parse().ok()?);
        if !sane(w, h) {
            return None;
        }
        let mut layers = Vec::new();
        let mut active = 0;
        for t in xml.split("<layer").skip(1).take(256) {
            let t = t.split('>').next()?;
            let img = decode_png_limit(&unzip(bytes, &tag(t, "src")?)?, MAX_PIXELS, (MAX_PIXELS * 4 + (1 << 20)) as usize)?;
            let at = |k| tag(t, k).and_then(|v| v.parse::<i32>().ok()).unwrap_or(0).clamp(-1 << 20, 1 << 20);
            let mut one = Doc::new(w, h, None);
            one.stamp_image(&img, at("x"), at("y"));
            if tag(t, "selected").is_some_and(|v| v == "true") {
                active = layers.len();
            }
            layers.push(Layer {
                name: tag(t, "name").unwrap_or_default(),
                visible: tag(t, "visibility").as_deref() != Some("hidden"),
                opacity: tag(t, "opacity").and_then(|v| v.parse().ok()).unwrap_or(1.0f32).clamp(0.0, 1.0),
                blend: tag(t, "composite-op").and_then(|v| BLENDS.iter().find(|b| b.2 == v)).map_or(Blend::Normal, |b| b.0),
                px: one.layers.remove(0).px,
            });
        }
        if layers.is_empty() {
            return None;
        }
        // The file lists the top layer first.
        active = layers.len() - 1 - active;
        layers.reverse();
        Some(Doc::from_state(State { w, h, layers, active }))
    }

    pub fn open(path: &Path) -> Option<Doc> {
        if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("ora")) {
            return Doc::open_ora(&std::fs::read(path).ok()?);
        }
        let img = leafy_render::png::load_image(path)?;
        let name = path.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        sane(img.width as i32, img.height as i32).then(|| Doc::from_image(img, &name))
    }
}

pub fn sane(w: i32, h: i32) -> bool {
    w > 0 && h > 0 && w <= 32768 && h <= 32768 && w as u64 * h as u64 <= MAX_PIXELS
}

/// The bytes of a mask inside `a`.
fn shape_in(m: &[u8], w: i32, a: Area) -> impl Iterator<Item = u8> + '_ {
    (a[1]..a[3]).flat_map(move |y| m[(y * w + a[0]) as usize..(y * w + a[2]) as usize].iter().copied())
}

fn cut(px: &[u8], w: i32, a: Area) -> Vec<u8> {
    let mut out = Vec::with_capacity(((a[2] - a[0]).max(0) * (a[3] - a[1]).max(0) * 4) as usize);
    for y in a[1]..a[3] {
        out.extend_from_slice(&px[((y * w + a[0]) * 4) as usize..((y * w + a[2]) * 4) as usize]);
    }
    out
}

/// The mean colour of the box (x, y, kx, ky); boxes under one pixel are
/// interpolated.
pub fn sample(px: &[u8], w: i32, h: i32, x: f32, y: f32, kx: f32, ky: f32) -> Rgba {
    let (gx, gy) = (kx.max(1.0), ky.max(1.0));
    let (x0, y0) = (x + (kx - gx) * 0.5, y + (ky - gy) * 0.5);
    let (x1, y1) = (x0 + gx, y0 + gy);
    let (mut c, mut a, mut n) = ([0f32; 3], 0f32, 0f32);
    for yy in y0.floor() as i32..y1.ceil() as i32 {
        let wy = (y1.min(yy as f32 + 1.0) - y0.max(yy as f32)).max(0.0);
        for xx in x0.floor() as i32..x1.ceil() as i32 {
            let k = wy * (x1.min(xx as f32 + 1.0) - x0.max(xx as f32)).max(0.0);
            let o = ((yy.clamp(0, h - 1) * w + xx.clamp(0, w - 1)) * 4) as usize;
            let ka = k * px[o + 3] as f32;
            for i in 0..3 {
                c[i] += px[o + i] as f32 * ka;
            }
            a += ka;
            n += k;
        }
    }
    if a <= 0.0 {
        return [0; 4];
    }
    [(c[0] / a + 0.5) as u8, (c[1] / a + 0.5) as u8, (c[2] / a + 0.5) as u8, (a / n + 0.5) as u8]
}

#[derive(Clone, Copy)]
pub enum Ink {
    Paint(Rgba),
    /// How much goes, 0..255.
    Erase(u8),
    /// What lies that far away, 0..255.
    Clone(i32, i32, u8),
    /// The first colour becomes the second; how unlike it may be.
    Recolour(Rgba, Rgba, u8),
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Shape {
    Line,
    Rect,
    Ellipse,
    /// One of [`FORMS`].
    Form(u8),
}

/// Shapes in a 1 × 1 box: corners as "x y" in hundredths; "~" makes them
/// smooth.
pub const FORMS: [(&str, &str); 7] = [
    ("Triangle", "50 0 100 100 0 100"),
    ("Diamond", "50 0 100 50 50 100 0 50"),
    ("Hexagon", "25 0 75 0 100 50 75 100 25 100 0 50"),
    ("Star", "50 0 62 35 100 36 70 59 81 95 50 74 19 95 30 59 0 36 38 35"),
    ("Arrow", "0 30 55 30 55 0 100 50 55 100 55 70 0 70"),
    ("Heart", "~50 24 62 4 86 2 100 24 92 52 50 100 8 52 0 24 14 2 38 4"),
    ("Speech", "8 0 92 0 100 10 100 68 92 78 45 78 20 100 24 78 8 78 0 68 0 10"),
];

fn outline(form: &str) -> Vec<(f32, f32)> {
    let n: Vec<f32> = form.trim_start_matches('~').split(' ').filter_map(|v| v.parse().ok()).collect();
    let p: Vec<(f32, f32)> = n.chunks_exact(2).map(|c| (c[0] / 100.0, c[1] / 100.0)).collect();
    if !form.starts_with('~') {
        return p;
    }
    // Catmull-Rom through the corners; the top and the bottom one stay sharp.
    let at = |i: usize| p[i % p.len()];
    let mut out = Vec::new();
    for i in 0..p.len() {
        let (a, b, c, d) = (at(i + p.len() - 1), at(i), at(i + 1), at(i + 2));
        for s in 0..6 {
            let t = s as f32 / 6.0;
            let f = |a: f32, b: f32, c: f32, d: f32| 0.5 * (2.0 * b + (c - a) * t + (2.0 * a - 5.0 * b + 4.0 * c - d) * t * t + (3.0 * b - a - 3.0 * c + d) * t * t * t);
            out.push((f(a.0, b.0, c.0, d.0).clamp(0.0, 1.0), f(a.1, b.1, c.1, d.1).clamp(0.0, 1.0)));
        }
    }
    out
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Effect {
    /// Added, −1..1.
    Brightness(f32),
    /// Factors around the middle and around grey.
    Contrast(f32),
    Saturation(f32),
    /// Degrees.
    Hue(f32),
    Grey,
    Sepia,
    Invert,
    AutoLevels,
    Blur(i32),
    Sharpen,
    Edges,
    Pixelate(i32),
    /// How strong, and whether every channel goes its own way.
    Noise(i32, bool),
    Vignette(f32),
    /// Shades a channel has.
    Posterize(i32),
    /// Black and white, from this lightness.
    Threshold(i32),
    /// Warmer or colder, −1..1.
    Warmth(f32),
    /// Middle tones, a power.
    Gamma(f32),
    Emboss(f32),
    /// Smeared sideways, pixels.
    Motion(i32),
    /// The light parts shine.
    Glow(f32),
    /// A line around what is on the layer.
    Outline(i32, Rgba),
    /// A soft shadow that many pixels away.
    Shadow(i32),
    /// Only so many colours, the best ones.
    Colours(i32),
}

fn apply(px: &mut Vec<u8>, w: i32, h: i32, e: Effect) {
    let each = |px: &mut Vec<u8>, f: &dyn Fn([f32; 3]) -> [f32; 3]| {
        for p in px.chunks_exact_mut(4) {
            let c = f([p[0] as f32, p[1] as f32, p[2] as f32]);
            for i in 0..3 {
                p[i] = (c[i] + 0.5).clamp(0.0, 255.0) as u8;
            }
        }
    };
    let luma = |c: [f32; 3]| 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
    match e {
        Effect::Brightness(k) => each(px, &|c| c.map(|v| v + k * 255.0)),
        Effect::Contrast(k) => each(px, &|c| c.map(|v| (v - 127.5) * k + 127.5)),
        Effect::Saturation(k) => each(px, &|c| {
            let l = luma(c);
            c.map(|v| l + (v - l) * k)
        }),
        Effect::Hue(d) => {
            let (s, k) = d.to_radians().sin_cos();
            let (a, b) = ((1.0 - k) / 3.0, s / 3f32.sqrt());
            each(px, &|c| std::array::from_fn(|i| c[i] * (k + a) + c[(i + 1) % 3] * (a - b) + c[(i + 2) % 3] * (a + b)));
        }
        Effect::Grey => each(px, &|c| [luma(c); 3]),
        Effect::Sepia => each(px, &|c| [0.393 * c[0] + 0.769 * c[1] + 0.189 * c[2], 0.349 * c[0] + 0.686 * c[1] + 0.168 * c[2], 0.272 * c[0] + 0.534 * c[1] + 0.131 * c[2]]),
        Effect::Invert => each(px, &|c| c.map(|v| 255.0 - v)),
        Effect::AutoLevels => {
            let mut lo = [255u8; 3];
            let mut hi = [0u8; 3];
            for p in px.chunks_exact(4).filter(|p| p[3] > 0) {
                for i in 0..3 {
                    lo[i] = lo[i].min(p[i]);
                    hi[i] = hi[i].max(p[i]);
                }
            }
            each(px, &|c| std::array::from_fn(|i| if hi[i] > lo[i] { (c[i] - lo[i] as f32) * 255.0 / (hi[i] - lo[i]) as f32 } else { c[i] }));
        }
        Effect::Blur(r) => blur(px, w, h, r),
        Effect::Sharpen => {
            let mut soft = px.clone();
            blur(&mut soft, w, h, 1);
            for (p, s) in px.chunks_exact_mut(4).zip(soft.chunks_exact(4)) {
                for i in 0..3 {
                    p[i] = (p[i] as i32 * 2 - s[i] as i32).clamp(0, 255) as u8;
                }
            }
        }
        Effect::Edges => {
            let l: Vec<f32> = px.chunks_exact(4).map(|p| luma([p[0] as f32, p[1] as f32, p[2] as f32])).collect();
            let at = |x: i32, y: i32| l[(y.clamp(0, h - 1) * w + x.clamp(0, w - 1)) as usize];
            for y in 0..h {
                for x in 0..w {
                    let gx = at(x + 1, y - 1) + 2.0 * at(x + 1, y) + at(x + 1, y + 1) - at(x - 1, y - 1) - 2.0 * at(x - 1, y) - at(x - 1, y + 1);
                    let gy = at(x - 1, y + 1) + 2.0 * at(x, y + 1) + at(x + 1, y + 1) - at(x - 1, y - 1) - 2.0 * at(x, y - 1) - at(x + 1, y - 1);
                    let o = ((y * w + x) * 4) as usize;
                    px[o..o + 3].fill(gx.hypot(gy).min(255.0) as u8);
                }
            }
        }
        Effect::Pixelate(n) => {
            for by in (0..h).step_by(n as usize) {
                for bx in (0..w).step_by(n as usize) {
                    let (ex, ey) = ((bx + n).min(w), (by + n).min(h));
                    let c = sample(px, w, h, bx as f32, by as f32, (ex - bx) as f32, (ey - by) as f32);
                    for y in by..ey {
                        for x in bx..ex {
                            let o = ((y * w + x) * 4) as usize;
                            px[o..o + 4].copy_from_slice(&c);
                        }
                    }
                }
            }
        }
        Effect::Noise(k, colour) => {
            let mut s = 0x9e37_79b9u32;
            let mut roll = || {
                s ^= s << 13;
                s ^= s >> 17;
                s ^= s << 5;
                ((s >> 24) as i32 - 128) * k / 128
            };
            for p in px.chunks_exact_mut(4) {
                let mut n = roll();
                for v in &mut p[..3] {
                    *v = (*v as i32 + n).clamp(0, 255) as u8;
                    if colour {
                        n = roll();
                    }
                }
            }
        }
        Effect::Posterize(n) => {
            let n = (n - 1).max(1) as f32;
            each(px, &|c| c.map(|v| (v / 255.0 * n).round() * 255.0 / n));
        }
        Effect::Threshold(k) => each(px, &|c| [if luma(c) >= k as f32 { 255.0 } else { 0.0 }; 3]),
        Effect::Warmth(k) => each(px, &|c| [c[0] * (1.0 + 0.3 * k), c[1] * (1.0 + 0.05 * k), c[2] * (1.0 - 0.3 * k)]),
        Effect::Gamma(k) => each(px, &|c| c.map(|v| (v / 255.0).powf(1.0 / k) * 255.0)),
        Effect::Emboss(k) => {
            let l: Vec<f32> = px.chunks_exact(4).map(|p| luma([p[0] as f32, p[1] as f32, p[2] as f32])).collect();
            let at = |x: i32, y: i32| l[(y.clamp(0, h - 1) * w + x.clamp(0, w - 1)) as usize];
            for y in 0..h {
                for x in 0..w {
                    let d = (at(x + 1, y + 1) - at(x - 1, y - 1)) * k;
                    let o = ((y * w + x) * 4) as usize;
                    (0..3).for_each(|i| px[o + i] = (px[o + i] as f32 + d).clamp(0.0, 255.0) as u8);
                }
            }
        }
        Effect::Motion(r) => {
            let old = px.clone();
            for y in 0..h {
                for x in 0..w {
                    let c = sample(&old, w, h, (x - r) as f32, y as f32, (2 * r + 1) as f32, 1.0);
                    let o = ((y * w + x) * 4) as usize;
                    px[o..o + 4].copy_from_slice(&c);
                }
            }
        }
        Effect::Glow(k) => {
            let mut soft = px.clone();
            blur(&mut soft, w, h, (w.max(h) / 100).max(2));
            for (p, s) in px.chunks_exact_mut(4).zip(soft.chunks_exact(4)) {
                (0..3).for_each(|i| p[i] = 255 - ((255 - p[i] as u32) as f32 * (1.0 - s[i] as f32 / 255.0 * k)) as u8);
            }
        }
        Effect::Outline(r, c) => {
            let old = px.clone();
            let full = |x: i32, y: i32| x >= 0 && y >= 0 && x < w && y < h && old[((y * w + x) * 4 + 3) as usize] > 127;
            for y in 0..h {
                for x in 0..w {
                    let near = |dx: i32, dy: i32| dx * dx + dy * dy <= r * r && full(x + dx, y + dy);
                    if !full(x, y) && (-r..=r).any(|dy| (-r..=r).any(|dx| near(dx, dy))) {
                        let o = ((y * w + x) * 4) as usize;
                        let top: Rgba = [old[o], old[o + 1], old[o + 2], old[o + 3]];
                        px[o..o + 4].copy_from_slice(&c);
                        over(top, top[3] as u32, &mut px[o..o + 4]);
                    }
                }
            }
        }
        Effect::Shadow(d) => {
            let mut soft = vec![0u8; px.len()];
            for y in d..h {
                for x in d..w {
                    soft[((y * w + x) * 4 + 3) as usize] = px[(((y - d) * w + x - d) * 4 + 3) as usize];
                }
            }
            blur(&mut soft, w, h, (d / 2).max(1));
            for (p, s) in px.chunks_exact_mut(4).zip(soft.chunks_exact(4)) {
                let top: Rgba = [p[0], p[1], p[2], p[3]];
                p.copy_from_slice(&[0, 0, 0, (s[3] as u32 * 150 / 255) as u8]);
                over(top, top[3] as u32, p);
            }
        }
        Effect::Colours(n) => fewer(px, n as usize),
        Effect::Vignette(strong) => {
            let (cx, cy) = (w as f32 * 0.5, h as f32 * 0.5);
            for (i, p) in px.chunks_exact_mut(4).enumerate() {
                let (x, y) = ((i as i32 % w) as f32 + 0.5, (i as i32 / w) as f32 + 0.5);
                let d = ((x - cx) / cx).hypot((y - cy) / cy) / 2f32.sqrt();
                let k = 1.0 - strong * ((d - 0.35) / 0.65).clamp(0.0, 1.0).powi(2);
                for v in &mut p[..3] {
                    *v = (*v as f32 * k) as u8;
                }
            }
        }
    }
}

/// Median cut, then a few rounds of moving every colour to its middle.
fn fewer(px: &mut [u8], n: usize) {
    let mut count: std::collections::HashMap<[u8; 3], usize> = Default::default();
    for p in px.chunks_exact(4).filter(|p| p[3] > 0) {
        *count.entry([p[0], p[1], p[2]]).or_default() += 1;
    }
    let mut boxes = vec![count.iter().map(|(c, k)| (*c, *k)).collect::<Vec<_>>()];
    let spread = |b: &[([u8; 3], usize)]| -> (u8, usize) {
        (0..3).map(|i| (b.iter().map(|c| c.0[i]).max().unwrap_or(0) - b.iter().map(|c| c.0[i]).min().unwrap_or(0), i)).max().unwrap_or((0, 0))
    };
    while boxes.len() < n {
        let Some((at, axis)) = boxes.iter().enumerate().map(|(i, b)| (spread(b), i)).filter(|s| s.0 .0 > 0).max().map(|((_, axis), i)| (i, axis)) else { break };
        let mut b = boxes.swap_remove(at);
        b.sort_by_key(|c| (c.0[axis], c.0));
        let half = b.iter().map(|c| c.1).sum::<usize>() / 2;
        let mut sum = 0;
        let cut = b.iter().position(|c| { sum += c.1; sum > half }).unwrap_or(0).clamp(1, b.len() - 1);
        let rest = b.split_off(cut);
        boxes.extend([b, rest]);
    }
    let mean = |b: &[([u8; 3], usize)]| {
        let k = b.iter().map(|c| c.1).sum::<usize>().max(1);
        std::array::from_fn::<u8, 3, _>(|i| ((b.iter().map(|c| c.0[i] as usize * c.1).sum::<usize>() + k / 2) / k) as u8)
    };
    let mut best: Vec<[u8; 3]> = boxes.iter().filter(|b| !b.is_empty()).map(|b| mean(b)).collect();
    let nearest = |best: &[[u8; 3]], c: &[u8; 3]| (0..best.len()).min_by_key(|i| (0..3).map(|k| (best[*i][k] as i32 - c[k] as i32).pow(2)).sum::<i32>()).unwrap_or(0);
    if best.is_empty() {
        return;
    }
    for _ in 0..if count.len() * best.len() < 400_000 { 4 } else { 0 } {
        let mut groups = vec![Vec::new(); best.len()];
        count.iter().for_each(|(c, k)| groups[nearest(&best, c)].push((*c, *k)));
        best = groups.iter().zip(&best).map(|(g, old)| if g.is_empty() { *old } else { mean(g) }).collect();
    }
    let to: std::collections::HashMap<[u8; 3], [u8; 3]> = count.keys().map(|c| (*c, best[nearest(&best, c)])).collect();
    for p in px.chunks_exact_mut(4).filter(|p| p[3] > 0) {
        let c = to[&[p[0], p[1], p[2]]];
        p[..3].copy_from_slice(&c);
    }
}

/// Three box blurs, close to a Gaussian; edges repeat, clear pixels lend no
/// colour.
fn blur(px: &mut Vec<u8>, w: i32, h: i32, r: i32) {
    let mut f: Vec<[u32; 4]> = px.chunks_exact(4).map(|p| { let a = p[3] as u32; [p[0] as u32 * a, p[1] as u32 * a, p[2] as u32 * a, a * 255] }).collect();
    let n = (2 * r + 1) as u64;
    let mut line = Vec::new();
    for _ in 0..3 {
        for (count, len, step, stride) in [(h, w, 1usize, w as usize), (w, h, w as usize, 1usize)] {
            for i in 0..count as usize {
                let at = |k: i32| i * stride + k.clamp(0, len - 1) as usize * step;
                line.clear();
                line.extend((0..len).map(|k| f[at(k)]));
                let get = |k: i32| line[k.clamp(0, len - 1) as usize];
                let mut sum = [0u64; 4];
                for k in -r..=r {
                    let v = get(k);
                    (0..4).for_each(|c| sum[c] += v[c] as u64);
                }
                for k in 0..len {
                    f[at(k)] = sum.map(|s| ((s + n / 2) / n) as u32);
                    let (add, sub) = (get(k + r + 1), get(k - r));
                    (0..4).for_each(|c| sum[c] = sum[c] + add[c] as u64 - sub[c] as u64);
                }
            }
        }
    }
    for (p, v) in px.chunks_exact_mut(4).zip(&f) {
        // `v[3]` is alpha × 255, the colours are colour × alpha.
        if v[3] > 0 {
            (0..3).for_each(|i| p[i] = ((v[i] as u64 * 255 + v[3] as u64 / 2) / v[3] as u64).min(255) as u8);
        }
        p[3] = ((v[3] + 127) / 255) as u8;
    }
}

// ---- zip, as much as OpenRaster needs

fn crc32(data: &[u8]) -> u32 {
    let mut table = [0u32; 256];
    for (i, t) in table.iter_mut().enumerate() {
        *t = (0..8).fold(i as u32, |c, _| if c & 1 != 0 { 0xedb8_8320 ^ (c >> 1) } else { c >> 1 });
    }
    !data.iter().fold(!0u32, |c, b| table[((c ^ *b as u32) & 255) as usize] ^ (c >> 8))
}

#[derive(Default)]
pub struct Zip {
    out: Vec<u8>,
    index: Vec<u8>,
    n: u16,
}

impl Zip {
    /// Stored as is: the PNGs are compressed already.
    pub fn add(&mut self, name: &str, data: &[u8]) {
        self.put(name, data, data, 0);
    }
    /// Compressed.
    pub fn press(&mut self, name: &str, data: &[u8]) {
        self.put(name, data, &leafy_render::png::deflate(data), 8);
    }
    fn put(&mut self, name: &str, data: &[u8], packed: &[u8], method: u16) {
        let mut head = Vec::new();
        for v in [20u16, 0, method, 0, 0x5b97] {
            head.extend_from_slice(&v.to_le_bytes());
        }
        for v in [crc32(data), packed.len() as u32, data.len() as u32] {
            head.extend_from_slice(&v.to_le_bytes());
        }
        head.extend_from_slice(&(name.len() as u16).to_le_bytes());
        head.extend_from_slice(&[0, 0]);
        let at = self.out.len() as u32;
        self.out.extend_from_slice(b"PK\x03\x04");
        self.out.extend_from_slice(&head);
        self.out.extend_from_slice(name.as_bytes());
        self.out.extend_from_slice(packed);
        self.index.extend_from_slice(b"PK\x01\x02\x14\x00");
        self.index.extend_from_slice(&head);
        self.index.extend_from_slice(&[0; 10]);
        self.index.extend_from_slice(&at.to_le_bytes());
        self.index.extend_from_slice(name.as_bytes());
        self.n += 1;
    }
    pub fn end(mut self) -> Vec<u8> {
        let at = self.out.len() as u32;
        self.out.extend_from_slice(&self.index);
        self.out.extend_from_slice(b"PK\x05\x06\0\0\0\0");
        for _ in 0..2 {
            self.out.extend_from_slice(&self.n.to_le_bytes());
        }
        self.out.extend_from_slice(&(self.index.len() as u32).to_le_bytes());
        self.out.extend_from_slice(&at.to_le_bytes());
        self.out.extend_from_slice(&[0, 0]);
        self.out
    }
}

/// A file inside a zip.
pub struct Entry {
    pub name: String,
    method: usize,
    size: usize,
    at: usize,
}

fn num(z: &[u8], o: usize, n: usize) -> Option<usize> {
    Some(z.get(o..o.checked_add(n)?)?.iter().rev().fold(0, |v, b| v << 8 | *b as usize))
}

pub fn zip_index(z: &[u8]) -> Option<Vec<Entry>> {
    let end = (0..=z.len().checked_sub(22)?).rev().take(66000).find(|&o| z[o..].starts_with(b"PK\x05\x06"))?;
    let mut o = num(z, end + 16, 4)?;
    let mut out = Vec::new();
    for _ in 0..num(z, end + 10, 2)? {
        if !z.get(o..)?.starts_with(b"PK\x01\x02") {
            return None;
        }
        let (n, extra, note) = (num(z, o + 28, 2)?, num(z, o + 30, 2)?, num(z, o + 32, 2)?);
        let name = String::from_utf8_lossy(z.get(o + 46..o + 46 + n)?).into_owned();
        out.push(Entry { name, method: num(z, o + 10, 2)?, size: num(z, o + 20, 4)?, at: num(z, o + 42, 4)? });
        o += 46 + n + extra + note;
    }
    Some(out)
}

pub fn zip_read(z: &[u8], e: &Entry) -> Option<Vec<u8>> {
    let start = e.at + 30 + num(z, e.at + 26, 2)? + num(z, e.at + 28, 2)?;
    let data = z.get(start..start.checked_add(e.size)?)?;
    match e.method {
        0 => Some(data.to_vec()),
        8 => leafy_render::png::inflate(data, 512 << 20),
        _ => None,
    }
}

pub fn unzip(z: &[u8], name: &str) -> Option<Vec<u8>> {
    zip_read(z, zip_index(z)?.iter().find(|e| e.name == name)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(d: &Doc, x: i32, y: i32) -> Rgba {
        let o = ((y * d.w + x) * 4) as usize;
        d.flat.rgba[o..o + 4].try_into().unwrap()
    }
    const RED: Rgba = [255, 0, 0, 255];

    #[test]
    fn a_stroke_is_one_step_and_undoes_exactly() {
        let mut d = Doc::new(64, 48, Some([255; 4]));
        let before = d.flat.rgba.clone();
        d.begin();
        d.segment((10.0, 10.0, 4.0), (40.0, 30.0, 4.0), 1.0, Ink::Paint([255, 0, 0, 128]));
        d.segment((40.0, 30.0, 4.0), (10.0, 10.0, 4.0), 1.0, Ink::Paint([255, 0, 0, 128]));
        d.finish();
        let mid = at(&d, 25, 20);
        assert!((mid[1] as i32 - 127).abs() <= 1, "going over a stroke twice does not darken it: {mid:?}");
        let after = d.flat.rgba.clone();
        d.undo();
        assert_eq!(d.flat.rgba, before);
        d.redo();
        assert_eq!(d.flat.rgba, after);
        assert!(d.take_dirty() != [0; 4]);
    }

    #[test]
    fn the_selection_keeps_paint_inside() {
        let mut d = Doc::new(20, 20, None);
        d.selection = Some([5, 5, 10, 10]);
        d.fill_all(RED);
        assert_eq!((at(&d, 7, 7), at(&d, 4, 7), at(&d, 10, 7)), (RED, [0; 4], [0; 4]));
        d.selection = None;
        d.fill(0, 0, 10, false, [0, 0, 255, 255]);
        assert_eq!((at(&d, 19, 19), at(&d, 7, 7)), ([0, 0, 255, 255], RED));
        d.shape(Shape::Rect, (0.0, 0.0), (5.0, 5.0), 1.0, true, Ink::Paint(RED));
        assert_eq!(at(&d, 1, 1), [0, 0, 255, 255], "nothing outside a change");
    }

    #[test]
    fn pixels_are_whole_and_gapless() {
        let mut d = Doc::new(16, 16, None);
        d.begin();
        d.pixels((0.5, 0.5), (15.5, 7.5), 1, Ink::Paint(RED));
        d.finish();
        assert!(d.flat.rgba.chunks_exact(4).all(|p| p[3] == 0 || p == RED));
        assert!((0..16).all(|x| (0..16).filter(|y| at(&d, x, *y)[3] > 0).count() == 1));
    }

    #[test]
    fn turning_four_times_is_the_same_picture() {
        let mut d = Doc::new(3, 5, None);
        d.begin();
        d.pixels((2.0, 0.0), (2.0, 0.0), 1, Ink::Paint(RED));
        d.finish();
        let was = d.flat.rgba.clone();
        d.rotate(1);
        assert_eq!((d.w, d.h, at(&d, 4, 2)), (5, 3, RED), "the right top goes to the right bottom");
        d.rotate(3);
        assert_eq!(d.flat.rgba, was);
        d.flip(true);
        assert_eq!(at(&d, 2, 4), RED);
        d.crop([1, 1, 7, 7]);
        assert_eq!((d.w, d.h, at(&d, 1, 3)), (6, 6, RED));
        d.resize(12, 12, true);
        assert_eq!((at(&d, 2, 6), at(&d, 3, 7), at(&d, 4, 7)), (RED, RED, [0; 4]));
        (0..5).for_each(|_| d.undo());
        assert_eq!((d.w, d.h), (3, 5));
    }

    #[test]
    fn effects_do_what_they_say() {
        for e in [Effect::Blur(3), Effect::Pixelate(8), Effect::Hue(120.0), Effect::Sharpen] {
            let mut d = Doc::new(20, 20, Some([200, 100, 50, 255]));
            d.active = 0;
            d.effect(e);
            let c = at(&d, 0, 19);
            let want = if let Effect::Hue(_) = e { [50, 200, 100, 255] } else { [200, 100, 50, 255] };
            assert!((0..4).all(|i| c[i].abs_diff(want[i]) <= 1), "{e:?}: {c:?}");
        }
        let mut d = Doc::new(4, 4, Some([10, 20, 30, 255]));
        d.active = 0;
        d.effect(Effect::Invert);
        assert_eq!(at(&d, 0, 0), [245, 235, 225, 255]);
    }

    #[test]
    fn a_shape_selected_is_all_that_changes() {
        let mut d = Doc::new(20, 20, None);
        d.select_line(&[(0.0, 0.0), (20.0, 0.0), (0.0, 20.0)]);
        d.fill_all(RED);
        assert_eq!((at(&d, 2, 2), at(&d, 18, 18)), (RED, [0; 4]));
        d.select_rest();
        d.fill_all([0, 0, 255, 255]);
        assert_eq!((at(&d, 2, 2), at(&d, 18, 18)), (RED, [0, 0, 255, 255]));
        d.wand(1, 1, 5, false, false);
        assert_eq!((d.mask()[0], d.mask()[399]), (255, 0));
        assert_eq!(d.copy().rgba.chunks_exact(4).filter(|p| p[3] > 0).count(), d.mask().iter().filter(|m| **m > 0).count());
        d.clear();
        assert_eq!((at(&d, 2, 2), at(&d, 18, 18)), ([0; 4], [0, 0, 255, 255]));
        d.go(1);
        assert_eq!((at(&d, 2, 2), at(&d, 18, 18), d.history().1), (RED, [0; 4], 1));
    }

    #[test]
    fn stamping_recolouring_and_locking() {
        let mut d = Doc::new(20, 20, None);
        d.begin();
        d.pixels((2.5, 2.5), (2.5, 2.5), 3, Ink::Paint([200, 50, 50, 255]));
        d.finish();
        d.begin();
        d.pixels((12.5, 2.5), (12.5, 2.5), 3, Ink::Clone(-10, 0, 255));
        d.finish();
        assert_eq!(at(&d, 12, 2), [200, 50, 50, 255]);
        d.begin();
        d.stamp(d.full(), Ink::Recolour([210, 50, 50, 255], [0, 100, 0, 255], 20), |x, _| if x < 10.0 { 1.0 } else { 0.0 });
        d.finish();
        assert_eq!((at(&d, 2, 2), at(&d, 12, 2)), ([0, 100, 0, 255], [200, 50, 50, 255]));
        d.locked = true;
        d.fill_all(RED);
        assert_eq!((at(&d, 2, 2), at(&d, 8, 8)), (RED, [0; 4]));
        d.locked = false;
        let img = Image { width: 2, height: 1, rgba: [[255, 0, 0, 255], [0, 0, 255, 255]].concat() };
        d.clear();
        d.begin();
        d.stamp_turned(&img, 10.0, 10.0, 8.0, 4.0, std::f32::consts::FRAC_PI_2, true);
        d.finish();
        assert_eq!((at(&d, 10, 7), at(&d, 10, 13), at(&d, 7, 10)), (RED, [0, 0, 255, 255], [0; 4]));
        assert_eq!(d.content(), [8, 6, 12, 14]);
    }

    #[test]
    fn layers_mix_and_colours_are_counted() {
        let mut d = Doc::new(4, 4, Some([200, 100, 50, 255]));
        d.fill_all([128, 128, 128, 255]);
        d.layers[1].blend = Blend::Multiply;
        d.refresh();
        assert_eq!(at(&d, 0, 0), [100, 50, 25, 255]);
        assert_eq!(Doc::open_ora(&d.ora()).unwrap().layers[1].blend, Blend::Multiply);
        d.merge_down();
        assert_eq!(at(&d, 0, 0), [100, 50, 25, 255]);
        let rgba = (0..64u8).flat_map(|i| if i % 2 == 0 { [i, 0, 0, 255] } else { [200, 200, 255 - i, 255] }).collect();
        let mut d = Doc::from_image(Image { width: 8, height: 8, rgba }, "x");
        d.effect(Effect::Colours(2));
        assert_eq!(d.palette(10).len(), 2);
        assert!(at(&d, 0, 0)[0] < 64 && at(&d, 1, 0)[1] == 200);
    }

    #[test]
    fn a_project_keeps_its_layers() {
        let mut d = Doc::new(30, 20, Some([255; 4]));
        d.begin();
        d.shape(Shape::Ellipse, (2.0, 2.0), (28.0, 18.0), 3.0, false, Ink::Paint(RED));
        d.finish();
        d.layers[1].opacity = 0.5;
        d.layers[1].name = "a & b".into();
        d.add_layer();
        d.layers[2].visible = false;
        d.refresh();
        let back = Doc::open_ora(&d.ora()).unwrap();
        assert_eq!((back.w, back.h, back.layers.len(), back.active), (30, 20, 3, 2));
        assert_eq!((back.layers[1].opacity, back.layers[2].visible), (0.5, false));
        assert_eq!(back.flat.rgba, d.flat.rgba);
        assert!(Doc::open_ora(b"not a zip at all, but long enough").is_none());
        d.active = 1;
        let seen = d.flat.rgba.clone();
        d.merge_down();
        assert!(d.flat.rgba.iter().zip(&seen).all(|(a, b)| a.abs_diff(*b) <= 1));
    }
}
