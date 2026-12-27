//! The effects over the wallpaper as one element: a shader compiled for just
//! the chosen ones, compiled again when the choice changes.

use leafy_shell::Shell;
use smithay::backend::renderer::element::Kind;
use smithay::backend::renderer::element::texture::TextureRenderElement;
use smithay::backend::renderer::gles::element::{PixelShaderElement, TextureShaderElement};
use smithay::backend::renderer::gles::{GlesPixelProgram, GlesRenderer, GlesTexProgram, GlesTexture, Uniform, UniformName, UniformType};
use smithay::backend::allocator::Fourcc;
use smithay::backend::renderer::gles::GlesFrame;
use smithay::backend::renderer::utils::draw_render_elements;
use smithay::backend::renderer::{Bind, Color32F, Frame, Offscreen, Renderer};
use smithay::utils::{Buffer, Logical, Physical, Rectangle, Size, Transform};
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::time::{Duration, Instant};

#[derive(Default)]
pub(crate) struct WallFx {
    names: Vec<&'static str>,
    program: Option<GlesPixelProgram>,
    emoji: Option<Emoji>,
}

/// The emoji of the system's font in one texture, and the program that lets
/// them fly. Made when the effect is first chosen.
struct Emoji {
    /// None: no such font here; the drawn ones of `wallfx.glsl` stand in.
    kit: Option<(GlesTexProgram, smithay::backend::renderer::element::texture::TextureBuffer<GlesTexture>)>,
}

const EMOJI: [char; 12] = ['✨', '🌸', '💜', '⭐', '🎮', '🎵', '🍀', '🌙', '🫧', '🦋', '💫', '🌈'];

impl Emoji {
    fn new(renderer: &mut GlesRenderer) -> Emoji {
        let mut made = || -> Option<_> {
            let sheet = leafy_render::emoji::sheet(&EMOJI, 144)?;
            let uniforms = [
                UniformName::new("u_size", UniformType::_2f),
                UniformName::new("u_time", UniformType::_1f),
                UniformName::new("u_ptr", UniformType::_2f),
                UniformName::new("u_k", UniformType::_1f),
            ];
            let program = renderer
                .compile_custom_texture_shader(include_str!("../../../assets/shaders/wallemoji.frag"), &uniforms)
                .map_err(|e| eprintln!("leafyui: emoji on the wallpaper: {e}"))
                .ok()?;
            let size = (sheet.width as i32, sheet.height as i32);
            let texture = smithay::backend::renderer::element::texture::TextureBuffer::from_memory(
                renderer,
                &sheet.rgba,
                smithay::backend::allocator::Fourcc::Abgr8888,
                size,
                false,
                1,
                smithay::utils::Transform::Normal,
                None,
            )
            .ok()?;
            Some((program, texture))
        };
        Emoji { kit: made() }
    }
}

smithay::render_elements! {
    /// One layer of effects.
    pub WallFxLayer<=GlesRenderer>;
    Drawn=PixelShaderElement,
    Emoji=TextureShaderElement,
}

impl WallFx {
    /// What to draw right over the wallpaper of an output `size` px big;
    /// nothing when none is chosen or it should rest.
    pub fn elements(&mut self, renderer: &mut GlesRenderer, shell: &Shell, size: (i32, i32)) -> Vec<WallFxLayer> {
        let mut names = shell.wall_fx();
        let mut out = Vec::new();
        if names.contains(&"emoji") {
            let kit = self.emoji.get_or_insert_with(|| Emoji::new(renderer));
            if let Some((program, texture)) = &kit.kit {
                names.retain(|n| *n != "emoji");
                let m = &shell.wall_motion;
                let wide = size.0 as f32 / size.1.max(1) as f32 * 1080.0;
                let whole = smithay::utils::Rectangle::<f64, Logical>::from_size((576.0, 432.0).into());
                let picture = TextureRenderElement::from_texture_buffer((0.0, 0.0), texture, None, Some(whole), Some(Size::from(size)), Kind::Unspecified);
                out.push(WallFxLayer::Emoji(TextureShaderElement::new(
                    picture,
                    program.clone(),
                    vec![
                        Uniform::new("u_size", (size.0 as f32, size.1 as f32)),
                        Uniform::new("u_time", m.time),
                        Uniform::new("u_ptr", (m.tail[1].0 * wide, m.tail[1].1 * 1080.0)),
                        Uniform::new("u_k", (shell.config.wallpaper.intensity / 0.55).clamp(0.0, 1.2)),
                    ],
                )));
            }
        } else {
            self.emoji = None;
        }
        out.extend(self.drawn(renderer, shell, size, names).map(WallFxLayer::Drawn));
        out
    }

