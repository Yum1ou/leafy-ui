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
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextCmd {
    pub rect: Rect,
    pub color: Color,
    pub first: u32,
    pub vertices: u32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ImageCmd {
    pub rect: Rect,
    pub radius: f32,
    pub corners: Corners,
    /// Index into the scene's image table (`Scene::images`), resolved by the
    /// backend at paint time. Software painter samples `images[id]`.
    pub image: u32,
    pub first: u32,
    pub vertices: u32,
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
    pub fn rect(&self) -> Rect {
        match self {
            Cmd::Glass(c) => c.rect,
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
    pub images: Vec<crate::png::Image>,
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
            rect,
            radius: corners.max(),
            corners,
            glass,
            first,
            vertices: n,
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

    /// Append a laid-out text run. `clip` limits the command's damage/dirty
    /// region without needing a scissor state change.
    pub fn push_text(&mut self, quads: &[TextQuad], clip: Option<Rect>) {
        if quads.is_empty() {
            return;
        }
        let first = self.vertices.len() as u32;
        let mut bounds: Option<Rect> = None;
        for q in quads {
            let rect = Rect::new(q.x, q.y, q.w, q.h);
            bounds = Some(match bounds {
                None => rect,
                Some(b) => union(b, rect),
            });
            let c = q.color.to_array();
            for (x, y, u, v) in [
                (q.x, q.y, q.uv[0], q.uv[1]),
                (q.x + q.w, q.y, q.uv[2], q.uv[1]),
                (q.x, q.y + q.w * 0.0 + q.h, q.uv[0], q.uv[3]),
                (q.x + q.w, q.y + q.h, q.uv[2], q.uv[3]),
            ]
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
            rect,
            color: quads[0].color,
            first,
            vertices: (quads.len() * 4) as u32,
        }));
    }

    /// Append a decoded RGBA image (app icon) with per-corner radii.
    /// Returns the image id, or `None` for an empty rect/image. The image is
    /// owned by the scene for this frame (shell caches decoded icons).
    pub fn push_image(&mut self, rect: Rect, radius: f32, image: crate::png::Image) -> Option<u32> {
        self.push_image_corners(rect, Corners::uniform(radius), image)
    }

    pub fn push_image_corners(
        &mut self,
        rect: Rect,
        corners: Corners,
        image: crate::png::Image,
    ) -> Option<u32> {
        if rect.is_empty() || image.width == 0 || image.height == 0 {
            return None;
        }
        let id = self.images.len() as u32;
        self.images.push(image);
        let first = self.vertices.len() as u32;
        let n = self.quad(rect, [0.0, 0.0, 1.0, 1.0], Color::WHITE);
        self.cmds.push(Cmd::Image(ImageCmd {
            rect,
            radius: corners.max(),
            corners,
            image: id,
            first,
            vertices: n,
        }));
        Some(id)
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
