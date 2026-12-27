//! Live window pictures in the tablet recents cards.
//!
//! The shell lays the cards out (`leafy_shell::recents`) and hands over one
//! [`Thumb`] per card; here each window's surface tree is drawn scaled into
//! it, over an opaque backing, clipped to the card's rounded corners by a
//! texture shader that replaces Smithay's default one while the window's
//! surfaces are drawn. Drawn after the shell scene, so the pictures sit on
//! the cards. Nothing is copied: the client buffers are sampled directly.

use leafy_core::layout::Rect;
use leafy_shell::recents::Thumb;
use smithay::backend::renderer::element::surface::{render_elements_from_surface_tree, WaylandSurfaceRenderElement};
use smithay::backend::renderer::element::Kind;
use smithay::backend::renderer::gles::{GlesFrame, GlesPixelProgram, GlesRenderer, GlesTexProgram, Uniform, UniformName, UniformType};
use smithay::backend::renderer::utils::draw_render_elements;
use smithay::utils::{Buffer, Physical, Rectangle, Size};

type Error = Box<dyn std::error::Error>;

pub(crate) struct ThumbPrograms {
    tex: GlesTexProgram,
    fill: GlesPixelProgram,
}

impl ThumbPrograms {
    pub(crate) fn new(renderer: &mut GlesRenderer) -> Result<Self, Error> {
        let clip = [
            UniformName::new("u_clip", UniformType::_4f),
            UniformName::new("u_radius", UniformType::_1f),
            UniformName::new("u_n", UniformType::_1f),
            UniformName::new("u_bounds", UniformType::_4f),
            UniformName::new("u_hole", UniformType::_4f),
            UniformName::new("u_hole_r", UniformType::_1f),
            UniformName::new("u_pill", UniformType::_4f),
            UniformName::new("u_mx", UniformType::_3f),
            UniformName::new("u_my", UniformType::_3f),
        ];
        let tex = renderer.compile_custom_texture_shader(include_str!("../../../assets/shaders/thumb.frag"), &clip)?;
        let mut fill_names = clip.to_vec();
        fill_names.push(UniformName::new("u_color", UniformType::_4f));
        let fill = renderer.compile_custom_pixel_shader(include_str!("../../../assets/shaders/thumb_fill.frag"), &fill_names)?;
        Ok(Self { tex, fill })
    }
}

/// One card: what the shell asked for and the window's surfaces, already
/// placed in it.
pub(crate) struct ThumbDraw {
    thumb: Thumb,
    /// Output scale × how much the window shrinks into the card.
    scale: f64,
    /// Corner exponent (`Glass::squircle`).
    smooth: f32,
    elements: Vec<WaylandSurfaceRenderElement<GlesRenderer>>,
}

impl crate::App {
    /// The shell's recents thumbnails as surface elements (empty when recents
    /// is closed).
    pub(crate) fn thumb_draws(&self, renderer: &mut GlesRenderer, out_scale: f64, origin: (i32, i32)) -> Vec<ThumbDraw> {
        let thumbs = self.shell.window_thumbs();
        let mut out = Vec::with_capacity(thumbs.len());
        let (ox, oy) = (origin.0 as f32, origin.1 as f32);
        let mv = |r: Rect| Rect::new(r.x - ox, r.y - oy, r.w, r.h);
        for t in thumbs {
            // Desktop coordinates → this output's.
            let t = &Thumb { rect: mv(t.rect), pic: mv(t.pic), clip: mv(t.clip), bounds: mv(t.bounds), hole: (if t.hole.0.w > 0.0 { mv(t.hole.0) } else { t.hole.0 }, t.hole.1), pill: (mv(t.pill.0), t.pill.1), ..*t };
            let Some(surface) = self.surface_of_window(t.id) else { continue };
            let Some(geometry) = crate::clients::client_geometry(surface) else { continue };
            if geometry.size.w <= 0 || t.rect.w <= 0.5 {
                continue;
            }
            // The client area fills `rect`; the surface's own origin sits
            // `geometry.loc` (shadows, CSD) further out.
            let k = t.rect.w as f64 / geometry.size.w as f64;
            let scale = out_scale * k;
            let x = (t.rect.x as f64 - geometry.loc.x as f64 * k) * out_scale;
            let y = (t.rect.y as f64 - geometry.loc.y as f64 * k) * out_scale;
            let elements = render_elements_from_surface_tree(
                renderer,
                surface,
                (x.round() as i32, y.round() as i32),
                scale,
                t.alpha.clamp(0.0, 1.0),
                Kind::Unspecified,
            );
            out.push(ThumbDraw { thumb: *t, scale, smooth: self.shell.config.glass.squircle.max(2.0), elements });
        }
        out
    }
}

fn px(r: Rect, s: f32) -> (f32, f32, f32, f32) {
    (r.x * s, r.y * s, r.w * s, r.h * s)
}

