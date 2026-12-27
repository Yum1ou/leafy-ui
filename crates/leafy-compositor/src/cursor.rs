//! The pointer: LeafyUI's own set (drawn like Glitter's, in the theme's
//! colours, any size: `leafy_render::cursor`), a flat PNG the user brought,
//! or the system XCursor theme. Shake the mouse and it grows for a moment
//! (Glitter's `CursorShake.qml`, here animated); moving fast leaves an
//! optional motion blur. Both backends draw it through `cursor_elements`.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use leafy_render::cursor::{self as shapes, ArrowStyle, Shape};
use smithay::backend::allocator::Fourcc;
use smithay::backend::renderer::element::memory::{MemoryRenderBuffer, MemoryRenderBufferRenderElement};
use smithay::backend::renderer::element::Kind;
use smithay::backend::renderer::gles::GlesRenderer;
use smithay::input::pointer::CursorIcon;
use smithay::utils::Transform;

use crate::App;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Source {
    Builtin(ArrowStyle),
    /// The user's PNG (a hash of its path and time), for the arrow.
    Custom(u64),
    System,
}

/// Everything that changes the pixels; the buffer is rebuilt when it changes.
#[derive(Clone, Copy, PartialEq)]
pub struct CursorKey {
    pub fill: leafy_core::Color,
    pub outline: leafy_core::Color,
    pub source: Source,
    /// Size on screen in physical px.
    pub size: u32,
    pub shape: CursorIcon,
    /// Frame of the busy spinner.
    pub frame: u32,
}

pub struct CursorImage {
    pub key: CursorKey,
    pub buffer: MemoryRenderBuffer,
    /// Hotspot in drawn pixels.
    pub hot: (f64, f64),
    /// Drawn size (a system cursor is scaled to the size asked for).
    pub draw: (i32, i32),
}

/// Shake detection and the grow animation, plus the motion-blur samples.
pub struct CursorFx {
    last: Option<(f64, f64)>,
    dir: (i8, i8),
    run: (f64, f64),
    flips: VecDeque<Instant>,
    /// Shaken: stays big until then.
    big_until: Option<Instant>,
    /// Current size factor (1 = normal), eased toward the target.
    factor: f32,
    ticked: Option<Instant>,
    pub trail: VecDeque<(f64, f64, Instant)>,
    /// The user's PNG, decoded once: (path, time, picture).
    custom: Option<(String, std::time::SystemTime, Option<leafy_render::png::Image>)>,
}

impl Default for CursorFx {
    fn default() -> Self {
        Self {
            last: None,
            dir: (0, 0),
            run: (0.0, 0.0),
            flips: VecDeque::new(),
            big_until: None,
            factor: 1.0,
            ticked: None,
            trail: VecDeque::new(),
            custom: None,
        }
    }
}

/// How long the pointer stays big after the last shake.
const HOLD: Duration = Duration::from_millis(900);
const WINDOW: Duration = Duration::from_millis(800);

impl CursorFx {
    /// The pointer moved (logical px). `flips`: direction changes in 0.8 s
    /// that count as a shake; 0 = shaking is off.
    pub fn motion(&mut self, x: f64, y: f64, now: Instant, flips: u32) {
        if flips == 0 {
            self.last = None;
            return;
        }
        let Some((px, py)) = self.last.replace((x, y)) else { return };
        let (dx, dy) = (x - px, y - py);
        // The path between turns must be long enough (Glitter: grows with
        // the sensitivity), so jitter is no shake.
        let seg_min = 10.0 + flips as f64 * 3.6;
        let turn = |d: f64, dir: &mut i8, run: &mut f64| {
            if d.abs() < 2.0 {
                return false;
            }
            let s = if d > 0.0 { 1 } else { -1 };
            if s == *dir {
                *run += d.abs();
                false
            } else {
                let counted = *run >= seg_min;
                *dir = s;
                *run = d.abs();
                counted
            }
        };
        let (mut dir_x, mut dir_y) = self.dir;
        let (mut run_x, mut run_y) = self.run;
        if turn(dx, &mut dir_x, &mut run_x) {
            self.flips.push_back(now);
        }
        if turn(dy, &mut dir_y, &mut run_y) {
            self.flips.push_back(now);
        }
        self.dir = (dir_x, dir_y);
        self.run = (run_x, run_y);
        while self.flips.front().is_some_and(|t| now.duration_since(*t) > WINDOW) {
            self.flips.pop_front();
        }
        if self.flips.len() >= flips as usize {
            self.flips.clear();
            self.big_until = Some(now + HOLD);
        } else if self.big_until.is_some() && self.flips.len() >= 2 {
            // Still shaking: stay big.
            self.big_until = Some(now + HOLD);
        }
    }