    fn drawn(&mut self, renderer: &mut GlesRenderer, shell: &Shell, size: (i32, i32), names: Vec<&'static str>) -> Option<PixelShaderElement> {
        if names.is_empty() {
            return None;
        }
        if names != self.names {
            let uniforms = [
                UniformName::new("u_time", UniformType::_1f),
                UniformName::new("u_ptr", UniformType::_2f),
                UniformName::new("u_tail0", UniformType::_4f),
                UniformName::new("u_tail1", UniformType::_4f),
                UniformName::new("u_acc", UniformType::_3f),
                UniformName::new("u_acc2", UniformType::_3f),
                UniformName::new("u_ink", UniformType::_3f),
                UniformName::new("u_lo", UniformType::_4f),
                UniformName::new("u_hi", UniformType::_4f),
                UniformName::new("u_k", UniformType::_1f),
                UniformName::new("u_clock", UniformType::_4f),
                UniformName::new("u_beat", UniformType::_1f),
            ];
            self.program = renderer
                .compile_custom_pixel_shader(leafy_core::wallfx::shader(&names), &uniforms)
                .map_err(|e| eprintln!("leafyui: wallpaper effect {names:?}: {e}"))
                .ok();
            self.names = names;
        }
        let program = self.program.clone()?;
        let m = &shell.wall_motion;
        let r = &shell.theme.roles;
        let wall = &shell.config.wallpaper;
        let rgb = |c: leafy_core::Color| (c.r as f32 / 255.0, c.g as f32 / 255.0, c.b as f32 / 255.0);
        // The effects live on the photo, not on the theme's surfaces: their
        // "ink" is light in both modes.
        let ink = if r.on_surface.luminance() > 0.4 { r.on_surface } else { leafy_core::Color::WHITE };
        // Place in the shader's units: 1080 to a screen's height.
        let wide = size.0 as f32 / size.1.max(1) as f32 * 1080.0;
        let at = |i: usize| (m.tail[i].0 * wide, m.tail[i].1 * 1080.0);
        let (t1, t2, t3, t4, b) = (at(1), at(2), at(3), at(4), m.bands);
        let (h, min) = (shell.dt.hour as f32, shell.dt.minute as f32);
        let clock = ((h / 10.0).floor(), h % 10.0, (min / 10.0).floor(), min % 10.0);
        let area = Rectangle::<i32, Logical>::from_size(Size::from(size));
        Some(PixelShaderElement::new(
            program,
            area,
            None,
            1.0,
            vec![
                Uniform::new("u_clock", clock),
                Uniform::new("u_beat", m.hit),
                Uniform::new("u_time", m.time),
                Uniform::new("u_ptr", at(0)),
                Uniform::new("u_tail0", (t1.0, t1.1, t2.0, t2.1)),
                Uniform::new("u_tail1", (t3.0, t3.1, t4.0, t4.1)),
                Uniform::new("u_acc", rgb(r.primary)),
                Uniform::new("u_acc2", rgb(r.tertiary)),
                Uniform::new("u_ink", rgb(ink)),
                Uniform::new("u_lo", (b[0], b[1], b[2], b[3])),
                Uniform::new("u_hi", (b[4], b[5], b[6], b[7])),
                Uniform::new("u_k", (wall.intensity / 0.55 * (1.0 + 0.5 * m.hit)).clamp(0.0, 1.8)),
            ],
            Kind::Unspecified,
        ))
    }
}

smithay::render_elements! {
    /// The wallpaper as it is, or drawn through a look.
    pub WallPicture<=GlesRenderer>;
    Plain=TextureRenderElement<GlesTexture>,
    Look=TextureShaderElement,
}

