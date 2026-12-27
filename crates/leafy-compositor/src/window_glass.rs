//! Glass under windows (Glitter: Hyprland's blur behind every window).
//!
//! The wallpaper is blurred into a small texture (half size, then the usual
//! three halvings) only when it changes. Every frame, each window that has a
//! `Decor::backdrop` gets one textured quad under its surfaces, in stacking
//! order: the frame tinted like the shell panels, the client area blurred
//! only. Settings' glass sliders (blur, saturation, contrast, brightness,
//! grain, opacity) drive both, so windows and panels stay one material.
//! Wallpaper-only ("xray") keeps it cheap: no per-window blur pass. With
//! `[decor] see_windows` a window over others (or over desktop icons) gets
//! its own blur of what is beneath it (`Under`), made again only when that
//! changes and at most `glass_fps` times a second.

use smithay::backend::renderer::gles::{
    element::PixelShaderElement, GlesFrame, GlesRenderer, GlesTexProgram, Uniform, UniformName, UniformType,
};
use leafy_core::state::WindowId;
use smithay::backend::renderer::element::{surface::WaylandSurfaceRenderElement, utils::RescaleRenderElement, Element};
use smithay::backend::renderer::utils::draw_render_elements;
use smithay::backend::renderer::{Color32F, Texture};
use smithay::utils::{Buffer, Physical, Rectangle, Size, Transform};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Range;
use std::time::{Duration, Instant};

type Error = Box<dyn std::error::Error>;

/// The texture program, one per renderer.
pub(crate) struct WindowGlass {
    program: GlesTexProgram,
}

/// One window's glass, in framebuffer pixels.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Pane {
    pub outer: [f32; 4],
    pub hole: [f32; 4],
    pub radius: f32,
    pub hole_r: [f32; 4],
    pub glass: leafy_core::glass::Glass,
    pub alpha: f32,
    /// Colour (0..1) and thickness of the band along the edge.
    pub accent: ([f32; 4], f32),
}

impl Pane {
    /// A shell backdrop (logical, before the window's open/move offset)
    /// in physical pixels.
    pub(crate) fn from_backdrop(b: &leafy_shell::decor::Backdrop, alpha: f32, offset: (f32, f32), scale: f32) -> Self {
        let r = |r: leafy_core::layout::Rect| [(r.x + offset.0) * scale, (r.y + offset.1) * scale, r.w * scale, r.h * scale];
        // The client's picture lands on whole pixels, so its hole does too;
        // half a pixel off showed as a pale line along the straight edges.
        let (mut outer, mut hole) = (r(b.outer), r(b.hole));
        if hole[2] > 0.0 {
            let whole = hole.map(f32::round);
            let by = [whole[0] - hole[0], whole[1] - hole[1]];
            outer = [outer[0] + by[0], outer[1] + by[1], outer[2] + whole[2] - hole[2], outer[3] + whole[3] - hole[3]];
            hole = whole;
        }
        let accent = b.accent.map_or(([0.0; 4], 0.0), |(c, w)| ([c.r, c.g, c.b, c.a].map(|v| v as f32 / 255.0), w * scale));
        Pane { outer, hole, radius: b.radius * scale, hole_r: b.hole_radii.map(|v| v * scale), glass: b.glass, alpha, accent }
    }

    pub(crate) fn moved(mut self, x: f32, y: f32) -> Self {
        for r in [&mut self.outer, &mut self.hole] {
            (r[0], r[1]) = (r[0] + x, r[1] + y);
        }
        self
    }

    /// In a picture `k` times the size.
    fn scaled(&self, k: f32) -> Self {
        Pane { outer: self.outer.map(|v| v * k), hole: self.hole.map(|v| v * k), radius: self.radius * k, hole_r: self.hole_r.map(|v| v * k), accent: (self.accent.0, self.accent.1 * k), ..*self }
    }
}

/// A square of window background (the tablet's system bars over an app):
/// the window glass alone, which is what an app's background looks like.
pub(crate) struct BarPane {
    pane: Pane,
}

impl BarPane {
    pub(crate) fn new(r: leafy_core::layout::Rect, glass: leafy_core::glass::Glass, alpha: f32, origin: (f32, f32), scale: f32) -> Self {
        let pane = Pane {
            outer: [(r.x - origin.0) * scale, (r.y - origin.1) * scale, r.w * scale, r.h * scale],
            hole: [0.0; 4],
            radius: 0.0,
            hole_r: [0.0; 4],
            glass,
            alpha,
            accent: ([0.0; 4], 0.0),
        };
        BarPane { pane }
    }
}