    /// The size factor for this frame (`big`: the shaken size over the
    /// normal one).
    pub fn factor(&mut self, now: Instant, big: f32) -> f32 {
        if self.big_until.is_some_and(|t| now >= t) {
            self.big_until = None;
        }
        let target = if self.big_until.is_some() { big.max(1.0) } else { 1.0 };
        let dt = self.ticked.map_or(0.0, |t| now.duration_since(t).as_secs_f32()).min(0.05);
        self.ticked = Some(now);
        // Grows quickly, shrinks back a little slower.
        let rate = if target > self.factor { 16.0 } else { 9.0 };
        self.factor += (target - self.factor) * (1.0 - (-rate * dt).exp());
        if (self.factor - target).abs() < 0.01 {
            self.factor = target;
        }
        self.factor
    }

    /// Frames are needed: growing, shrinking or waiting to shrink.
    pub fn is_moving(&self) -> bool {
        self.big_until.is_some() || (self.factor - 1.0).abs() > 0.001
    }
}

fn shape_of(icon: CursorIcon) -> Shape {
    use CursorIcon as C;
    match icon {
        C::Text | C::VerticalText => Shape::Text,
        C::Pointer => Shape::Hand,
        C::Grab => Shape::Grab,
        C::Grabbing => Shape::Grabbing,
        C::Crosshair | C::Cell => Shape::Crosshair,
        C::NResize | C::SResize | C::NsResize | C::RowResize => Shape::ResizeNs,
        C::EResize | C::WResize | C::EwResize | C::ColResize => Shape::ResizeEw,
        C::NeResize | C::SwResize | C::NeswResize => Shape::ResizeNesw,
        C::NwResize | C::SeResize | C::NwseResize => Shape::ResizeNwse,
        C::Move | C::AllScroll => Shape::Move,
        C::NotAllowed | C::NoDrop => Shape::NotAllowed,
        C::Help => Shape::Help,
        C::Wait => Shape::Wait,
        C::Progress => Shape::Progress,
        _ => Shape::Arrow,
    }
}

fn theme_name() -> String {
    if let Ok(name) = std::env::var("XCURSOR_THEME") {
        if !name.is_empty() {
            return name;
        }
    }
    let home = std::env::var("HOME").unwrap_or_default();
    for file in [format!("{home}/.config/gtk-3.0/settings.ini"), format!("{home}/.config/gtk-4.0/settings.ini")] {
        if let Ok(text) = std::fs::read_to_string(file) {
            for line in text.lines() {
                if let Some(v) = line.strip_prefix("gtk-cursor-theme-name") {
                    let v = v.trim_start_matches([' ', '=']).trim();
                    if !v.is_empty() {
                        return v.to_string();
                    }
                }
            }
        }
    }
    "default".into()
}

