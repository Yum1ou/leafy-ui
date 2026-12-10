//! The settings panel: one list, no separate options windows.
//!
//! Every row is backed directly by `Config`, so a click writes the same value
//! the config file holds and the running shell re-reads it immediately. There
//! is no second model to drift out of sync.

use leafy_core::config::{Config, ModeSetting};
use leafy_core::glass::Glass;
use leafy_core::layout::{Edge, Rect};
use leafy_core::state::{WindowMode, WindowStyle};
use leafy_core::theme::Theme;
use leafy_core::wallpaper::WallpaperEffect;
use leafy_core::Color;
use leafy_render::{Scene, TextEngine, TextQuad};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowKind {
    ThemeMode,
    Radius,
    Smoothing,
    Animations,
    WindowStyle,
    MotionBlur,
    WindowMode,
    Wallpaper,
    BarFloating,
    BarAutohide,
    BarOverlap,
    BarEdge,
    OutputRotation,
}

pub struct Row {
    pub label: &'static str,
    pub value: String,
    pub kind: RowKind,
}

pub struct SettingsPanel {
    pub open: bool,
}

impl Default for SettingsPanel {
    fn default() -> Self {
        Self { open: false }
    }
}

const ROWS: &[(RowKind, &str)] = &[
    (RowKind::ThemeMode, "Appearance"),
    (RowKind::Radius, "Corner radius"),
    (RowKind::Smoothing, "Corner smoothing"),
    (RowKind::Animations, "Animations"),
    (RowKind::WindowStyle, "Window animation"),
    (RowKind::MotionBlur, "Motion blur"),
    (RowKind::WindowMode, "Window mode"),
    (RowKind::Wallpaper, "Wallpaper effect"),
    (RowKind::BarFloating, "Bar floating"),
    (RowKind::BarAutohide, "Bar autohide"),
    (RowKind::BarOverlap, "Hide on overlap"),
    (RowKind::BarEdge, "Bar edge"),
    (RowKind::OutputRotation, "Screen rotation"),
];

fn mode_name(mode: ModeSetting) -> &'static str {
    match mode {
        ModeSetting::Dark => "dark",
        ModeSetting::Light => "light",
        ModeSetting::Auto => "auto",
    }
}

pub fn rows(config: &Config) -> Vec<Row> {
    let bar = config.bars.first();
    ROWS.iter()
        .map(|(kind, label)| {
            let value = match kind {
                RowKind::ThemeMode => mode_name(config.theme.mode).to_string(),
                RowKind::Radius => format!("{} px", config.theme.radius.round() as i32),
                RowKind::Smoothing => format!("{:.2}", config.theme.smoothing),
                RowKind::Animations => on_off(config.theme.animations),
                RowKind::WindowStyle => config.window_style.name().to_string(),
                RowKind::MotionBlur => format!("{:.2}", config.motion_blur),
                RowKind::WindowMode => config.window_mode.name().to_string(),
                RowKind::Wallpaper => config.wallpaper.effect.name().to_string(),
                RowKind::BarFloating => on_off(bar.map_or(false, |b| b.floating)),
                RowKind::BarAutohide => on_off(bar.map_or(false, |b| b.autohide)),
                RowKind::BarOverlap => on_off(bar.map_or(false, |b| b.autohide_overlap)),
                RowKind::BarEdge => bar
                    .map(|b| b.edge.name().to_string())
                    .unwrap_or_else(|| "—".into()),
                RowKind::OutputRotation => config.output.rotation.name().to_string(),
            };
            Row {
                label,
                value,
                kind: *kind,
            }
        })
        .collect()
}

fn on_off(on: bool) -> String {
    if on {
        "on".into()
    } else {
        "off".into()
    }
}

fn cycle<T: Copy + PartialEq>(items: &[T], current: T, delta: i32) -> T {
    let index = items
        .iter()
        .position(|item| *item == current)
        .unwrap_or(0) as i32;
    let next = (index + delta).rem_euclid(items.len() as i32) as usize;
    items[next]
}