/// Glass under the desktop's widgets and icons, for an output showing
/// `origin` in its corner.
pub(crate) fn desk_panes(shell: &leafy_shell::Shell, origin: (f32, f32), scale: f32) -> Vec<BarPane> {
    let pane = |(r, radius, glass): (leafy_core::layout::Rect, f32, _)| {
        let mut p = BarPane::new(r, glass, 1.0, origin, scale);
        p.pane.outer = p.pane.outer.map(f32::round);
        p.pane.radius = radius * scale;
        p
    };
    shell.desk_glass().into_iter().map(pane).collect()
}

/// The system bars' background over the windows, when glass is on.
pub(crate) fn draw_panes(f: &mut GlesFrame<'_, '_>, glass: Option<(&WindowGlass, &WallBlur)>, panes: &[BarPane], size: (i32, i32)) -> Result<(), Error> {
    let Some((program, wall)) = glass else { return Ok(()) };
    for p in panes {
        program.draw(f, wall, size, &p.pane)?;
    }
    Ok(())
}

/// Panes in a picture `k` times the size.
pub(crate) fn draw_panes_scaled(f: &mut GlesFrame<'_, '_>, glass: (&WindowGlass, &WallBlur), panes: &[BarPane], size: (i32, i32), k: f64) -> Result<(), Error> {
    let small = ((size.0 as f64 * k).round() as i32, (size.1 as f64 * k).round() as i32);
    for p in panes {
        glass.0.draw(f, glass.1, small, &p.pane.scaled(k as f32))?;
    }
    Ok(())
}

/// A window's surfaces cut to its client area's rounded corners, in frame
/// pixels (`leafy_shell::decor::content_radii`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Clip {
    pub rect: [f32; 4],
    pub radii: [f32; 4],
    /// Corner exponent (`Glass::squircle`).
    pub smooth: f32,
    /// This colour of the picture becomes glass, `[3]` of it staying: for
    /// programs that cannot be see-through (Chromium).
    pub key: Option<[f32; 4]>,
}

impl Clip {
    /// `rect` logical (before the window's move offset), radii logical.
    pub(crate) fn new(rect: leafy_core::layout::Rect, radii: [f32; 4], smooth: f32, offset: (f32, f32), scale: f32, key: Option<[f32; 4]>) -> Option<Self> {
        (key.is_some() || radii.iter().any(|r| *r > 0.25)).then(|| Clip {
            rect: [(rect.x + offset.0) * scale, (rect.y + offset.1) * scale, rect.w * scale, rect.h * scale],
            radii: radii.map(|r| r * scale),
            smooth,
            key,
        })
    }

    /// From desktop pixels to an output's frame: `origin` is the output's
    /// corner in the desktop, `scale` its scale.
    pub(crate) fn to_output(self, origin: (f32, f32), scale: f32) -> Self {
        let [x, y, w, h] = self.rect;
        Clip { rect: [(x - origin.0) * scale, (y - origin.1) * scale, w * scale, h * scale], radii: self.radii.map(|r| r * scale), ..self }.whole()
    }

    /// On whole pixels, as the picture it cuts (and the glass's hole): half a
    /// pixel off took a half of the picture's last row, a pale line.
    pub(crate) fn whole(self) -> Self {
        Clip { rect: self.rect.map(f32::round), ..self }
    }

    /// The same clip moved by `(dx, dy)` frame pixels.
    pub(crate) fn shifted(self, dx: f32, dy: f32) -> Self {
        Clip { rect: [self.rect[0] + dx, self.rect[1] + dy, self.rect[2], self.rect[3]], ..self }
    }
}

/// A window's drop shadow in frame pixels (`decor::window_shadow`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Shadow {
    pub rect: [f32; 4],
    pub radius: f32,
    pub dy: f32,
    pub blur: f32,
    pub alpha: f32,
    pub smooth: f32,
}

impl Shadow {
    /// From the shell's (logical) shadow moved by `offset` (the window's
    /// open/move transform), faded by `alpha`, at `origin`/`scale`.
    pub(crate) fn from_shell(s: &leafy_shell::decor::WindowShadow, offset: (f32, f32), alpha: f32) -> Self {
        let r = s.rect;
        Shadow { rect: [r.x + offset.0, r.y + offset.1, r.w, r.h], radius: s.radius, dy: s.dy, blur: s.blur, alpha: s.alpha * alpha, smooth: s.smooth }
    }