/// The chosen look's program (`leafy_core::wallfx::LOOKS`).
#[derive(Default)]
pub(crate) struct WallLook {
    name: &'static str,
    program: Option<GlesTexProgram>,
}

impl WallLook {
    pub fn wrap(&mut self, renderer: &mut GlesRenderer, shell: &Shell, picture: TextureRenderElement<GlesTexture>, size: (i32, i32)) -> WallPicture {
        let Some(name) = leafy_core::wallfx::look(&shell.config.wall.look) else { return WallPicture::Plain(picture) };
        if name != self.name {
            let uniforms = [
                UniformName::new("u_size", UniformType::_2f),
                UniformName::new("u_crop", UniformType::_4f),
                UniformName::new("u_time", UniformType::_1f),
                UniformName::new("u_ptr", UniformType::_2f),
                UniformName::new("u_slow", UniformType::_2f),
                UniformName::new("u_acc", UniformType::_3f),
                UniformName::new("u_lo", UniformType::_4f),
                UniformName::new("u_hi", UniformType::_4f),
                UniformName::new("u_beat", UniformType::_1f),
                UniformName::new("u_k", UniformType::_1f),
            ];
            self.program = renderer
                .compile_custom_texture_shader(leafy_core::wallfx::look_shader(name), &uniforms)
                .map_err(|e| eprintln!("leafyui: wallpaper look {name}: {e}"))
                .ok();
            self.name = name;
        }
        let Some(program) = self.program.clone() else { return WallPicture::Plain(picture) };
        let m = &shell.wall_motion;
        // The part of the picture on the screen, 0..1 of it.
        let crop = if leafy_shell::walls::moves(&shell.config.wall) {
            let full = (crate::wall_size(size.0, true) as f64, crate::wall_size(size.1, true) as f64);
            let (x, y, w, h) = m.crop(full.0, full.1);
            ((x / full.0) as f32, (y / full.1) as f32, (w / full.0) as f32, (h / full.1) as f32)
        } else {
            (0.0, 0.0, 1.0, 1.0)
        };
        let wide = size.0 as f32 / size.1.max(1) as f32 * 1080.0;
        let at = |p: (f32, f32)| (p.0 * wide, p.1 * 1080.0);
        let a = shell.theme.roles.primary;
        let b = m.bands;
        WallPicture::Look(TextureShaderElement::new(
            picture,
            program,
            vec![
                Uniform::new("u_size", (size.0 as f32, size.1 as f32)),
                Uniform::new("u_crop", crop),
                Uniform::new("u_time", m.time),
                Uniform::new("u_ptr", at(m.tail[1])),
                Uniform::new("u_slow", at(m.tail[3])),
                Uniform::new("u_acc", (a.r as f32 / 255.0, a.g as f32 / 255.0, a.b as f32 / 255.0)),
                Uniform::new("u_lo", (b[0], b[1], b[2], b[3])),
                Uniform::new("u_hi", (b[4], b[5], b[6], b[7])),
                Uniform::new("u_beat", m.hit),
                Uniform::new("u_k", (shell.config.wallpaper.intensity / 0.55).clamp(0.0, 1.0)),
            ],
        ))
    }
}

/// The wallpaper with its look and effects, finished, in a texture. They move
/// at a pace of their own: a page being scrolled or a window sliding is drawn
/// 60 times a second, and used to work all of them out just as often.
#[derive(Default)]
pub(crate) struct WallCache {
    tex: Option<GlesTexture>,
    size: (i32, i32),
    key: u64,
    motion: Option<leafy_shell::walls::WallMotion>,
    at: Option<Instant>,
    /// The windows' last change: while they draw, the wallpaper gives way.
    commits: (u64, Option<Instant>),
    /// Grows with every picture made.
    turn: u64,
}

/// What the wallpaper is made of this frame.
pub(crate) struct WallParts<'a> {
    pub image: Option<&'a WallPicture>,
    pub shader: Option<&'a PixelShaderElement>,
    pub fx: &'a [WallFxLayer],
}

impl WallParts<'_> {
    fn paint(&self, f: &mut GlesFrame<'_, '_>, damage: Rectangle<i32, Physical>) -> Result<(), Box<dyn std::error::Error>> {
        crate::window_glass::draw_wallpaper(f, 1.0, damage, self.image, self.shader)?;
        if !self.fx.is_empty() {
            draw_render_elements::<GlesRenderer, _, _>(f, 1.0, self.fx, &[damage])?;
        }
        Ok(())
    }
}