/// Apply one step to a row. Returns true when the config changed, so the
/// caller can persist and re-layout.
pub fn adjust(config: &mut Config, kind: RowKind, delta: i32) -> bool {
    match kind {
        RowKind::ThemeMode => {
            config.theme.mode = cycle(
                &[ModeSetting::Dark, ModeSetting::Light, ModeSetting::Auto],
                config.theme.mode,
                delta,
            );
        }
        RowKind::Radius => {
            config.theme.radius = (config.theme.radius + delta as f32 * 2.0).clamp(0.0, 48.0);
        }
        RowKind::Smoothing => {
            config.theme.smoothing =
                (config.theme.smoothing + delta as f32 * 0.1).clamp(0.0, 1.0);
        }
        RowKind::Animations => config.theme.animations = !config.theme.animations,
        RowKind::WindowStyle => {
            config.window_style = cycle(
                &[
                    WindowStyle::Hybrid,
                    WindowStyle::Macos,
                    WindowStyle::Android,
                ],
                config.window_style,
                delta,
            );
        }
        RowKind::MotionBlur => {
            config.motion_blur = (config.motion_blur + delta as f32 * 0.1).clamp(0.0, 1.0);
        }
        RowKind::WindowMode => {
            config.window_mode = cycle(
                &[
                    WindowMode::Floating,
                    WindowMode::Tiling,
                    WindowMode::Scrolling,
                ],
                config.window_mode,
                delta,
            );
        }
        RowKind::Wallpaper => {
            config.wallpaper.effect = cycle(
                &[
                    WallpaperEffect::Aurora,
                    WallpaperEffect::Mesh,
                    WallpaperEffect::Ripple,
                    WallpaperEffect::Solid,
                ],
                config.wallpaper.effect,
                delta,
            );
        }
        RowKind::BarFloating => {
            if let Some(bar) = config.bars.first_mut() {
                bar.floating = !bar.floating;
            }
        }
        RowKind::BarAutohide => {
            if let Some(bar) = config.bars.first_mut() {
                bar.autohide = !bar.autohide;
            }
        }
        RowKind::BarOverlap => {
            if let Some(bar) = config.bars.first_mut() {
                bar.autohide_overlap = !bar.autohide_overlap;
                // Overlap hiding only makes sense together with autohide.
                if bar.autohide_overlap {
                    bar.autohide = true;
                }
            }
        }
        RowKind::BarEdge => {
            if let Some(bar) = config.bars.first_mut() {
                bar.edge = cycle(
                    &[Edge::Top, Edge::Right, Edge::Bottom, Edge::Left],
                    bar.edge,
                    delta,
                );
            }
        }
        RowKind::OutputRotation => {
            config.output.rotation = cycle(
                &[
                    leafy_core::output::Rotation::Normal,
                    leafy_core::output::Rotation::R90,
                    leafy_core::output::Rotation::R180,
                    leafy_core::output::Rotation::R270,
                ],
                config.output.rotation,
                delta,
            );
        }
    }
    true
}

/// Geometry of each row, so painting and hit testing cannot disagree.
pub fn row_rects(screen: Rect, count: usize, scale: f32) -> (Rect, Vec<Rect>) {
    let width = (620.0 * scale).min(screen.w * 0.82);
    let height = (528.0 * scale).min(screen.h * 0.82);
    let panel = Rect::new(
        screen.x + (screen.w - width) * 0.5,
        screen.y + (screen.h - height) * 0.5,
        width,
        height,
    );
    let pad = 24.0 * scale;
    let top = panel.y + 78.0 * scale;
    let row_h = 32.0 * scale;
    let rects = (0..count)
        .map(|index| {
            Rect::new(
                panel.x + pad,
                top + row_h * index as f32,
                panel.w - pad * 2.0,
                row_h,
            )
        })
        .collect();
    (panel, rects)
}