    pub(crate) fn to_output(self, origin: (f32, f32), scale: f32) -> Self {
        let [x, y, w, h] = self.rect;
        Shadow {
            rect: [(x - origin.0) * scale, (y - origin.1) * scale, w * scale, h * scale],
            radius: self.radius * scale,
            dy: self.dy * scale,
            blur: self.blur * scale,
            alpha: self.alpha,
            smooth: self.smooth,
        }
    }
}

/// The pixel program that draws window shadows.
pub(crate) struct ShadowProgram {
    program: smithay::backend::renderer::gles::GlesPixelProgram,
}

impl ShadowProgram {
    pub(crate) fn new(renderer: &mut GlesRenderer) -> Result<Self, Error> {
        let program = renderer.compile_custom_pixel_shader(
            include_str!("../../../assets/shaders/window_shadow.frag"),
            &[
                UniformName::new("u_mx", UniformType::_3f),
                UniformName::new("u_my", UniformType::_3f),
                UniformName::new("u_rect", UniformType::_4f),
                UniformName::new("u_radius", UniformType::_1f),
                UniformName::new("u_dy", UniformType::_1f),
                UniformName::new("u_blur", UniformType::_1f),
                UniformName::new("u_a", UniformType::_1f),
                UniformName::new("u_n", UniformType::_1f),
            ],
        )?;
        Ok(Self { program })
    }

    pub(crate) fn draw(&self, f: &mut GlesFrame<'_, '_>, sh: &Shadow, size: (i32, i32), damage: Rectangle<i32, Physical>) -> Result<(), Error> {
        if sh.alpha <= 0.004 {
            return Ok(());
        }
        let [x, y, w, h] = sh.rect;
        let pad = sh.blur + sh.dy.abs();
        let x0 = (x - pad).floor().max(damage.loc.x as f32).max(0.0);
        let y0 = (y - pad).floor().max(damage.loc.y as f32).max(0.0);
        let x1 = (x + w + pad).ceil().min((damage.loc.x + damage.size.w) as f32).min(size.0 as f32);
        let y1 = (y + h + pad).ceil().min((damage.loc.y + damage.size.h) as f32).min(size.1 as f32);
        if x1 <= x0 || y1 <= y0 {
            return Ok(());
        }
        let (mx, my) = frag_to_frame(f, size);
        let dst = Rectangle::<i32, Physical>::new((x0 as i32, y0 as i32).into(), ((x1 - x0) as i32, (y1 - y0) as i32).into());
        let bsize = Size::<i32, Buffer>::from((dst.size.w, dst.size.h));
        f.render_pixel_shader_to(
            &self.program,
            Rectangle::from_size((dst.size.w as f64, dst.size.h as f64).into()),
            dst,
            bsize,
            Some(&[Rectangle::from_size(dst.size)]),
            1.0,
            &[
                Uniform::new("u_mx", (mx[0], mx[1], mx[2])),
                Uniform::new("u_my", (my[0], my[1], my[2])),
                Uniform::new("u_rect", (x, y, w, h)),
                Uniform::new("u_radius", sh.radius),
                Uniform::new("u_dy", sh.dy),
                Uniform::new("u_blur", sh.blur),
                Uniform::new("u_a", sh.alpha),
                Uniform::new("u_n", sh.smooth),
            ],
        )?;
        Ok(())
    }
}

/// The texture program that cuts surfaces round.
pub(crate) struct ClipProgram {
    program: GlesTexProgram,
}

impl ClipProgram {
    pub(crate) fn new(renderer: &mut GlesRenderer) -> Result<Self, Error> {
        let program = renderer.compile_custom_texture_shader(
            include_str!("../../../assets/shaders/clip.frag"),
            &[
                UniformName::new("u_mx", UniformType::_3f),
                UniformName::new("u_my", UniformType::_3f),
                UniformName::new("u_rect", UniformType::_4f),
                UniformName::new("u_r", UniformType::_4f),
                UniformName::new("u_n", UniformType::_1f),
                UniformName::new("u_key", UniformType::_4f),
            ],
        )?;
        Ok(Self { program })
    }