/// The theme's picture nearest `size` (the larger one when between, so it
/// is scaled down), as Argb8888, its nominal size and hotspot.
fn load_system(size: u32, shape: CursorIcon) -> Option<(Vec<u8>, (i32, i32), u32, (f64, f64))> {
    let theme = xcursor::CursorTheme::load(&theme_name());
    // The shape by its CSS name, then its legacy X11 names, then the arrow.
    let path = std::iter::once(shape.name())
        .chain(shape.alt_names().iter().copied())
        .find_map(|name| theme.load_icon(name))
        .or_else(|| theme.load_icon("left_ptr"))
        .or_else(|| theme.load_icon("default"))?;
    let data = std::fs::read(path).ok()?;
    let images = xcursor::parser::parse_xcursor(&data)?;
    let img = images
        .iter()
        .filter(|i| i.size >= size)
        .min_by_key(|i| i.size)
        .or_else(|| images.iter().max_by_key(|i| i.size))?;
    // `pixels_rgba` is premultiplied B,G,R,A in memory = Argb8888 (LE).
    Some((img.pixels_rgba.clone(), (img.width as i32, img.height as i32), img.size.max(1), (img.xhot as f64, img.yhot as f64)))
}

fn rgb(c: leafy_core::Color) -> [u8; 3] {
    [c.r, c.g, c.b]
}

pub fn build(key: CursorKey, custom: Option<&leafy_render::png::Image>) -> CursorImage {
    if key.source == Source::System {
        if let Some((pixels, dims, nominal, hot)) = load_system(key.size, key.shape) {
            let k = key.size as f64 / nominal as f64;
            return CursorImage {
                key,
                buffer: MemoryRenderBuffer::from_slice(&pixels, Fourcc::Argb8888, dims, 1, Transform::Normal, None),
                hot: (hot.0 * k, hot.1 * k),
                draw: (((dims.0 as f64) * k).round() as i32, ((dims.1 as f64) * k).round() as i32),
            };
        }
    }
    let shape = shape_of(key.shape);
    let style = match key.source {
        Source::Builtin(style) => style,
        _ => ArrowStyle::default(),
    };
    let pic = match (key.source, shape, custom) {
        (Source::Custom(_), Shape::Arrow, Some(img)) => shapes::from_image(img.width, img.height, &img.rgba, key.size, rgb(key.fill), rgb(key.outline), None),
        _ => shapes::draw(shape, style, key.size, rgb(key.fill), rgb(key.outline), key.frame),
    };
    let n = pic.size as i32;
    CursorImage {
        key,
        // Premultiplied R,G,B,A in memory = Abgr8888.
        buffer: MemoryRenderBuffer::from_slice(&pic.rgba, Fourcc::Abgr8888, (n, n), 1, Transform::Normal, None),
        hot: (pic.hot.0 as f64, pic.hot.1 as f64),
        draw: (n, n),
    }
}

/// The cursor for `key`, from `cache` when it was built before; the image it
/// replaces goes back into the cache (arrow, beam, hand, spinner frames…).
pub fn select(current: &mut Option<CursorImage>, cache: &mut Vec<CursorImage>, key: CursorKey, custom: Option<&leafy_render::png::Image>) {
    if current.as_ref().is_some_and(|c| c.key == key) {
        return;
    }
    let next = match cache.iter().position(|c| c.key == key) {
        Some(i) => cache.swap_remove(i),
        None => build(key, custom),
    };
    if let Some(old) = current.replace(next) {
        cache.push(old);
        if cache.len() > 32 {
            cache.remove(0);
        }
    }
}

impl App {
    /// The pointer moved: shake detection.
    pub(crate) fn cursor_motion(&mut self, x: f64, y: f64) {
        let cfg = &self.shell.config;
        let flips = if cfg.cursor_shake { cfg.cursor_shake_flips } else { 0 };
        self.cursor_fx.motion(x, y, Instant::now(), flips);
    }