impl ThumbPrograms {
    /// Preview check (`LEAFY_GPU_THUMB_TEST=1`): `tex` drawn into `dst`
    /// through the thumbnail shader, clipped to `clip` rounded by `radius`.
    pub(crate) fn selftest(
        &self,
        f: &mut GlesFrame<'_, '_>,
        tex: &smithay::backend::renderer::gles::GlesTexture,
        src: Rectangle<f64, Buffer>,
        dst: Rectangle<i32, Physical>,
        clip: Rect,
        radius: f32,
    ) -> Result<(), Error> {
        f.override_default_tex_program(
            self.tex.clone(),
            vec![
                Uniform::new("u_clip", px(clip, 1.0)),
                Uniform::new("u_radius", radius),
                Uniform::new("u_n", 2.0f32),
                Uniform::new("u_bounds", (-1.0e5f32, -1.0e5f32, 2.0e5f32, 2.0e5f32)),
                Uniform::new("u_hole", (0.0f32, 0.0f32, 0.0f32, 0.0f32)),
                Uniform::new("u_hole_r", 0.0f32),
                Uniform::new("u_pill", (0.0f32, 0.0f32, 0.0f32, 0.0f32)),
                Uniform::new("u_mx", (1.0f32, 0.0f32, 0.0f32)),
                Uniform::new("u_my", (0.0f32, 1.0f32, 0.0f32)),
            ],
        );
        let r = smithay::backend::renderer::Frame::render_texture_from_to(
            f,
            tex,
            src,
            dst,
            &[Rectangle::from_size(dst.size)],
            &[],
            smithay::utils::Transform::Normal,
            1.0,
        );
        f.clear_tex_program_override();
        r?;
        Ok(())
    }
}

/// Draw the cards' pictures back to front, clipped to their cards' rounded
/// corners on any rotation (`frag_to_frame`).
pub(crate) fn draw(
    f: &mut GlesFrame<'_, '_>,
    programs: &ThumbPrograms,
    draws: &[ThumbDraw],
    glass: Option<(&crate::window_glass::WindowGlass, &crate::window_glass::WallBlur)>,
    out_scale: f64,
    size: (i32, i32),
    damage: Rectangle<i32, Physical>,
) -> Result<(), Error> {
    if draws.is_empty() {
        return Ok(());
    }
    let s = out_scale as f32;
    let (mx, my) = crate::window_glass::frag_to_frame(f, size);
    let (mx, my) = ((mx[0], mx[1], mx[2]), (my[0], my[1], my[2]));
    for d in draws {
        let t = &d.thumb;
        let (clip_rect, radius, bounds) = (px(t.clip, s), t.radius * s, px(t.bounds, s));
        // Backing: the picture's area inside the visible strip.
        let x0 = (t.pic.x.max(t.bounds.x) * s).floor().max(0.0);
        let y0 = (t.pic.y.max(t.bounds.y) * s).floor().max(0.0);
        let x1 = (t.pic.right().min(t.bounds.right()) * s).ceil().min(size.0 as f32);
        let y1 = (t.pic.bottom().min(t.bounds.bottom()) * s).ceil().min(size.1 as f32);
        // The window's glass, as under the window itself.
        let glassed = match (glass, t.glass) {
            (Some((program, wall)), Some(g)) if x1 > x0 && y1 > y0 => {
                let pane = crate::window_glass::Pane {
                    outer: [t.clip.x * s, t.clip.y * s, t.clip.w * s, t.clip.h * s],
                    hole: [t.pill.0.x * s, t.pill.0.y * s, t.pill.0.w * s, t.pill.0.h * s],
                    radius: t.radius * s,
                    hole_r: [t.pill.1 * s; 4],
                    glass: g,
                    alpha: t.alpha.clamp(0.0, 1.0),
                    accent: ([0.0; 4], 0.0),
                };
                program.draw(f, wall, size, &pane)?;
                true
            }
            _ => false,
        };
        if !glassed && x1 > x0 && y1 > y0 && t.backing.a > 0 {
            let dst = Rectangle::<i32, Physical>::new((x0 as i32, y0 as i32).into(), ((x1 - x0) as i32, (y1 - y0) as i32).into());
            let c = t.backing;
            f.render_pixel_shader_to(
                &programs.fill,
                Rectangle::<f64, Buffer>::from_size((dst.size.w as f64, dst.size.h as f64).into()),
                dst,
                Size::<i32, Buffer>::from((dst.size.w, dst.size.h)),
                Some(&[Rectangle::from_size(dst.size)]),
                t.alpha.clamp(0.0, 1.0),
                &[
                    Uniform::new("u_clip", clip_rect),
                    Uniform::new("u_radius", radius),
                    Uniform::new("u_n", d.smooth),
                    Uniform::new("u_bounds", bounds),
                    Uniform::new("u_hole", px(t.hole.0, s)),
                    Uniform::new("u_hole_r", t.hole.1 * s),
                    Uniform::new("u_pill", px(t.pill.0, s)),
                    Uniform::new("u_mx", mx),
                    Uniform::new("u_my", my),
                    Uniform::new("u_color", (c.r as f32 / 255.0, c.g as f32 / 255.0, c.b as f32 / 255.0, c.a as f32 / 255.0)),
                ],
            )?;
        }
        if d.elements.is_empty() {
            continue;
        }
        f.override_default_tex_program(
            programs.tex.clone(),
            vec![
                Uniform::new("u_clip", clip_rect),
                Uniform::new("u_radius", radius),
                Uniform::new("u_n", d.smooth),
                Uniform::new("u_bounds", bounds),
                    Uniform::new("u_hole", px(t.hole.0, s)),
                    Uniform::new("u_hole_r", t.hole.1 * s),
                    Uniform::new("u_pill", px(t.pill.0, s)),
                Uniform::new("u_mx", mx),
                Uniform::new("u_my", my),
            ],
        );
        let drawn = draw_render_elements(f, d.scale, &d.elements, &[damage]);
        f.clear_tex_program_override();
        drawn?;
    }
    Ok(())
}