    /// Draw `elements` cut to `clip` (frame of `size` pixels).
    pub(crate) fn draw<E: smithay::backend::renderer::element::RenderElement<GlesRenderer>>(
        &self,
        f: &mut GlesFrame<'_, '_>,
        scale: f64,
        elements: &[E],
        clip: &Clip,
        size: (i32, i32),
        damage: Rectangle<i32, Physical>,
    ) -> Result<(), Error> {
        let (mx, my) = frag_to_frame(f, size);
        let [x, y, w, h] = clip.rect;
        let r = clip.radii;
        let k = clip.key.unwrap_or([0.0, 0.0, 0.0, 1.0]);
        f.override_default_tex_program(
            self.program.clone(),
            vec![
                Uniform::new("u_mx", (mx[0], mx[1], mx[2])),
                Uniform::new("u_my", (my[0], my[1], my[2])),
                Uniform::new("u_rect", (x, y, w, h)),
                Uniform::new("u_r", (r[0], r[1], r[2], r[3])),
                Uniform::new("u_n", clip.smooth),
                Uniform::new("u_key", (k[0], k[1], k[2], k[3])),
            ],
        );
        let drawn = draw_render_elements(f, scale, elements, &[damage]);
        f.clear_tex_program_override();
        drawn?;
        Ok(())
    }
}

/// Blurred wallpaper of one output.
#[derive(Default)]
pub(crate) struct WallBlur {
    chain: Option<crate::GlassBlur>,
    key: Option<String>,
    /// When a moving wallpaper was blurred last.
    at: Option<Instant>,
}

/// It is time to blur moving things again (`fps` 0: always).
pub(crate) fn due(at: Option<Instant>, fps: u32, now: Instant) -> bool {
    // A little early rather than a whole frame late.
    fps == 0 || at.is_none_or(|t| now.duration_since(t) + Duration::from_millis(3) >= Duration::from_secs(1) / fps)
}

/// A blur of what lies beneath each window (half size, like the wallpaper's).
#[derive(Default)]
pub(crate) struct Under {
    blurs: Vec<(WindowId, u64, Instant, WallBlur)>,
}

/// The windows of a frame as `draw_windows` takes them.
pub(crate) struct Windows<'a> {
    pub ids: &'a [Option<WindowId>],
    pub elements: &'a [WaylandSurfaceRenderElement<GlesRenderer>],
    pub ranges: &'a [Range<usize>],
    pub panes: &'a [Option<Pane>],
    pub clips: (Option<&'a ClipProgram>, &'a [Option<Clip>]),
    pub shadows: (Option<&'a ShadowProgram>, &'a [Option<Shadow>]),
    pub warps: (&'a crate::warp::Warps, &'a [crate::warp::Draw]),
    pub scale: f64,
    pub size: (i32, i32),
}

impl Under {
    pub(crate) fn clear(&mut self) {
        self.blurs.clear();
    }

    pub(crate) fn get(&self, id: WindowId) -> Option<&WallBlur> {
        self.blurs.iter().find(|b| b.0 == id).map(|b| &b.3)
    }