    /// The user's PNG for the arrow, decoded once (again when the file
    /// changes); `None` when there is none or it cannot be read.
    fn custom_cursor(&mut self) -> Option<(u64, &leafy_render::png::Image)> {
        let path = self.shell.config.cursor_image.trim().to_string();
        if path.is_empty() {
            self.cursor_fx.custom = None;
            return None;
        }
        // `~/x.png` and paths relative to home work too.
        let path = match path.strip_prefix("~/") {
            Some(rest) => format!("{}/{rest}", std::env::var("HOME").unwrap_or_default()),
            None if !path.starts_with('/') => format!("{}/{path}", std::env::var("HOME").unwrap_or_default()),
            None => path,
        };
        let mtime = std::fs::metadata(&path).and_then(|m| m.modified()).ok()?;
        let fresh = self.cursor_fx.custom.as_ref().is_some_and(|(p, t, _)| *p == path && *t == mtime);
        if !fresh {
            let img = std::fs::read(&path).ok().and_then(|bytes| leafy_render::png::decode_png_limit(&bytes, 1024 * 1024, 1 << 24));
            if img.is_none() {
                eprintln!("leafyui: cursor image {path} cannot be read (PNG up to 1024 px)");
            }
            self.cursor_fx.custom = Some((path.clone(), mtime, img));
        }
        let (p, t, img) = self.cursor_fx.custom.as_ref()?;
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (p, t).hash(&mut h);
        img.as_ref().map(|img| (h.finish(), img))
    }