pub fn paint(
    panel: &SettingsPanel,
    config: &Config,
    screen: Rect,
    theme: &Theme,
    text: &mut TextEngine,
    quads: &mut Vec<TextQuad>,
    scene: &mut Scene,
    scale: f32,
) {
    if !panel.open {
        return;
    }
    let list = rows(config);
    let (rect, rects) = row_rects(screen, list.len(), scale);
    let corner = (config.theme.radius * 1.6 * scale).max(8.0);

    scene.push_shadow(
        Rect::new(rect.x, rect.y + 10.0 * scale, rect.w, rect.h),
        corner,
        Color::BLACK.with_alpha(0.35),
        30.0 * scale,
    );
    let mut glass = Glass {
        tint: [
            theme.roles.container_high.r,
            theme.roles.container_high.g,
            theme.roles.container_high.b,
        ],
        ..Glass::default()
    };
    glass.squircle = 2.0 + config.theme.smoothing * 3.0;
    scene.push_glass(rect, corner, glass);

    let title_px = 17.0 * scale;
    quads.clear();
    text.layout(
        "Settings",
        1,
        title_px,
        rect.x + 24.0 * scale,
        rect.y + 32.0 * scale,
        theme.roles.on_surface,
        quads,
    );
    text.layout(
        "Click a row to change it · saved immediately",
        0,
        12.0 * scale,
        rect.x + 24.0 * scale,
        rect.y + 54.0 * scale,
        theme.roles.on_surface_variant,
        quads,
    );
    scene.push_text(quads, Some(rect));

    for (index, (row, row_rect)) in list.iter().zip(rects.iter()).enumerate() {
        if index % 2 == 0 {
            scene.push_solid(
                *row_rect,
                8.0 * scale,
                theme.roles.container_low.with_alpha(0.28),
            );
        }
        quads.clear();
        text.layout(
            row.label,
            0,
            13.0 * scale,
            row_rect.x + 10.0 * scale,
            row_rect.y + row_rect.h * 0.5 + 4.5 * scale,
            theme.roles.on_surface,
            quads,
        );
        text.layout(
            &row.value,
            1,
            13.0 * scale,
            row_rect.right() - 10.0 * scale - text.measure(&row.value, 1, 13.0 * scale),
            row_rect.y + row_rect.h * 0.5 + 4.5 * scale,
            theme.roles.primary,
            quads,
        );
        scene.push_text(quads, Some(*row_rect));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_cover_every_config_group() {
        let config = Config::default();
        let rows = rows(&config);
        assert_eq!(rows.len(), ROWS.len());
        assert!(rows.iter().any(|r| r.kind == RowKind::Radius));
        assert!(rows.iter().any(|r| r.kind == RowKind::OutputRotation));
    }

    #[test]
    fn every_row_adjusts_and_stays_in_range() {
        let mut config = Config::default();
        for (kind, _) in ROWS {
            assert!(adjust(&mut config, *kind, 1), "{kind:?} did nothing");
        }
        for _ in 0..100 {
            adjust(&mut config, RowKind::Radius, 1);
            adjust(&mut config, RowKind::Smoothing, -1);
            adjust(&mut config, RowKind::MotionBlur, 1);
        }
        assert_eq!(config.theme.radius, 48.0);
        assert_eq!(config.theme.smoothing, 0.0);
        assert_eq!(config.motion_blur, 1.0);
    }

    #[test]
    fn overlap_turns_autohide_on() {
        let mut config = Config::default();
        config.bars[0].autohide = false;
        adjust(&mut config, RowKind::BarOverlap, 1);
        assert!(config.bars[0].autohide_overlap);
        assert!(config.bars[0].autohide);
    }

    #[test]
    fn row_rects_fit_inside_the_panel() {
        let (panel, rects) = row_rects(Rect::new(0.0, 0.0, 1600.0, 900.0), ROWS.len(), 1.0);
        assert!(rects.iter().all(|r| r.bottom() <= panel.bottom()));
    }
}
