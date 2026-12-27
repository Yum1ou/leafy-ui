//! Render scene: one vertex buffer, one command list, per surface.
//!
//! Panels record into a `Scene` during layout and the backend replays it. Both
//! vectors are reused between frames, so a steady-state frame allocates
//! nothing. Commands are grouped by pipeline and therefore by shader program.

use crate::text::TextQuad;
use crate::{Color, Glass};
use leafy_core::layout::Rect;

/// 40 bytes: position, local coordinates (for SDFs), texture coordinates,
/// straight RGBA. Colour is not premultiplied here; shaders premultiply.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vertex {
    pub pos: [f32; 2],
    pub local: [f32; 2],
    pub uv: [f32; 2],
    pub color: [f32; 4],
}

impl Vertex {
    pub const SIZE: usize = 40;

    pub fn write_bytes(&self, out: &mut Vec<u8>) {
        for v in self.pos {
            out.extend_from_slice(&v.to_le_bytes());
        }
        for v in self.local {
            out.extend_from_slice(&v.to_le_bytes());
        }
        for v in self.uv {
            out.extend_from_slice(&v.to_le_bytes());
        }
        for v in self.color {
            out.extend_from_slice(&v.to_le_bytes());
        }
    }
}

/// Corner radii in order [top-left, top-right, bottom-right, bottom-left].
/// Glitter's touching-corner rule (SPEC §3.5): a surface gets `18` on its
/// free corners and `6` where it touches a sibling surface.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Corners {
    pub tl: f32,
    pub tr: f32,
    pub br: f32,
    pub bl: f32,
}

impl Corners {
    pub const fn uniform(v: f32) -> Self {
        Self { tl: v, tr: v, br: v, bl: v }
    }

    /// Radius shorthand used by every `push_*` call site that paints a
    /// standalone surface (all four corners equal).
    pub const fn from_radius(v: f32) -> Self {
        Self::uniform(v)
    }

    /// Pill segmented row: free ends rounded `r`, touching sides `inner`.
    /// `horizontal` = left-to-right segment in a row; `vertical` = top-to-bottom.
    pub fn segment(r: f32, inner: f32, first: bool, last: bool, vertical: bool) -> Self {
        if vertical {
            Self {
                tl: if first { r } else { inner },
                tr: if first { r } else { inner },
                br: if last { r } else { inner },
                bl: if last { r } else { inner },
            }
        } else {
            Self {
                tl: if first { r } else { inner },
                bl: if first { r } else { inner },
                tr: if last { r } else { inner },
                br: if last { r } else { inner },
            }
        }
    }

    /// Largest radius, for damage bounds and shadows that need one number.
    pub fn max(&self) -> f32 {
        self.tl.max(self.tr).max(self.br).max(self.bl)
    }

    pub fn scaled(&self, s: f32) -> Self {
        Self {
            tl: self.tl * s,
            tr: self.tr * s,
            br: self.br * s,
            bl: self.bl * s,
        }
    }
}

impl Default for Corners {
    fn default() -> Self {
        Self::uniform(0.0)
    }
}

