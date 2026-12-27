//! Wallpaper effects, authored as one GLSL program and described by plain
//! parameters so the config stays readable.
//!
//! The compositor samples this shader once per output (not per frame): effects
//! are time-driven in the shader, so the CPU cost is zero while the GPU cost is
//! one fullscreen pass. Ripples are added only when the pointer moves, which
//! keeps an idle desktop at the wallpaper's single static frame.

use std::path::PathBuf;
use std::time::Duration;

use crate::Color;

/// Whether the wallpaper needs new frames right now (Claude `glitter-wallpaper`
/// pacing contract, adapted: Leafy's wallpaper is an in-compositor shader, so
/// effects other than `Solid` are the active ones).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Motion {
    Idle,
    Active { max_fps: u32 },
}

/// What the rest of the desktop says about the wallpaper (see `frame_interval`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PacingContext {
    pub visible: bool,
    pub fullscreen_app: bool,
    pub on_battery: bool,
    pub battery_saver: bool,
}

impl Default for PacingContext {
    fn default() -> Self {
        Self { visible: true, fullscreen_app: false, on_battery: false, battery_saver: false }
    }
}

/// Frame-rate caps away from mains power; caps only ever lower the effect rate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PacingPolicy {
    pub battery_fps: u32,
    pub saver_fps: u32,
}

impl Default for PacingPolicy {
    fn default() -> Self {
        Self { battery_fps: 12, saver_fps: 6 }
    }
}

/// Delay until the next wallpaper frame, or `None` to sleep (idle effect,
/// wallpaper covered, or a fullscreen app owns the screen).
pub fn frame_interval(motion: Motion, ctx: &PacingContext, policy: &PacingPolicy) -> Option<Duration> {
    let Motion::Active { max_fps } = motion else { return None };
    if !ctx.visible || ctx.fullscreen_app { return None; }
    let mut fps = max_fps.max(1);
    if ctx.on_battery { fps = fps.min(policy.battery_fps.max(1)); }
    if ctx.battery_saver { fps = fps.min(policy.saver_fps.max(1)); }
    Some(Duration::from_secs_f64(1.0 / fps as f64))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WallpaperEffect {
    /// Static vertical gradient, no shader work beyond the colour write.
    Solid,
    /// Slow flowing colour field.
    Aurora,
    /// Pointer-centred ripples over the gradient.
    Ripple,
    /// Soft mesh-gradient blobs.
    Mesh,
}

impl WallpaperEffect {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "solid" | "none" => WallpaperEffect::Solid,
            "aurora" => WallpaperEffect::Aurora,
            "ripple" | "ripples" => WallpaperEffect::Ripple,
            "mesh" | "mesh-gradient" => WallpaperEffect::Mesh,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            WallpaperEffect::Solid => "solid",
            WallpaperEffect::Aurora => "aurora",
            WallpaperEffect::Ripple => "ripple",
            WallpaperEffect::Mesh => "mesh",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Wallpaper {
    pub effect: WallpaperEffect,
    /// 0..1, animation speed multiplier.
    pub speed: f32,
    /// 0..1, effect strength.
    pub intensity: f32,
    /// Feature scale in screen heights.
    pub scale: f32,
    pub tint: Color,
    /// Add a pointer ripple layer (only meaningful for `Ripple`).
    pub pointer_ripples: bool,
}

impl Default for Wallpaper {
    fn default() -> Self {
        Self {
            effect: WallpaperEffect::Aurora,
            speed: 0.35,
            intensity: 0.55,
            scale: 1.4,
            tint: Color::rgb(124, 156, 255),
            pointer_ripples: true,
        }
    }
}

impl Wallpaper {
    /// The shader is compiled into the binary; there are no runtime files.
    pub fn shader() -> &'static str {
        include_str!("../../../assets/shaders/wallpaper.frag")
    }

    /// Pacing motion for this effect: `Solid` never needs frames again,
    /// animated effects run until the pacing policy sleeps them.
    pub fn motion(&self) -> Motion {
        match self.effect {
            WallpaperEffect::Solid => Motion::Idle,
            // The drift is slow: 30 frames a second are indistinguishable
            // from 60 and halve the cost of an otherwise idle desktop.
            _ => Motion::Active { max_fps: 30 },
        }
    }

    /// GLSL ES 1.00 variant for Smithay's `compile_custom_pixel_shader`, which
    /// prepends the `#version` directive and supplies `size`, `v_coords` and
    /// `alpha`.
    pub fn shader_legacy() -> &'static str {
        include_str!("../../../assets/shaders/wallpaper100.frag")
    }

    /// Uniform block written once per frame: tint rgb, time, speed, intensity,
    /// scale, pointer xy, ripple age.
    pub fn uniforms(&self, time: f32, _pointer: [f32; 2], ripple_age: f32) -> [f32; 8] {
        [
            self.tint.r as f32 / 255.0,
            self.tint.g as f32 / 255.0,
            self.tint.b as f32 / 255.0,
            time,
            self.speed.clamp(0.0, 1.0),
            self.intensity.clamp(0.0, 1.0),
            self.scale.clamp(0.2, 8.0),
            if self.pointer_ripples {
                ripple_age
            } else {
                -1.0
            },
        ]
    }
}