    /// The pointer for one output, at `pos` (physical px in that output's
    /// frame), `scale` its scale: the image, and the motion blur behind it.
    /// Sets `cursor_trail_live` while it needs more frames.
    pub(crate) fn cursor_elements(
        &mut self,
        renderer: &mut GlesRenderer,
        pos: (f64, f64),
        scale: f64,
        now: Instant,
    ) -> Vec<MemoryRenderBufferRenderElement<GlesRenderer>> {
        let cfg = &self.shell.config;
        let base = cfg.cursor_size.clamp(16, 64) as f32;
        let big = cfg.cursor_shake_size as f32 / base;
        let (system, style) = (cfg.cursor_system, ArrowStyle { notch: cfg.cursor_cutout, tail: cfg.cursor_stem });
        let (tail_on, strength) = (cfg.cursor_tail && cfg.cursor_blur > 0.01, cfg.cursor_blur as f64);
        let factor = self.cursor_fx.factor(now, big);
        // The app's shape only over the app; the shell's own surfaces get
        // the arrow.
        // Window edges show which way they resize.
        let edge = self.shell.pointer.and_then(|(x, y)| self.shell.resize_zone_at(x, y));
        let shape = if let Some(zone) = edge {
            use leafy_shell::decor::Zone;
            match zone {
                Zone::T | Zone::B => CursorIcon::NsResize,
                Zone::L | Zone::R => CursorIcon::EwResize,
                Zone::Tl | Zone::Br => CursorIcon::NwseResize,
                _ => CursorIcon::NeswResize,
            }
        } else if self.seat.get_pointer().is_some_and(|p| p.current_focus().is_some()) {
            self.cursor_icon
        } else {
            CursorIcon::Default
        };
        let custom = if system { None } else { self.custom_cursor().map(|(h, img)| (h, img.clone())) };
        let source = match (system, &custom) {
            (true, _) => Source::System,
            (false, Some((h, _))) => Source::Custom(*h),
            (false, None) => Source::Builtin(style),
        };
        // Even sizes: the grow animation reuses pictures.
        let size = ((base * factor * scale as f32 / 2.0).round() * 2.0).max(8.0) as u32;
        let frame = if matches!(shape, CursorIcon::Wait | CursorIcon::Progress) {
            (now.duration_since(self.start_time).as_millis() as u32 / shapes::FRAME_MS) % shapes::FRAMES
        } else {
            0
        };
        let key = CursorKey {
            fill: self.shell.theme.roles.surface,
            outline: if self.shell.config.cursor_light { leafy_core::Color::rgb(248, 248, 250) } else { self.shell.theme.roles.primary },
            source,
            size,
            shape,
            frame,
        };
        select(&mut self.cursor_image, &mut self.cursor_cache, key, custom.as_ref().map(|(_, img)| img));
        let mut out = Vec::new();
        let Some(img) = self.cursor_image.as_ref() else { return out };
        let place = |x: f64, y: f64| (x - img.hot.0, y - img.hot.1);
        let draw = smithay::utils::Size::from(img.draw);
        out.extend(
            MemoryRenderBufferRenderElement::from_buffer(renderer, place(pos.0, pos.1), &img.buffer, None, None, Some(draw), Kind::Cursor).ok(),
        );
        // Motion blur: a few fading copies along the last ~120 ms.
        let mut live = self.cursor_fx.is_moving() || matches!(shape, CursorIcon::Wait | CursorIcon::Progress);
        let trail = &mut self.cursor_fx.trail;
        trail.push_back((pos.0, pos.1, now));
        while trail.front().is_some_and(|t| now.duration_since(t.2) > Duration::from_millis(120)) {
            trail.pop_front();
        }
        if tail_on {
            let samples: Vec<(f64, f64, Instant)> = trail.iter().copied().collect();
            let n = samples.len();
            let mut last = pos;
            for k in 1..=4usize {
                let idx = (n * (4 - k)) / 5;
                let Some(&(sx, sy, t)) = samples.get(idx) else { continue };
                if (sx - last.0).hypot(sy - last.1) < 3.0 {
                    continue;
                }
                last = (sx, sy);
                let age = now.duration_since(t).as_secs_f64() / 0.12;
                let alpha = (0.45 * strength * (1.0 - age)).clamp(0.0, 1.0) as f32;
                if alpha < 0.03 {
                    continue;
                }
                out.extend(
                    MemoryRenderBufferRenderElement::from_buffer(renderer, place(sx, sy), &img.buffer, Some(alpha), None, Some(draw), Kind::Cursor).ok(),
                );
                live = true;
            }
        }
        self.cursor_trail_live = live;
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_all_variants() {
        let fill = leafy_core::Color::rgb(30, 30, 46);
        let outline = leafy_core::Color::rgb(120, 200, 140);
        for source in [Source::System, Source::Builtin(ArrowStyle::default()), Source::Builtin(ArrowStyle { notch: true, tail: true }), Source::Custom(1)] {
            for shape in [CursorIcon::Default, CursorIcon::Text, CursorIcon::Wait] {
                let img = build(CursorKey { fill, outline, source, size: 24, shape, frame: 0 }, None);
                assert!(img.hot.0 >= 0.0 && img.hot.1 >= 0.0);
                assert!(img.draw.0 > 0);
            }
        }
    }

    #[test]
    fn shaking_the_mouse_makes_the_pointer_big_for_a_moment() {
        let mut fx = CursorFx::default();
        let t0 = Instant::now();
        // Slow movement: nothing.
        for i in 0..40 {
            fx.motion(100.0 + i as f64 * 3.0, 100.0, t0 + Duration::from_millis(i * 16), 8);
        }
        assert!(!fx.is_moving());
        // Quick left-right swings of 60 px.
        let mut t = t0 + Duration::from_secs(2);
        let mut x = 300.0;
        for swing in 0..10 {
            let dir = if swing % 2 == 0 { 1.0 } else { -1.0 };
            for _ in 0..4 {
                x += dir * 15.0;
                t += Duration::from_millis(10);
                fx.motion(x, 300.0, t, 8);
            }
        }
        assert!(fx.is_moving(), "shaken");
        let mut f = 1.0;
        for i in 0..20 {
            f = fx.factor(t + Duration::from_millis(i * 16), 64.0 / 24.0);
        }
        assert!(f > 2.4, "grew to {f}");
        // Left alone, it shrinks back.
        let later = t + Duration::from_secs(2);
        for i in 0..60 {
            f = fx.factor(later + Duration::from_millis(i * 16), 64.0 / 24.0);
        }
        assert_eq!(f, 1.0);
        assert!(!fx.is_moving());
    }
}