    /// Blur again what changed. `base` is the key of what the desktop is made
    /// of (`None`: it moves), `icons`: the desktop has some, `draw` paints it
    /// at half size. True when something had to wait for its turn.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn update<F>(
        &mut self,
        renderer: &mut GlesRenderer,
        (glass, wall): (&WindowGlass, &WallBlur),
        w: &Windows,
        fps: u32,
        base: Option<String>,
        icons: bool,
        bg: Color32F,
        draw: F,
    ) -> Result<bool, Error>
    where
        F: Fn(&mut GlesFrame<'_, '_>, f64, Rectangle<i32, Physical>) -> Result<(), Error>,
    {
        const K: f32 = 0.5;
        let now = Instant::now();
        let warp = |i: usize| w.warps.1.iter().find(|d| d.entry == i);
        // Where each entry is, frame pixels (a deformed one: anywhere).
        let place = |i: usize| -> Option<[f32; 4]> {
            if warp(i).is_some() {
                return Some([0.0, 0.0, w.size.0 as f32, w.size.1 as f32]);
            }
            if let Some(Some(p)) = w.panes.get(i) {
                return Some(p.outer);
            }
            let r = w.elements[w.ranges[i].clone()].iter().map(|e| e.geometry(w.scale.into())).reduce(|a, b| a.merge(b))?;
            Some([r.loc.x as f32, r.loc.y as f32, r.size.w as f32, r.size.h as f32])
        };
        let meet = |a: [f32; 4], b: [f32; 4]| a[0] < b[0] + b[2] && b[0] < a[0] + a[2] && a[1] < b[1] + b[3] && b[1] < a[1] + a[3];
        let mut seen = Vec::new();
        let mut waits = false;
        // From the bottom up: a window's glass shows in the ones above it.
        for i in (0..w.ranges.len()).rev() {
            let Some(Some(id)) = w.ids.get(i) else { continue };
            // A window drawn as a picture (moving) has no pane of its own here,
            // but its picture shows this blur too.
            let outer = match (w.panes.get(i), warp(i)) {
                (Some(Some(p)), _) => p.outer,
                (_, Some(_)) => [0.0, 0.0, w.size.0 as f32, w.size.1 as f32],
                _ => continue,
            };
            let below: Vec<usize> = (i + 1..w.ranges.len()).filter(|&j| place(j).is_some_and(|r| meet(r, outer))).collect();
            if below.is_empty() && !icons {
                continue;
            }
            seen.push(*id);
            let mut h = DefaultHasher::new();
            (&base, icons, w.size, w.scale.to_bits()).hash(&mut h);
            if base.is_none() || below.iter().any(|&j| warp(j).is_some()) {
                now.hash(&mut h);
            }
            for &j in &below {
                if let Some(Some(p)) = w.panes.get(j) {
                    (p.outer.map(f32::to_bits), p.alpha.to_bits(), p.glass.tint, p.glass.opacity.to_bits(), p.accent.0.map(f32::to_bits), p.accent.1.to_bits()).hash(&mut h);
                }
                if let Some(u) = w.ids.get(j).copied().flatten().and_then(|id| self.blurs.iter().find(|b| b.0 == id)) {
                    u.1.hash(&mut h);
                }
                for e in &w.elements[w.ranges[j].clone()] {
                    let g = e.geometry(w.scale.into());
                    (e.id(), format!("{:?}", e.current_commit()), g.loc.x, g.loc.y, g.size.w, g.size.h, e.alpha().to_bits()).hash(&mut h);
                }
            }
            let key = h.finish();
            let old = self.blurs.iter().position(|b| b.0 == *id);
            if let Some(o) = old {
                if self.blurs[o].1 == key {
                    continue;
                }
                if !due(Some(self.blurs[o].2), fps, now) {
                    waits = true;
                    continue;
                }
            }
            let mut blur = old.map(|o| self.blurs.swap_remove(o).3).unwrap_or_default();
            let half = ((w.size.0 / 2).max(1), (w.size.1 / 2).max(1));
            if blur.chain.as_ref().map(|c| (c.w, c.h)) != Some(half) {
                blur.chain = Some(match wall.chain.as_ref() {
                    Some(c) => c.sibling(renderer, half.0, half.1)?,
                    None => crate::GlassBlur::new(renderer, half.0, half.1)?,
                });
            }
            let chain = blur.chain.as_mut().ok_or("under blur missing")?;
            let damage = Rectangle::from_size(Size::from(half));
            chain.compose(renderer, bg, true, |f| {
                draw(f, K as f64, damage)?;
                for &j in below.iter().rev() {
                    if let Some(d) = warp(j) {
                        crate::warp::draw(f, w.warps.0, &d.scaled(K), half, damage)?;
                        continue;
                    }
                    if let (Some(program), Some(Some(sh))) = (w.shadows.0, w.shadows.1.get(j)) {
                        program.draw(f, &sh.to_output((0.0, 0.0), K), half, damage)?;
                    }
                    if let Some(Some(p)) = w.panes.get(j) {
                        let behind = w.ids.get(j).copied().flatten().and_then(|id| self.get(id)).unwrap_or(wall);
                        glass.draw(f, behind, half, &p.scaled(K))?;
                    }
                    let els: Vec<_> = w.elements[w.ranges[j].clone()].iter().map(|e| RescaleRenderElement::from_element(e, (0, 0).into(), K as f64)).collect();
                    match (w.clips.0, w.clips.1.get(j).copied().flatten()) {
                        (Some(program), Some(clip)) => program.draw(f, w.scale, &els, &clip.to_output((0.0, 0.0), K), half, damage)?,
                        _ => {
                            draw_render_elements(f, w.scale, &els, &[damage])?;
                        }
                    }
                }
                Ok(())
            })?;
            self.blurs.push((*id, key, now, blur));
        }
        self.blurs.retain(|b| seen.contains(&b.0));
        Ok(waits)
    }
}

impl WallBlur {
    /// Blur the wallpaper again if `key` changed (`None`: animated, so every
    /// frame). `draw` paints the wallpaper at the given scale.
    pub(crate) fn update<F>(
        &mut self,
        renderer: &mut GlesRenderer,
        size: (i32, i32),
        key: Option<String>,
        fps: u32,
        bg: Color32F,
        draw: F,
    ) -> Result<(), Error>
    where
        F: FnOnce(&mut GlesFrame<'_, '_>, f64, Rectangle<i32, Physical>) -> Result<(), Error>,
    {
        let half = ((size.0 / 2).max(1), (size.1 / 2).max(1));
        if self.chain.as_ref().map(|c| (c.w, c.h)) != Some(half) {
            self.chain = Some(crate::GlassBlur::new(renderer, half.0, half.1)?);
            self.key = None;
            self.at = None;
        }
        let now = Instant::now();
        if (key.is_some() && key == self.key) || (key.is_none() && self.key.is_none() && !due(self.at, fps, now)) {
            return Ok(());
        }
        self.at = Some(now);
        let chain = self.chain.as_mut().ok_or("wall blur missing")?;
        let damage = Rectangle::from_size(Size::from(half));
        chain.compose(renderer, bg, true, |f| draw(f, 0.5, damage))?;
        self.key = key;
        Ok(())
    }
}