/// What a wallpaper may be: pictures, and what moves.
pub const PICTURES: &[&str] = &["png", "jpg", "jpeg", "webp", "avif", "bmp", "tiff", "jxl", "heic"];
pub const FILMS: &[&str] = &["gif", "apng", "mp4", "mkv", "webm", "mov", "avi", "m4v", "flv", "wmv", "mpg", "mpeg", "ogv", "3gp"];

/// Whether `path` moves: a film or a GIF, by its name.
pub fn is_film(path: &std::path::Path) -> bool {
    path.extension().is_some_and(|e| FILMS.contains(&e.to_string_lossy().to_lowercase().as_str()))
}

/// Absolute path to the configured wallpaper, or the first image found in
/// the folders Glitter scanned (`~/Pictures/Wallpapers`,
/// `~/.local/share/qs-desktop/wallpapers`). Kept out of `Wallpaper` so that
/// struct stays `Copy` (it is passed by value every frame).
pub fn resolve_image(image: &str) -> Option<std::path::PathBuf> {
    // Asked several times for every frame: the disk is, once a second.
    type Found = Option<(String, PathBuf, std::time::Instant)>;
    thread_local!(static LAST: std::cell::RefCell<Found> = const { std::cell::RefCell::new(None) });
    let last = LAST.with_borrow(|l| l.as_ref().filter(|l| l.0 == image && l.2.elapsed() < std::time::Duration::from_secs(1)).map(|l| l.1.clone()));
    if last.is_some() {
        return last;
    }
    let found = look_for_image(image);
    LAST.set(found.clone().map(|p| (image.to_string(), p, std::time::Instant::now())));
    found
}

fn look_for_image(image: &str) -> Option<PathBuf> {
    // `LEAFY_WALLPAPER` wins: useful for a one-off test and for previewing a
    // wallpaper before writing it into the config.
    if let Some(env) = std::env::var_os("LEAFY_WALLPAPER") {
        let p = PathBuf::from(env);
        if p.is_file() {
            return Some(p);
        }
    }
    if !image.is_empty() {
        let p = PathBuf::from(image);
        if p.is_file() {
            return Some(p);
        }
        if let Some(home) = std::env::var_os("HOME") {
            let joined = PathBuf::from(home).join(image);
            if joined.is_file() {
                return Some(joined);
            }
        }
    }
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(home) = std::env::var_os("HOME") {
        dirs.push(PathBuf::from(&home).join("Pictures/Wallpapers"));
    }
    if let Some(data) = std::env::var_os("XDG_DATA_HOME") {
        dirs.push(PathBuf::from(data).join("qs-desktop/wallpapers"));
    } else if let Some(home) = std::env::var_os("HOME") {
        dirs.push(PathBuf::from(home).join(".local/share/qs-desktop/wallpapers"));
    }
    for dir in dirs {
        let Ok(read) = std::fs::read_dir(dir) else {
            continue;
        };
        let mut found: Vec<PathBuf> = read
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.is_file()
                    && matches!(
                        p.extension().and_then(|e| e.to_str()).map(|e| e.to_lowercase()).as_deref(),
                        Some("png" | "jpg" | "jpeg" | "webp")
                    )
            })
            .collect();
        found.sort();
        if let Some(p) = found.into_iter().next() {
            return Some(p);
        }
    }
    bundled()
}

