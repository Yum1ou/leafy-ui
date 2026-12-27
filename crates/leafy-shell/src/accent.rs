//! The accent: the wallpaper's own colours (`leafy_core::hct::accents`), the
//! basic ones and the user's. Reading a wallpaper means decoding all of it,
//! so its colours are kept, in memory and in the cache folder, until the
//! file changes.

use leafy_core::config::Config;
use leafy_core::palettes::Palette;
use leafy_core::Color;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

/// Android's basic colours, round the circle.
pub const BASIC: [Color; 8] = [
    Color::rgb(217, 48, 37),
    Color::rgb(232, 113, 10),
    Color::rgb(249, 171, 0),
    Color::rgb(30, 142, 62),
    Color::rgb(18, 145, 158),
    Color::rgb(26, 115, 232),
    Color::rgb(147, 52, 230),
    Color::rgb(229, 37, 146),
];

type Key = (PathBuf, Option<SystemTime>, u64);

static KEPT: Mutex<Option<(Key, Vec<Color>)>> = Mutex::new(None);

/// Up to four accents of the wallpaper in use, best first; none without a
/// photo (or for a grey one).
pub fn wallpaper_colors(config: &Config) -> Vec<Color> {
    let Some(path) = leafy_core::wallpaper::resolve_image(&config.wallpaper_image) else { return Vec::new() };
    let meta = std::fs::metadata(&path).ok();
    let key = (path, meta.as_ref().and_then(|m| m.modified().ok()), meta.map_or(0, |m| m.len()));
    let Ok(mut kept) = KEPT.lock() else { return Vec::new() };
    if let Some((_, colors)) = kept.as_ref().filter(|(k, _)| *k == key) {
        return colors.clone();
    }
    let file = leafy_core::hct::accent_cache(&key.0, key.1, key.2);
    let colors = match std::fs::read_to_string(&file) {
        Ok(text) => text.split_whitespace().filter_map(Color::from_hex).collect(),
        Err(_) => {
            let colors = read(&key.0);
            // Tests must not write the user's cache.
            if !cfg!(test) {
                if let Some(dir) = file.parent() {
                    let _ = std::fs::create_dir_all(dir);
                }
                let _ = std::fs::write(&file, colors.iter().map(|c| c.to_hex()).collect::<Vec<_>>().join(" "));
            }
            colors
        }
    };
    *kept = Some((key, colors.clone()));
    colors
}

fn cache_of(path: &Path) -> std::path::PathBuf {
    let meta = std::fs::metadata(path).ok();
    leafy_core::hct::accent_cache(path, meta.as_ref().and_then(|m| m.modified().ok()), meta.map_or(0, |m| m.len()))
}

/// `new` is the same picture as `old`: it keeps the colours it had.
pub fn same_colours(old: &Path, new: &Path) {
    let _ = std::fs::copy(cache_of(old), cache_of(new));
}

fn read(path: &Path) -> Vec<Color> {
    // A tiny copy has the same colours, and is there ten times sooner.
    let Some(img) = leafy_render::png::load_tiny(path, 256, 160) else { return Vec::new() };
    let total = img.width as usize * img.height as usize;
    let step = (total / 16_384).max(1);
    let px: Vec<[u8; 3]> = img.rgba.chunks_exact(4).step_by(step).map(|p| [p[0], p[1], p[2]]).collect();
    drop(img);
    leafy_core::mem::trim();
    leafy_core::hct::accents(&px)
}

/// The named theme in use, if any.
pub fn palette(config: &Config) -> Option<Palette> {
    leafy_core::palettes::current(&config.theme, crate::shell::auto_light_now())
}

/// Switch to the named theme `key` (empty: colours from the accent), each
/// with the wallpaper it had last.
pub fn set_palette(config: &mut Config, key: &str) {
    if config.theme.palette == key {
        return;
    }
    if config.wall.per_theme {
        let (old, now) = (config.theme.palette.clone(), config.wallpaper_image.clone());
        config.wall.remember(&old, &now);
        if let Some(path) = config.wall.of_theme(key).filter(|p| Path::new(p).is_file()) {
            config.wallpaper_image = path.to_string();
        }
    }
    config.theme.palette = key.to_string();
    config.theme.palette_accent = 0;
}

/// After `mode` changed: a theme is light or dark by itself, so one of the
/// other kind gives way.
pub fn fit_mode(config: &mut Config) {
    let want = match config.theme.mode {
        leafy_core::config::ModeSetting::Light => true,
        leafy_core::config::ModeSetting::Dark => false,
        leafy_core::config::ModeSetting::Auto => return,
    };
    if leafy_core::palettes::find(&config.theme, &config.theme.palette).is_some_and(|p| p.light() != want) {
        set_palette(config, "");
    }
}

/// The colour the theme is made from.
pub fn seed(config: &Config) -> Color {
    if let Some(p) = palette(config) {
        return p.accent(config.theme.palette_accent);
    }
    if config.theme.dynamic {
        let colors = wallpaper_colors(config);
        if let Some(c) = colors.get(config.theme.accent_index as usize).or(colors.first()) {
            return *c;
        }
    }
    config.theme.seed
}

/// The accents to pick from in the settings, and which one is on.
pub fn swatches(config: &Config) -> (Vec<Color>, Option<usize>) {
    if let Some(p) = palette(config) {
        return (p.accents().to_vec(), Some(config.theme.palette_accent as usize));
    }
    let mut list = wallpaper_colors(config);
    let own = list.len();
    let on = if config.theme.dynamic && own > 0 {
        Some((config.theme.accent_index as usize).min(own - 1))
    } else {
        BASIC.iter().position(|c| *c == config.theme.seed).map(|i| own + i)
    };
    list.extend(BASIC);
    (list, on)
}

/// Take swatch `i` of [`swatches`].
pub fn pick(config: &mut Config, i: usize) {
    if palette(config).is_some() {
        config.theme.palette_accent = i.min(6) as u8;
        return;
    }
    let own = wallpaper_colors(config).len();
    if i < own {
        config.theme.dynamic = true;
        config.theme.accent_index = i as u8;
    } else if let Some(c) = BASIC.get(i - own) {
        config.theme.dynamic = false;
        config.theme.seed = *c;
    }
}

/// The user's own colour by its hue, 0..1 round the circle.
pub fn hue(config: &Config) -> f32 {
    (leafy_core::hct::Hct::of(seed(config)).hue / 360.0) as f32
}

pub fn set_hue(config: &mut Config, f: f32) {
    set_palette(config, "");
    config.theme.dynamic = false;
    config.theme.seed = of_hue(f);
}

/// A vivid colour of hue `f` (0..1), as the hue slider shows it.
pub fn of_hue(f: f32) -> Color {
    leafy_core::hct::Hct::new(f.clamp(0.0, 0.999) as f64 * 360.0, 60.0, 60.0).color()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picking_a_swatch_turns_it_on() {
        let mut config = Config::default();
        config.wallpaper_image = "/nowhere.png".into();
        let (list, _) = swatches(&config);
        let own = list.len() - BASIC.len();
        for i in 0..list.len() {
            pick(&mut config, i);
            assert_eq!(swatches(&config).1, Some(i));
            assert_eq!(config.theme.dynamic, i < own);
            assert_eq!(seed(&config), list[i]);
        }
        set_hue(&mut config, 0.4);
        assert!((hue(&config) - 0.4).abs() < 0.01);
        assert_eq!(swatches(&config).1, None);
    }
}