impl WindowGlass {
    pub(crate) fn new(renderer: &mut GlesRenderer) -> Result<Self, Error> {
        let program = renderer.compile_custom_texture_shader(
            include_str!("../../../assets/shaders/window_glass.frag"),
            &[
                UniformName::new("u_rect", UniformType::_4f),
                UniformName::new("u_hole", UniformType::_4f),
                UniformName::new("u_radius", UniformType::_1f),
                UniformName::new("u_hole_r", UniformType::_4f),
                UniformName::new("u_n", UniformType::_1f),
                UniformName::new("u_mx", UniformType::_3f),
                UniformName::new("u_my", UniformType::_3f),
                UniformName::new("u_tint", UniformType::_4f),
                UniformName::new("u_adj", UniformType::_4f),
                UniformName::new("u_px", UniformType::_2f),
                UniformName::new("u_blur", UniformType::_2f),
                UniformName::new("u_border", UniformType::_1f),
                UniformName::new("u_refr", UniformType::_3f),
                UniformName::new("u_accent", UniformType::_4f),
                UniformName::new("u_accent_w", UniformType::_1f),
            ],
        )?;
        Ok(Self { program })
    }

    pub(crate) fn draw(&self, frame: &mut GlesFrame<'_, '_>, wall: &WallBlur, size: (i32, i32), pane: &Pane) -> Result<(), Error> {
        self.draw_shifted(frame, wall, size, size, pane, (0.0, 0.0))
    }

    /// `draw` into something other than the output frame (a deformed
    /// window's picture): `screen` is the output frame's size, where `pane`
    /// is and the blur lives; `target` the size of what is drawn into, whose
    /// corner sits at `shift` in the output frame.
    pub(crate) fn draw_shifted(
        &self,
        frame: &mut GlesFrame<'_, '_>,
        wall: &WallBlur,
        screen: (i32, i32),
        target: (i32, i32),
        pane: &Pane,
        shift: (f32, f32),
    ) -> Result<(), Error> {
        let (mx, my) = frag_to_frame(frame, target);
        let Some(chain) = wall.chain.as_ref() else { return Ok(()) };
        let g = pane.glass.sanitized();
        let alpha = (g.fade * pane.alpha).clamp(0.0, 1.0);
        if alpha <= 0.004 {
            return Ok(());
        }
        let [x, y, w, h] = pane.outer;
        // The blur only covers the screen: draw the part of the pane on it.
        let x0 = x.floor().max(0.0).max(shift.0.floor());
        let y0 = y.floor().max(0.0).max(shift.1.floor());
        let x1 = (x + w).ceil().min(screen.0 as f32).min(shift.0 + target.0 as f32);
        let y1 = (y + h).ceil().min(screen.1 as f32).min(shift.1 + target.1 as f32);
        if x1 <= x0 || y1 <= y0 {
            return Ok(());
        }
        let dst = Rectangle::<i32, Physical>::new(
            ((x0 - shift.0).round() as i32, (y0 - shift.1).round() as i32).into(),
            ((x1 - x0) as i32, (y1 - y0) as i32).into(),
        );
        let tex = chain.tex_d.size();
        let sx = tex.w as f64 / screen.0 as f64;
        let sy = tex.h as f64 / screen.1 as f64;
        let src = Rectangle::<f64, Buffer>::new(
            (x0 as f64 * sx, y0 as f64 * sy).into(),
            ((x1 - x0) as f64 * sx, (y1 - y0) as f64 * sy).into(),
        );
        // With a backdrop the panels cover the blur with `tint_strength ×
        // opacity` of their tint (`gpu_shell`); the same here.
        let coverage = (g.tint_strength * g.opacity).clamp(0.0, 1.0);
        let [hx, hy, hw, hh] = pane.hole;
        let uniforms = [
            Uniform::new("u_rect", (x - shift.0, y - shift.1, w, h)),
            Uniform::new("u_hole", (hx - shift.0, hy - shift.1, hw, hh)),
            Uniform::new("u_radius", pane.radius),
            Uniform::new("u_hole_r", (pane.hole_r[0], pane.hole_r[1], pane.hole_r[2], pane.hole_r[3])),
            Uniform::new("u_n", g.squircle.max(2.0)),
            Uniform::new("u_mx", (mx[0], mx[1], mx[2])),
            Uniform::new("u_my", (my[0], my[1], my[2])),
            Uniform::new(
                "u_tint",
                (g.tint[0] as f32 / 255.0, g.tint[1] as f32 / 255.0, g.tint[2] as f32 / 255.0, coverage),
            ),
            Uniform::new("u_adj", (g.saturation, g.contrast, g.brightness, g.noise)),
            Uniform::new("u_px", (1.0 / screen.0 as f32, 1.0 / screen.1 as f32)),
            Uniform::new("u_blur", (g.tap_radius(), g.taps())),
            // The glass rim slider (0 = off), as on every shell panel.
            Uniform::new("u_border", g.border.max(0.0)),
            // Refraction and colour refraction at the edges, as the panels.
            Uniform::new("u_refr", (g.refraction, g.dispersion, g.thickness)),
            Uniform::new("u_accent", (pane.accent.0[0], pane.accent.0[1], pane.accent.0[2], pane.accent.0[3])),
            Uniform::new("u_accent_w", pane.accent.1),
        ];
        frame.render_texture_from_to(
            &chain.tex_d,
            src,
            dst,
            &[Rectangle::from_size(dst.size)],
            &[],
            Transform::Normal,
            alpha,
            Some(&self.program),
            &uniforms,
        )?;
        Ok(())
    }
}