impl WallCache {
    const CALM: Duration = Duration::from_millis(30);
    const BUSY: Duration = Duration::from_millis(48);

    /// Bring it up to date when it is time. A plain photo needs none of
    /// this: it is one picture already. Returns the number of the picture
    /// that will be drawn, `None` when there is no such picture.
    pub(crate) fn update(&mut self, renderer: &mut GlesRenderer, shell: &Shell, stamp: Option<String>, commits: u64, size: (i32, i32), bg: Color32F, parts: &WallParts) -> Option<u64> {
        let costly = !parts.fx.is_empty() || parts.shader.is_some() || matches!(parts.image, Some(WallPicture::Look(_)));
        if !costly {
            *self = WallCache { turn: self.turn, ..Default::default() };
            return None;
        }
        let now = Instant::now();
        if self.commits.0 != commits {
            self.commits = (commits, Some(now));
        }
        let r = &shell.theme.roles;
        let mut h = DefaultHasher::new();
        format!("{stamp:?} {:?} {:?} {:?} {}", shell.config.wall, shell.config.wallpaper, (r.primary, r.tertiary, r.on_surface, r.surface), shell.dt.minute).hash(&mut h);
        (parts.fx.len(), parts.image.is_some()).hash(&mut h);
        let key = h.finish();
        let busy = shell.is_animating() || self.commits.1.is_some_and(|t| now.duration_since(t) < Duration::from_millis(150));
        let pace = if busy { Self::BUSY } else { Self::CALM };
        let moved = self.motion != Some(shell.wall_motion) || (parts.shader.is_some() && shell.wallpaper_interval().is_some());
        let fresh = self.tex.is_some() && self.size == size && self.key == key;
        if fresh && (!moved || self.at.is_some_and(|t| now.duration_since(t) < pace)) {
            return Some(self.turn);
        }
        if self.tex.is_none() || self.size != size {
            self.tex = renderer.create_buffer(Fourcc::Abgr8888, Size::from(size)).ok();
            self.size = size;
        }
        let tex = self.tex.as_mut()?;
        let damage = Rectangle::from_size(Size::from(size));
        let drawn = (|| -> Result<(), Box<dyn std::error::Error>> {
            let mut target = renderer.bind(tex)?;
            let mut f = renderer.render(&mut target, Size::from(size), Transform::Normal)?;
            f.clear(bg, &[damage])?;
            parts.paint(&mut f, damage)?;
            let _ = f.finish();
            Ok(())
        })();
        if let Err(err) = drawn {
            eprintln!("leafyui: wallpaper: {err}");
            self.tex = None;
            return None;
        }
        (self.key, self.motion, self.at) = (key, Some(shell.wall_motion), Some(now));
        self.turn += 1;
        Some(self.turn)
    }

    /// The finished picture into `to`, for the blur under windows: the same
    /// movement and effects as on the desktop. False when there is none.
    pub(crate) fn draw_small(&self, f: &mut GlesFrame<'_, '_>, to: Rectangle<i32, Physical>) -> Result<bool, smithay::backend::renderer::gles::GlesError> {
        let Some(tex) = &self.tex else { return Ok(false) };
        let src = Rectangle::<f64, Buffer>::from_size((self.size.0 as f64, self.size.1 as f64).into());
        f.render_texture_from_to(tex, src, to, &[to], &[], Transform::Normal, 1.0, None, &[])?;
        Ok(true)
    }

    /// The finished picture, or its parts when there is none.
    pub(crate) fn draw(&self, f: &mut GlesFrame<'_, '_>, damage: Rectangle<i32, Physical>, parts: &WallParts) -> Result<(), Box<dyn std::error::Error>> {
        let Some(tex) = &self.tex else { return parts.paint(f, damage) };
        let src = Rectangle::<f64, Buffer>::from_size((self.size.0 as f64, self.size.1 as f64).into());
        f.render_texture_from_to(tex, src, damage, &[damage], &[], Transform::Normal, 1.0, None, &[])?;
        Ok(())
    }
}