/// The wallpaper a new desktop starts with; the others lie beside it.
pub fn bundled() -> Option<PathBuf> {
    // Shipped next to the binary by install.sh.
    // Without this a fresh install had no wallpaper at all and painted the
    // animated aurora shader instead (bright and expensive).
    let mut bundled: Vec<PathBuf> = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            bundled.push(dir.join("../share/leafyui/wallpapers/default.png"));
            bundled.push(dir.join("../../assets/wallpapers/default.png"));
            bundled.push(dir.join("assets/wallpapers/default.png"));
        }
    }
    bundled.push(PathBuf::from("assets/wallpapers/default.png"));
    // Repository checkout: independent of the current working directory.
    bundled.push(PathBuf::from(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../assets/wallpapers/default.png"
    )));
    bundled.push(PathBuf::from("/usr/share/leafyui/wallpapers/default.png"));
    bundled.push(PathBuf::from("/usr/local/share/leafyui/wallpapers/default.png"));
    bundled.into_iter().find(|p| p.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pacing_sleeps_when_idle_covered_or_fullscreen() {
        let p = PacingPolicy::default();
        assert_eq!(frame_interval(Motion::Idle, &PacingContext::default(), &p), None);
        let covered = PacingContext { visible: false, ..PacingContext::default() };
        assert_eq!(frame_interval(Motion::Active { max_fps: 60 }, &covered, &p), None);
        let game = PacingContext { fullscreen_app: true, ..PacingContext::default() };
        assert_eq!(frame_interval(Motion::Active { max_fps: 60 }, &game, &p), None);
        assert_eq!(Wallpaper { effect: WallpaperEffect::Solid, ..Wallpaper::default() }.motion(), Motion::Idle);
        assert_eq!(Wallpaper::default().motion(), Motion::Active { max_fps: 30 });
    }

    #[test]
    fn pacing_caps_only_lower_fps_and_never_divides_by_zero() {
        let p = PacingPolicy::default();
        let battery = PacingContext { on_battery: true, ..PacingContext::default() };
        let d = frame_interval(Motion::Active { max_fps: 60 }, &battery, &p).unwrap();
        assert!((d.as_secs_f64() - 1.0 / 12.0).abs() < 1e-9);
        let saver = PacingContext { battery_saver: true, ..battery };
        let d = frame_interval(Motion::Active { max_fps: 15 }, &saver, &p).unwrap();
        assert!((d.as_secs_f64() - 1.0 / 6.0).abs() < 1e-9);
        let d = frame_interval(Motion::Active { max_fps: 0 }, &PacingContext::default(), &p).unwrap();
        assert_eq!(d, Duration::from_secs(1));
    }

    #[test]
    fn effect_names_round_trip() {
        for effect in [
            WallpaperEffect::Solid,
            WallpaperEffect::Aurora,
            WallpaperEffect::Ripple,
            WallpaperEffect::Mesh,
        ] {
            assert_eq!(WallpaperEffect::parse(effect.name()), Some(effect));
        }
        assert_eq!(WallpaperEffect::parse("liquid-glass"), None);
    }

    #[test]
    fn shader_has_effects_and_no_import_directives() {
        let shader = Wallpaper::shader();
        assert!(shader.contains("EFFECT_AURORA"));
        assert!(shader.contains("EFFECT_SOLID"));
        assert!(shader.contains("ripple"));
        assert!(!shader.contains("#include"));
        let legacy = Wallpaper::shader_legacy();
        assert!(legacy.contains("gl_FragColor"));
        assert!(legacy.contains("uniform vec3 u_tint"));
        assert!(!legacy
            .lines()
            .any(|line| line.trim_start().starts_with("#version")));
    }

    #[test]
    fn uniforms_are_clamped_and_ripple_can_be_disabled() {
        let mut w = Wallpaper::default();
        w.speed = 9.0;
        w.intensity = -2.0;
        let u = w.uniforms(1.5, [0.5, 0.25], 0.4);
        assert_eq!(u[0], 124.0 / 255.0);
        assert_eq!(u[4], 1.0);
        assert_eq!(u[5], 0.0);
        w.pointer_ripples = false;
        assert_eq!(w.uniforms(0.0, [0.0, 0.0], 1.0)[7], -1.0);
    }
}