/// From `gl_FragCoord` (framebuffer pixels) to the frame's own pixels, where
/// elements are placed (`size` is the frame's size): the rows of a 2×3
/// affine map, read off the frame's projection. Shaders that clip by
/// position use it, so a rotated (or flipped) output clips in the right
/// place; on an upright output it is the identity.
pub(crate) fn frag_to_frame(frame: &GlesFrame<'_, '_>, size: (i32, i32)) -> ([f32; 3], [f32; 3]) {
    use smithay::backend::renderer::Frame as _;
    let p = frame.projection();
    let buf = frame.transformation().transform_size(Size::<i32, Physical>::from(size));
    frag_map(p, (buf.w as f32, buf.h as f32))
}

/// `frag_to_frame` for a projection (column-major) and framebuffer size.
fn frag_map(p: &[f32; 9], (bw, bh): (f32, f32)) -> ([f32; 3], [f32; 3]) {
    // gl_FragCoord = ((P·(x, y, 1)).xy + 1) / 2 · framebuffer size.
    let (a, b, c) = (0.5 * bw * p[0], 0.5 * bw * p[3], 0.5 * bw * (p[6] + 1.0));
    let (d, e, f) = (0.5 * bh * p[1], 0.5 * bh * p[4], 0.5 * bh * (p[7] + 1.0));
    let det = a * e - b * d;
    if det.abs() < 1e-12 {
        return ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0]);
    }
    let (ia, ib, id, ie) = (e / det, -b / det, -d / det, a / det);
    ([ia, ib, -(ia * c + ib * f)], [id, ie, -(id * c + ie * f)])
}

/// Elements laid out in frame pixels, into a picture `scale` times the size.
pub(crate) fn draw_scaled<E: smithay::backend::renderer::element::RenderElement<GlesRenderer>>(f: &mut GlesFrame<'_, '_>, scale: f64, damage: Rectangle<i32, Physical>, elements: &[E]) -> Result<(), Error> {
    let els: Vec<_> = elements.iter().map(|e| RescaleRenderElement::from_element(e, (0, 0).into(), scale)).collect();
    if !els.is_empty() {
        draw_render_elements(f, 1.0, &els, &[damage])?;
    }
    Ok(())
}

/// The wallpaper at `scale` (for the blur chain).
/// What the wallpaper under the windows is, for its blur: `None` while it
/// moves (then the pace of the blur decides), else the same picture has the
/// same name. `turn`: the picture of `WallCache`, with its effects.
pub(crate) fn wall_key(turn: Option<u64>, lives: bool, photo: Option<String>, motion: Option<&leafy_shell::walls::WallMotion>) -> Option<String> {
    match (turn, photo) {
        (Some(_), _) if lives => None,
        (Some(turn), _) => Some(format!("paper {turn}")),
        // (A photo that only sways or follows the pointer.)
        (None, Some(_)) if lives && motion.is_some() => None,
        (None, Some(p)) => Some(format!("{p} {motion:?}")),
        (None, None) => Some(String::from("plain")),
    }
}