impl From<f32> for Corners {
    fn from(v: f32) -> Self {
        Self::uniform(v)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlassCmd {
    pub rect: Rect,
    pub radius: f32,
    pub corners: Corners,
    pub glass: Glass,
    pub first: u32,
    pub vertices: u32,
    /// A second shape the glass melts into (smooth union): a popup pulled
    /// out of its bar element stays joined to it by a liquid neck.
    pub goo: Option<Goo>,
    /// Drawn only inside this rect (`Scene::clip_from`).
    pub clip: Option<Rect>,
}

/// The shape glass is joined to and how far the join reaches (`k`, px:
/// the smooth-min radius; 0 = a plain union).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Goo {
    pub rect: Rect,
    pub corners: Corners,
    pub k: f32,
}

impl GlassCmd {
    /// Every pixel the glass can cover, the neck to its goo shape included.
    pub fn bounds(&self) -> Rect {
        match self.goo {
            Some(g) if g.k > 0.0 => {
                let u = union(self.rect, g.rect);
                Rect::new(u.x - g.k * 0.25, u.y - g.k * 0.25, u.w + g.k * 0.5, u.h + g.k * 0.5)
            }
            _ => self.rect,
        }
    }
}

/// Polynomial smooth minimum of two distances (Inigo Quilez): `k` is how
/// far apart they start to melt together.
pub fn smooth_min(a: f32, b: f32, k: f32) -> f32 {
    if k <= 0.0 {
        return a.min(b);
    }
    let h = (0.5 + 0.5 * (b - a) / k).clamp(0.0, 1.0);
    b + (a - b) * h - k * h * (1.0 - h)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SolidCmd {
    pub rect: Rect,
    pub radius: f32,
    pub corners: Corners,
    pub color: Color,
    /// Square cut-out left unpainted (window frames: the client sits in it).
    pub hole: Option<(Rect, Corners)>,
    pub first: u32,
    pub vertices: u32,
    /// Drawn only inside this rect (`Scene::clip_from`).
    pub clip: Option<Rect>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShadowCmd {
    pub rect: Rect,
    pub radius: f32,
    pub corners: Corners,
    pub color: Color,
    pub blur: f32,
    /// Shape of the panel that casts the shadow. The shadow is never painted
    /// under it: a translucent glass panel would otherwise show a dark smear
    /// through its own blur (the "dirty glass" look).
    pub cut: Option<(Rect, Corners)>,
    pub first: u32,
    pub vertices: u32,
    /// Drawn only inside this rect (`Scene::clip_from`).
    pub clip: Option<Rect>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextCmd {
    pub rect: Rect,
    pub color: Color,
    pub first: u32,
    pub vertices: u32,
    /// Drawn only inside this rect (`Scene::clip_from`).
    pub clip: Option<Rect>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ImageCmd {
    pub rect: Rect,
    pub radius: f32,
    pub corners: Corners,
    /// Index into the scene's image table (`Scene::images`), resolved by the
    /// backend at paint time. Software painter samples `images[id]`.
    pub image: u32,
    /// Opacity multiplier 0..=1 (group fades, see `Scene::fade_from`).
    pub alpha: f32,
    pub first: u32,
    pub vertices: u32,
    /// Drawn only inside this rect (`Scene::clip_from`).
    pub clip: Option<Rect>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Cmd {
    Glass(GlassCmd),
    Solid(SolidCmd),
    Shadow(ShadowCmd),
    Text(TextCmd),
    Image(ImageCmd),
}

impl Cmd {
    pub fn clip(&self) -> Option<Rect> {
        match self {
            Cmd::Glass(c) => c.clip,
            Cmd::Solid(c) => c.clip,
            Cmd::Shadow(c) => c.clip,
            Cmd::Text(c) => c.clip,
            Cmd::Image(c) => c.clip,
        }
    }

    fn clip_mut(&mut self) -> &mut Option<Rect> {
        match self {
            Cmd::Glass(c) => &mut c.clip,
            Cmd::Solid(c) => &mut c.clip,
            Cmd::Shadow(c) => &mut c.clip,
            Cmd::Text(c) => &mut c.clip,
            Cmd::Image(c) => &mut c.clip,
        }
    }

    pub fn rect(&self) -> Rect {
        match self {
            Cmd::Glass(c) => c.bounds(),
            Cmd::Solid(c) => c.rect,
            Cmd::Shadow(c) => c.rect,
            Cmd::Text(c) => c.rect,
            Cmd::Image(c) => c.rect,
        }
    }

    pub fn first(&self) -> u32 {
        match self {
            Cmd::Glass(c) => c.first,
            Cmd::Solid(c) => c.first,
            Cmd::Shadow(c) => c.first,
            Cmd::Text(c) => c.first,
            Cmd::Image(c) => c.first,
        }
    }

    pub fn vertices(&self) -> u32 {
        match self {
            Cmd::Glass(c) => c.vertices,
            Cmd::Solid(c) => c.vertices,
            Cmd::Shadow(c) => c.vertices,
            Cmd::Text(c) => c.vertices,
            Cmd::Image(c) => c.vertices,
        }
    }
}

/// A frame of UI geometry for one surface.
#[derive(Default)]
pub struct Scene {
    pub vertices: Vec<Vertex>,
    pub cmds: Vec<Cmd>,
    /// RGBA8 images referenced by `Cmd::Image` (app icons).
    pub images: Vec<std::sync::Arc<crate::png::Image>>,
    /// Surface size in pixels, used to build projection uniforms.
    pub size: (f32, f32),
    /// Corner exponent for solid shapes (2 = circular, ~4.4 = Apple-style
    /// continuous corner). Set by the shell once per frame.
    pub squircle: f32,
}

impl Scene {
    pub fn new() -> Self {
        Self::default()
    }

    /// Reset for a new frame while keeping allocations.
    pub fn clear(&mut self, width: f32, height: f32) {
        self.vertices.clear();
        self.cmds.clear();
        self.images.clear();
        self.size = (width, height);
    }

    /// Draw the commands of `range` after those up to `to` instead of before
    /// them (`to` ≥ `range.end`): the bars painted early go over the popups
    /// painted later, so a popup slides out from under its bar.
    pub fn raise(&mut self, range: std::ops::Range<usize>, to: usize) {
        let to = to.min(self.cmds.len());
        if range.start >= range.end || range.end > to {
            return;
        }
        self.cmds[range.start..to].rotate_left(range.end - range.start);
    }

    /// Move everything by (`dx`, `dy`): the shell paints in desktop
    /// coordinates, and each screen draws the scene from its own corner.
    pub fn translate(&mut self, dx: f32, dy: f32) {
        if dx == 0.0 && dy == 0.0 {
            return;
        }
        let mv = |r: &mut Rect| {
            r.x += dx;
            r.y += dy;
        };
        for v in &mut self.vertices {
            v.pos[0] += dx;
            v.pos[1] += dy;
        }
        for cmd in &mut self.cmds {
            if let Some(clip) = cmd.clip_mut() {
                mv(clip);
            }
            match cmd {
                Cmd::Glass(c) => {
                    mv(&mut c.rect);
                    if let Some(g) = c.goo.as_mut() {
                        mv(&mut g.rect);
                    }
                }
                Cmd::Solid(c) => {
                    mv(&mut c.rect);
                    if let Some((hole, _)) = c.hole.as_mut() {
                        mv(hole);
                    }
                }
                Cmd::Shadow(c) => {
                    mv(&mut c.rect);
                    if let Some((cut, _)) = c.cut.as_mut() {
                        mv(cut);
                    }
                }
                Cmd::Text(c) => mv(&mut c.rect),
                Cmd::Image(c) => mv(&mut c.rect),
            }
        }
    }

    fn quad(&mut self, rect: Rect, uv: [f32; 4], color: Color) -> u32 {
        let c = color.to_array();
        // Order: TL, TR, BL, BR. The index buffer is 0,1,2, 2,1,3.
        let corners = [
            (rect.x, rect.y, uv[0], uv[1]),
            (rect.right(), rect.y, uv[2], uv[1]),
            (rect.x, rect.bottom(), uv[0], uv[3]),
            (rect.right(), rect.bottom(), uv[2], uv[3]),
        ];
        for (x, y, u, v) in corners {
            self.vertices.push(Vertex {
                pos: [x, y],
                local: [x - rect.x, y - rect.y],
                uv: [u, v],
                color: c,
            });
        }
        4
    }

    /// Is there anything that shows the desktop blurred?
    pub fn has_glass(&self) -> bool {
        self.cmds.iter().any(|c| matches!(c, Cmd::Glass(g) if g.glass.fade > 0.0))
    }

    pub fn push_glass(&mut self, rect: Rect, radius: f32, glass: Glass) {
        self.push_glass_corners(rect, Corners::uniform(radius), glass);
    }

    /// Glass with per-corner radii (Glitter segment rule: 18 free / 6 touching).
    pub fn push_glass_corners(&mut self, rect: Rect, corners: Corners, glass: Glass) {
        if rect.is_empty() {
            return;
        }
        let first = self.vertices.len() as u32;
        let n = self.quad(rect, [0.0, 0.0, 1.0, 1.0], Color::WHITE);
        self.cmds.push(Cmd::Glass(GlassCmd {
            clip: None,
            rect,
            radius: corners.max(),
            corners,
            glass,
            first,
            vertices: n,
            goo: None,
        }));
    }

    pub fn push_solid(&mut self, rect: Rect, radius: f32, color: Color) {
        self.push_solid_corners(rect, Corners::uniform(radius), color);
    }

    pub fn push_solid_corners(&mut self, rect: Rect, corners: Corners, color: Color) {
        if rect.is_empty() || color.a == 0 {
            return;
        }
        let first = self.vertices.len() as u32;
        let n = self.quad(rect, [0.0; 4], color);
        self.cmds.push(Cmd::Solid(SolidCmd {
            clip: None,
            rect,
            radius: corners.max(),
            corners,
            color,
            hole: None,
            first,
            vertices: n,
        }));
    }

    /// Rounded rectangle minus a (rounded) hole. Used for window frames
    /// (square hole) and for the screen corner caps (rounded hole), so both
    /// are true antialiased shapes instead of stacks of strips.
    pub fn push_ring_corners(&mut self, rect: Rect, corners: Corners, hole: Rect, hole_corners: Corners, color: Color) {
        if rect.is_empty() || color.a == 0 {
            return;
        }
        let first = self.vertices.len() as u32;
        let n = self.quad(rect, [0.0; 4], color);
        self.cmds.push(Cmd::Solid(SolidCmd {
            clip: None,
            rect,
            radius: corners.max(),
            corners,
            color,
            hole: Some((hole, hole_corners)),
            first,
            vertices: n,
        }));
    }

    pub fn push_shadow(&mut self, rect: Rect, radius: f32, color: Color, blur: f32) {
        self.push_shadow_corners(rect, Corners::uniform(radius), color, blur);
    }

    pub fn push_shadow_corners(
        &mut self,
        rect: Rect,
        corners: Corners,
        color: Color,
        blur: f32,
    ) {
        if rect.is_empty() || color.a == 0 {
            return;
        }
        let first = self.vertices.len() as u32;
        let n = self.quad(rect, [0.0; 4], color);
        self.cmds.push(Cmd::Shadow(ShadowCmd {
            clip: None,
            rect,
            radius: corners.max(),
            corners,
            color,
            blur,
            cut: None,
            first,
            vertices: n,
        }));
    }

    /// Soft drop shadow of `rect` pushed `dy` px down, **excluding the panel
    /// itself**. `blur` is the full extent (about three sigma).
    pub fn push_shadow_off(&mut self, rect: Rect, dy: f32, radius: f32, color: Color, blur: f32) {
        self.push_shadow_corners_off(rect, dy, Corners::uniform(radius), color, blur);
    }

    pub fn push_shadow_corners_off(&mut self, rect: Rect, dy: f32, corners: Corners, color: Color, blur: f32) {
        if rect.is_empty() || color.a == 0 {
            return;
        }
        let shadow = Rect::new(rect.x, rect.y + dy, rect.w, rect.h);
        let first = self.vertices.len() as u32;
        let n = self.quad(shadow, [0.0; 4], color);
        self.cmds.push(Cmd::Shadow(ShadowCmd {
            clip: None,
            rect: shadow,
            radius: corners.max(),
            corners,
            color,
            blur,
            cut: Some((rect, corners)),
            first,
            vertices: n,
        }));
    }

    /// Append a laid-out text run, cut to `clip`: glyphs (or the parts of
    /// them) outside it are not drawn, by either painter, so the run never
    /// spills over its neighbours and its damage covers all it draws.
    pub fn push_text(&mut self, quads: &[TextQuad], clip: Option<Rect>) {
        if quads.is_empty() {
            return;
        }
        let first = self.vertices.len() as u32;
        let mut bounds: Option<Rect> = None;
        for q in quads {
            let (mut x0, mut y0, mut x1, mut y1) = (q.x, q.y, q.x + q.w, q.y + q.h);
            let [mut u0, mut v0, mut u1, mut v1] = q.uv;
            if let Some(c) = clip {
                if q.w <= 0.0 || q.h <= 0.0 {
                    continue;
                }
                let (cx0, cy0, cx1, cy1) = (x0.max(c.x), y0.max(c.y), x1.min(c.right()), y1.min(c.bottom()));
                if cx0 >= cx1 || cy0 >= cy1 {
                    continue;
                }
                // The atlas window shrinks with the quad.
                let (du, dv) = ((u1 - u0) / q.w, (v1 - v0) / q.h);
                (u0, u1) = (u0 + du * (cx0 - x0), u0 + du * (cx1 - x0));
                (v0, v1) = (v0 + dv * (cy0 - y0), v0 + dv * (cy1 - y0));
                (x0, y0, x1, y1) = (cx0, cy0, cx1, cy1);
            }
            let rect = Rect::new(x0, y0, x1 - x0, y1 - y0);
            bounds = Some(match bounds {
                None => rect,
                Some(b) => union(b, rect),
            });
            let c = q.color.to_array();
            for (x, y, u, v) in [(x0, y0, u0, v0), (x1, y0, u1, v0), (x0, y1, u0, v1), (x1, y1, u1, v1)]
            .iter()
            .map(|(x, y, u, v)| (*x, *y, *u, *v))
            {
                self.vertices.push(Vertex {
                    pos: [x, y],
                    local: [0.0, 0.0],
                    uv: [u, v],
                    color: c,
                });
            }
        }
        let Some(bounds) = bounds else {
            return;
        };
        let rect = clip.map_or(bounds, |c| bounds.intersection(c));
        if rect.is_empty() {
            // Nothing visible: drop the vertices we just pushed.
            self.vertices.truncate(first as usize);
            return;
        }
        self.cmds.push(Cmd::Text(TextCmd {
            clip: None,
            rect,
            color: quads[0].color,
            first,
            // Glyphs cut away entirely pushed nothing.
            vertices: self.vertices.len() as u32 - first,
        }));
    }

    /// Append a decoded RGBA image (app icon) with per-corner radii.
    /// Returns the image id, or `None` for an empty rect/image. Images are
    /// shared (`Arc`): the shell's caches keep one allocation per icon and a
    /// frame only bumps a reference count, so repainting never copies pixels
    /// and the GPU backend can key its texture cache on the allocation.
    pub fn push_image(
        &mut self,
        rect: Rect,
        radius: f32,
        image: impl Into<std::sync::Arc<crate::png::Image>>,
    ) -> Option<u32> {
        self.push_image_corners(rect, Corners::uniform(radius), image)
    }

    pub fn push_image_corners(
        &mut self,
        rect: Rect,
        corners: Corners,
        image: impl Into<std::sync::Arc<crate::png::Image>>,
    ) -> Option<u32> {
        let image: std::sync::Arc<crate::png::Image> = image.into();
        if rect.is_empty() || image.width == 0 || image.height == 0 {
            return None;
        }
        let id = self.images.len() as u32;
        self.images.push(image);
        let first = self.vertices.len() as u32;
        let n = self.quad(rect, [0.0, 0.0, 1.0, 1.0], Color::WHITE);
        self.cmds.push(Cmd::Image(ImageCmd {
            clip: None,
            rect,
            radius: corners.max(),
            corners,
            image: id,
            alpha: 1.0,
            first,
            vertices: n,
        }));
        Some(id)
    }

    /// Multiply the opacity of every command recorded since `start` (an
    /// index into `cmds`, taken before the group was painted) by `alpha`.
    ///
    /// This is the shell's "layer opacity": a panel paints itself normally,
    /// then fades as one piece while it enters or leaves. Shapes, shadows,
    /// text, images and glass all honour it, so nothing stays fully opaque
    /// in a half-faded panel.
    pub fn fade_from(&mut self, start: usize, alpha: f32) {
        let alpha = alpha.clamp(0.0, 1.0);
        if alpha >= 0.999 || start >= self.cmds.len() {
            return;
        }
        let fade = |a: u8| (a as f32 * alpha + 0.5) as u8;
        let vertices = &mut self.vertices;
        for cmd in &mut self.cmds[start..] {
            let (first, count) = (cmd.first() as usize, cmd.vertices() as usize);
            match cmd {
                Cmd::Glass(g) => g.glass.fade *= alpha,
                Cmd::Solid(s) => s.color.a = fade(s.color.a),
                Cmd::Shadow(s) => s.color.a = fade(s.color.a),
                Cmd::Image(i) => i.alpha *= alpha,
                Cmd::Text(t) => t.color.a = fade(t.color.a),
            }
            let end = (first + count).min(vertices.len());
            if let Some(range) = vertices.get_mut(first.min(end)..end) {
                for v in range {
                    v.color[3] *= alpha;
                }
            }
        }
    }

    /// Draw what was recorded since `start` only inside `rect` (a scrolled
    /// list under its header).
    pub fn clip_from(&mut self, start: usize, rect: Rect) {
        for cmd in self.cmds.iter_mut().skip(start) {
            let clip = cmd.clip_mut();
            *clip = Some(clip.map_or(rect, |c| intersect(c, rect)));
        }
    }

    /// Scale every command recorded since `start` about `origin`, then move
    /// it by (`dx`, `dy`). Corner radii and shadow blur follow the scale;
    /// glass keeps its own blur (a material, not a size). Used for panel
    /// enter/exit transitions together with `fade_from`.
    pub fn transform_from(&mut self, start: usize, origin: (f32, f32), scale: f32, dx: f32, dy: f32) {
        if start >= self.cmds.len() || (scale == 1.0 && dx == 0.0 && dy == 0.0) {
            return;
        }
        let rect = |r: Rect| transform_rect(r, origin, scale, dx, dy);
        let vertices = &mut self.vertices;
        for cmd in &mut self.cmds[start..] {
            if let Some(clip) = cmd.clip_mut() {
                *clip = rect(*clip);
            }
            let (first, count) = (cmd.first() as usize, cmd.vertices() as usize);
            let end = (first + count).min(vertices.len());
            if let Some(range) = vertices.get_mut(first.min(end)..end) {
                for v in range {
                    v.pos = [
                        origin.0 + (v.pos[0] - origin.0) * scale + dx,
                        origin.1 + (v.pos[1] - origin.1) * scale + dy,
                    ];
                    v.local = [v.local[0] * scale, v.local[1] * scale];
                }
            }
            match cmd {
                Cmd::Glass(g) => {
                    g.rect = rect(g.rect);
                    g.corners = g.corners.scaled(scale);
                    g.radius = g.corners.max();
                }
                Cmd::Solid(s) => {
                    s.rect = rect(s.rect);
                    s.corners = s.corners.scaled(scale);
                    s.radius = s.corners.max();
                    s.hole = s.hole.map(|(h, hc)| (rect(h), hc.scaled(scale)));
                }
                Cmd::Shadow(s) => {
                    s.rect = rect(s.rect);
                    s.corners = s.corners.scaled(scale);
                    s.radius = s.corners.max();
                    s.blur *= scale;
                    s.cut = s.cut.map(|(r, c)| (rect(r), c.scaled(scale)));
                }
                Cmd::Image(i) => {
                    i.rect = rect(i.rect);
                    i.corners = i.corners.scaled(scale);
                    i.radius = i.corners.max();
                }
                Cmd::Text(t) => t.rect = rect(t.rect),
            }
        }
    }

    /// Union of every command rectangle — the damage the backend must redraw.
    pub fn damage(&self) -> Option<Rect> {
        self.cmds.iter().map(|c| c.rect()).reduce(union)
    }

    pub fn vertex_bytes(&self) -> usize {
        self.vertices.len() * Vertex::SIZE
    }

    pub fn write_vertex_bytes(&self, out: &mut Vec<u8>) {
        out.clear();
        out.reserve(self.vertex_bytes());
        for v in &self.vertices {
            v.write_bytes(out);
        }
    }

    /// Fill the shared quad index buffer for `quads` quads.
    pub fn write_indices(&self, out: &mut Vec<u32>) {
        let quads = self.vertices.len() / 4;
        out.clear();
        out.reserve(quads * 6);
        for i in 0..quads as u32 {
            let base = i * 4;
            out.extend_from_slice(&[base, base + 1, base + 2, base + 2, base + 1, base + 3]);
        }
    }
}

/// `rect` scaled about `origin` and then moved by (`dx`, `dy`) — the same
/// mapping `Scene::transform_from` applies, for hit rectangles that must
/// follow a transitioning panel.
pub fn transform_rect(rect: Rect, origin: (f32, f32), scale: f32, dx: f32, dy: f32) -> Rect {
    Rect::new(
        origin.0 + (rect.x - origin.0) * scale + dx,
        origin.1 + (rect.y - origin.1) * scale + dy,
        rect.w * scale,
        rect.h * scale,
    )
}

pub fn intersect(a: Rect, b: Rect) -> Rect {
    let (x, y) = (a.x.max(b.x), a.y.max(b.y));
    Rect::new(x, y, (a.right().min(b.right()) - x).max(0.0), (a.bottom().min(b.bottom()) - y).max(0.0))
}

pub fn union(a: Rect, b: Rect) -> Rect {
    if a.is_empty() {
        return b;
    }
    if b.is_empty() {
        return a;
    }
    let x = a.x.min(b.x);
    let y = a.y.min(b.y);
    let r = a.right().max(b.right());
    let bt = a.bottom().max(b.bottom());
    Rect::new(x, y, r - x, bt - y)
}

/// Blur chain description for a backdrop surface.
///
/// The compositor renders the backdrop at 1/2, 1/4, 1/8 ... of the surface
/// size, with a tent upsample back to full size. The plan exposes the sizes so
/// the backend can allocate FBOs once and reuse them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BlurPlan {
    pub base: (u32, u32),
    pub levels: u8,
    pub spread: f32,
}

impl BlurPlan {
    pub fn new(width: u32, height: u32, radius: f32, passes: u8) -> Self {
        let levels = passes.clamp(1, 4);
        let spread = (radius / 4.0).clamp(0.0, 8.0);
        Self {
            base: (width.max(1), height.max(1)),
            levels,
            spread,
        }
    }

    /// Size of the `level`-th texture; `level == 0` is the original surface.
    pub fn size_at(&self, level: u8) -> (u32, u32) {
        let shift = level.min(self.levels) as u32;
        ((self.base.0 >> shift).max(1), (self.base.1 >> shift).max(1))
    }

    /// Total RGBA bytes of the whole chain.
    pub fn bytes(&self) -> usize {
        (0..=self.levels)
            .map(|l| {
                let (w, h) = self.size_at(l);
                w as usize * h as usize * 4
            })
            .sum()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_translated_scene_moves_shapes_and_their_cutouts() {
        let mut s = Scene::new();
        s.clear(100.0, 100.0);
        s.push_solid(Rect::new(1920.0, 10.0, 50.0, 20.0), 4.0, Color::WHITE);
        s.translate(-1920.0, 0.0);
        assert_eq!(s.cmds[0].rect(), Rect::new(0.0, 10.0, 50.0, 20.0));
        assert_eq!(s.vertices[0].pos, [0.0, 10.0]);
        // Local (SDF) coordinates stay relative to the shape.
        assert_eq!(s.vertices[3].local, [50.0, 20.0]);
    }

    use super::*;

    fn rect() -> Rect {
        Rect::new(10.0, 20.0, 100.0, 40.0)
    }

    #[test]
    fn pushes_four_vertices_per_rect() {
        let mut s = Scene::new();
        s.clear(200.0, 100.0);
        s.push_solid(rect(), 8.0, Color::WHITE);
        assert_eq!(s.vertices.len(), 4);
        assert_eq!(s.cmds.len(), 1);
        assert_eq!(s.cmds[0].vertices(), 4);
        assert_eq!(s.vertices[0].local, [0.0, 0.0]);
        assert_eq!(s.vertices[3].local, [100.0, 40.0]);
    }

    #[test]
    fn empty_and_transparent_are_skipped() {
        let mut s = Scene::new();
        s.clear(10.0, 10.0);
        s.push_solid(Rect::default(), 4.0, Color::WHITE);
        s.push_solid(rect(), 4.0, Color::TRANSPARENT);
        s.push_glass(Rect::default(), 4.0, Glass::default());
        assert!(s.cmds.is_empty());
        assert!(s.vertices.is_empty());
    }

    #[test]
    fn text_is_batched_into_one_command() {
        let mut s = Scene::new();
        s.clear(200.0, 100.0);
        let quads = vec![
            TextQuad {
                x: 0.0,
                y: 0.0,
                w: 5.0,
                h: 6.0,
                uv: [0.0; 4],
                color: Color::WHITE,
            },
            TextQuad {
                x: 6.0,
                y: 0.0,
                w: 5.0,
                h: 6.0,
                uv: [0.0; 4],
                color: Color::WHITE,
            },
        ];
        s.push_text(&quads, None);
        assert_eq!(s.cmds.len(), 1);
        assert_eq!(s.cmds[0].vertices(), 8);
        assert_eq!(s.vertices.len(), 8);
        assert_eq!(s.cmds[0].rect(), Rect::new(0.0, 0.0, 11.0, 6.0));
    }

    #[test]
    fn text_is_cut_to_its_clip() {
        let mut s = Scene::new();
        let q = |x: f32| TextQuad { x, y: 0.0, w: 10.0, h: 10.0, uv: [0.0, 0.0, 1.0, 1.0], color: Color::WHITE };
        // One glyph inside, one half out, one wholly out of the clip.
        s.push_text(&[q(0.0), q(15.0), q(40.0)], Some(Rect::new(0.0, 0.0, 20.0, 10.0)));
        let Cmd::Text(t) = s.cmds[0] else { panic!() };
        assert_eq!(t.vertices, 8);
        let half = &s.vertices[4..8];
        assert_eq!(half[1].pos[0], 20.0);
        assert!((half[1].uv[0] - 0.5).abs() < 1e-6, "the atlas window is cut too");
        assert!(t.rect.right() <= 20.0);
    }

    #[test]
    fn clipped_text_adds_nothing() {
        let mut s = Scene::new();
        s.clear(10.0, 10.0);
        let quads = vec![TextQuad {
            x: 0.0,
            y: 0.0,
            w: 5.0,
            h: 6.0,
            uv: [0.0; 4],
            color: Color::WHITE,
        }];
        s.push_text(&quads, Some(Rect::new(50.0, 50.0, 10.0, 10.0)));
        assert!(s.cmds.is_empty());
        assert!(s.vertices.is_empty(), "unused vertices must be rolled back");
    }

    #[test]
    fn damage_covers_all_commands() {
        let mut s = Scene::new();
        s.clear(500.0, 500.0);
        s.push_solid(Rect::new(10.0, 10.0, 20.0, 20.0), 0.0, Color::WHITE);
        s.push_shadow(Rect::new(100.0, 100.0, 50.0, 50.0), 8.0, Color::BLACK, 20.0);
        let d = s.damage().unwrap();
        assert_eq!(d, Rect::new(10.0, 10.0, 140.0, 140.0));
    }

    #[test]
    fn clear_keeps_capacity() {
        let mut s = Scene::new();
        s.clear(100.0, 100.0);
        s.push_solid(rect(), 0.0, Color::WHITE);
        let cap = s.vertices.capacity();
        s.clear(100.0, 100.0);
        assert_eq!(s.vertices.len(), 0);
        assert_eq!(s.vertices.capacity(), cap);
    }

    #[test]
    fn indices_follow_quad_pattern() {
        let mut s = Scene::new();
        s.clear(100.0, 100.0);
        s.push_solid(rect(), 0.0, Color::WHITE);
        s.push_solid(rect(), 0.0, Color::WHITE);
        let mut idx = Vec::new();
        s.write_indices(&mut idx);
        assert_eq!(idx, vec![0, 1, 2, 2, 1, 3, 4, 5, 6, 6, 5, 7]);
    }

    #[test]
    fn vertex_bytes_are_packed_tightly() {
        let mut s = Scene::new();
        s.clear(10.0, 10.0);
        s.push_solid(rect(), 0.0, Color::WHITE);
        let mut bytes = Vec::new();
        s.write_vertex_bytes(&mut bytes);
        assert_eq!(bytes.len(), 4 * Vertex::SIZE);
        assert_eq!(s.vertex_bytes(), 4 * Vertex::SIZE);
    }

    fn sample_group(s: &mut Scene) {
        s.push_solid(Rect::new(10.0, 10.0, 40.0, 20.0), 6.0, Color::rgba(200, 100, 50, 200));
        s.push_shadow_off(Rect::new(10.0, 10.0, 40.0, 20.0), 4.0, 6.0, Color::rgba(0, 0, 0, 100), 12.0);
        let mut g = Glass::default();
        g.opacity = 0.8;
        s.push_glass(Rect::new(0.0, 40.0, 60.0, 30.0), 10.0, g);
        s.push_text(
            &[TextQuad { x: 12.0, y: 12.0, w: 6.0, h: 8.0, uv: [0.0; 4], color: Color::rgba(255, 255, 255, 255) }],
            None,
        );
        let img = crate::png::Image { width: 1, height: 1, rgba: vec![255, 0, 0, 255] };
        s.push_image(Rect::new(20.0, 50.0, 16.0, 16.0), 4.0, img);
    }

    #[test]
    fn fade_from_dims_every_kind_of_command_after_the_marker_only() {
        let mut s = Scene::new();
        s.clear(100.0, 100.0);
        s.push_solid(Rect::new(0.0, 0.0, 5.0, 5.0), 0.0, Color::rgba(1, 2, 3, 255));
        let start = s.cmds.len();
        sample_group(&mut s);
        s.fade_from(start, 0.5);

        let Cmd::Solid(before) = s.cmds[0] else { panic!() };
        assert_eq!(before.color.a, 255, "commands before the marker are untouched");
        let Cmd::Solid(solid) = s.cmds[1] else { panic!() };
        assert_eq!(solid.color.a, 100);
        let Cmd::Shadow(shadow) = s.cmds[2] else { panic!() };
        assert_eq!(shadow.color.a, 50);
        let Cmd::Glass(glass) = s.cmds[3] else { panic!() };
        assert!((glass.glass.fade - 0.5).abs() < 1e-6, "glass fades as a layer");
        assert!((glass.glass.opacity - 0.8).abs() < 1e-6, "its material stays the same");
        let Cmd::Text(text) = s.cmds[4] else { panic!() };
        assert_eq!(text.color.a, 128);
        let first = text.first as usize;
        assert!((s.vertices[first].color[3] - 0.5).abs() < 1e-6, "text alpha rides on vertices");
        let Cmd::Image(image) = s.cmds[5] else { panic!() };
        assert!((image.alpha - 0.5).abs() < 1e-6);
        // Fading twice multiplies.
        s.fade_from(start, 0.5);
        let Cmd::Image(image) = s.cmds[5] else { panic!() };
        assert!((image.alpha - 0.25).abs() < 1e-6);
    }

    #[test]
    fn fade_to_full_opacity_changes_nothing() {
        let mut a = Scene::new();
        a.clear(100.0, 100.0);
        sample_group(&mut a);
        let mut b = Scene::new();
        b.clear(100.0, 100.0);
        sample_group(&mut b);
        b.fade_from(0, 1.0);
        b.fade_from(99, 0.2); // start past the end: no-op
        assert_eq!(a.cmds, b.cmds);
        assert_eq!(a.vertices, b.vertices);
    }

    #[test]
    fn transform_from_scales_geometry_about_the_origin() {
        let mut s = Scene::new();
        s.clear(100.0, 100.0);
        s.push_solid(Rect::new(5.0, 5.0, 4.0, 4.0), 1.0, Color::WHITE);
        let start = s.cmds.len();
        sample_group(&mut s);
        let origin = (30.0, 30.0);
        s.transform_from(start, origin, 0.5, 3.0, -2.0);

        let Cmd::Solid(before) = s.cmds[0] else { panic!() };
        assert_eq!(before.rect, Rect::new(5.0, 5.0, 4.0, 4.0), "earlier commands are untouched");

        // (10,10,40,20) about (30,30) at 0.5 → x = 30 + (10-30)*.5 + 3 = 23, y = 30 + (10-30)*.5 - 2 = 18.
        let Cmd::Solid(solid) = s.cmds[1] else { panic!() };
        assert_eq!(solid.rect, Rect::new(23.0, 18.0, 20.0, 10.0));
        assert!((solid.corners.tl - 3.0).abs() < 1e-6 && (solid.radius - 3.0).abs() < 1e-6);
        let vx = s.vertices[solid.first as usize];
        assert_eq!(vx.pos, [23.0, 18.0]);
        let last = s.vertices[solid.first as usize + 3];
        assert_eq!(last.pos, [43.0, 28.0]);
        assert_eq!(last.local, [20.0, 10.0]);

        let Cmd::Shadow(shadow) = s.cmds[2] else { panic!() };
        assert!((shadow.blur - 6.0).abs() < 1e-6, "blur follows the scale");
        let (cut, _) = shadow.cut.unwrap();
        assert_eq!(cut, Rect::new(23.0, 18.0, 20.0, 10.0), "the cut stays under the caster");

        let Cmd::Glass(glass) = s.cmds[3] else { panic!() };
        assert_eq!(glass.rect, Rect::new(18.0, 33.0, 30.0, 15.0));
        assert!((glass.glass.blur_radius - Glass::default().blur_radius).abs() < 1e-6, "glass blur is a material");

        let Cmd::Text(text) = s.cmds[4] else { panic!() };
        assert_eq!(text.rect, Rect::new(24.0, 19.0, 3.0, 4.0));
        let q = s.vertices[text.first as usize + 3];
        assert_eq!(q.pos, [27.0, 23.0]);

        let Cmd::Image(image) = s.cmds[5] else { panic!() };
        assert_eq!(image.rect, Rect::new(28.0, 38.0, 8.0, 8.0));
    }

    #[test]
    fn transform_rect_is_the_same_mapping() {
        let r = Rect::new(10.0, 10.0, 40.0, 20.0);
        let mut s = Scene::new();
        s.clear(100.0, 100.0);
        s.push_solid(r, 0.0, Color::WHITE);
        s.transform_from(0, (30.0, 30.0), 0.8, 5.0, 7.0);
        let Cmd::Solid(solid) = s.cmds[0] else { panic!() };
        assert_eq!(solid.rect, transform_rect(r, (30.0, 30.0), 0.8, 5.0, 7.0));
    }

    #[test]
    fn identity_transform_leaves_the_scene_alone() {
        let mut a = Scene::new();
        a.clear(100.0, 100.0);
        sample_group(&mut a);
        let cmds = a.cmds.clone();
        let verts = a.vertices.clone();
        a.transform_from(0, (50.0, 50.0), 1.0, 0.0, 0.0);
        assert_eq!(a.cmds, cmds);
        assert_eq!(a.vertices, verts);
    }

    #[test]
    fn blur_plan_halves_and_budget_is_bounded() {
        let plan = BlurPlan::new(1920, 1080, 24.0, 2);
        assert_eq!(plan.size_at(0), (1920, 1080));
        assert_eq!(plan.size_at(1), (960, 540));
        assert_eq!(plan.size_at(2), (480, 270));
        assert_eq!(plan.size_at(9), (480, 270));
        assert_eq!(plan.bytes(), (1920 * 1080 + 960 * 540 + 480 * 270) * 4);
    }

    #[test]
    fn blur_plan_never_zero_sized() {
        let plan = BlurPlan::new(3, 3, 8.0, 4);
        for level in 0..=4 {
            let (w, h) = plan.size_at(level);
            assert!(w >= 1 && h >= 1);
        }
    }
}