pub(crate) fn draw_wallpaper(
    f: &mut GlesFrame<'_, '_>,
    scale: f64,
    damage: Rectangle<i32, Physical>,
    image: Option<&crate::wallfx::WallPicture>,
    shader: Option<&PixelShaderElement>,
) -> Result<(), Error> {
    if let Some(el) = image {
        draw_render_elements::<GlesRenderer, _, _>(f, scale, std::slice::from_ref(el), &[damage])?;
    } else if let Some(el) = shader {
        draw_render_elements::<GlesRenderer, _, _>(f, scale, std::slice::from_ref(el), &[damage])?;
    }
    Ok(())
}

/// Windows back to front, each over its glass. `elements` is front to back
/// (Smithay order); `ranges[i]` are the elements of `frames[i]`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_windows(
    f: &mut GlesFrame<'_, '_>,
    scale: f64,
    elements: &[WaylandSurfaceRenderElement<GlesRenderer>],
    ranges: &[Range<usize>],
    panes: &[Option<Pane>],
    glass: Option<(&WindowGlass, &WallBlur, &Under)>,
    ids: &[Option<WindowId>],
    warps: (&crate::warp::Warps, &[crate::warp::Draw]),
    clips: (Option<&ClipProgram>, &[Option<Clip>]),
    shadows: (Option<&ShadowProgram>, &[Option<Shadow>]),
    size: (i32, i32),
    damage: Rectangle<i32, Physical>,
) -> Result<(), Error> {
    let clipping = clips.0.is_some() && clips.1.iter().any(|c| c.is_some());
    let shading = shadows.0.is_some() && shadows.1.iter().any(|c| c.is_some());
    if glass.is_none() && warps.1.is_empty() && !clipping && !shading {
        draw_render_elements(f, scale, elements, &[damage])?;
        return Ok(());
    }
    for (i, range) in ranges.iter().enumerate().rev() {
        if let Some(d) = warps.1.iter().find(|d| d.entry == i) {
            crate::warp::draw(f, warps.0, d, size, damage)?;
            continue;
        }
        // Its shadow first: over the windows behind, under it.
        if let (Some(program), Some(Some(sh))) = (shadows.0, shadows.1.get(i)) {
            program.draw(f, sh, size, damage)?;
        }
        if let (Some((program, wall, under)), Some(Some(pane))) = (glass, panes.get(i)) {
            let wall = ids.get(i).copied().flatten().and_then(|id| under.get(id)).unwrap_or(wall);
            program.draw(f, wall, size, pane)?;
        }
        let els = &elements[range.clone()];
        if els.is_empty() {
            continue;
        }
        match (clips.0, clips.1.get(i).copied().flatten()) {
            (Some(program), Some(clip)) => program.draw(f, scale, els, &clip, size, damage)?,
            _ => {
                draw_render_elements(f, scale, els, &[damage])?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::frag_map;

    fn apply(m: &([f32; 3], [f32; 3]), x: f32, y: f32) -> (f32, f32) {
        (m.0[0] * x + m.0[1] * y + m.0[2], m.1[0] * x + m.1[1] * y + m.1[2])
    }

    #[test]
    fn upright_framebuffer_pixels_are_frame_pixels() {
        // Smithay's projection for an upright 800×600 frame: x → [-1, 1],
        // y down, with its 180° flip for GL.
        let (w, h) = (800.0f32, 600.0f32);
        let p = [2.0 / w, 0.0, 0.0, 0.0, 2.0 / h, 0.0, -1.0, -1.0, 1.0];
        let m = frag_map(&p, (w, h));
        let (x, y) = apply(&m, 100.0, 50.0);
        assert!((x - 100.0).abs() < 1e-3 && (y - 50.0).abs() < 1e-3, "{x},{y}");
    }

    #[test]
    fn a_quarter_turn_swaps_the_axes() {
        // Frame 600×800 drawn into a 800×600 buffer turned 90°: frame x
        // runs along buffer y.
        let p = [0.0, 2.0 / 600.0, 0.0, 2.0 / 800.0, 0.0, 0.0, -1.0, -1.0, 1.0];
        let m = frag_map(&p, (800.0, 600.0));
        let (x, y) = apply(&m, 400.0, 300.0);
        assert!((x - 300.0).abs() < 1e-3 && (y - 400.0).abs() < 1e-3, "{x},{y}");
    }
}
