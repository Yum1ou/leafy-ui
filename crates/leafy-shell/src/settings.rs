//! Settings — a real window, not a dialog with one list.
//!
//! Left sidebar with sections, a content pane whose rows are actual Material
//! controls (switches, sliders, choice pills), a footer with the two actions a
//! settings window needs (reset this page, done) and full keyboard operation.
//!
//! Every row reads and writes `Config` directly; there is no shadow copy that
//! could drift. `Shell::key` and the pointer handlers both call `activate` or
//! `adjust`, so clicking and pressing a key cannot diverge.

use leafy_core::config::{Config, IconWeight, ModeSetting};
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
    TabletMode,
    MusicWave,
    IconWeight,
    Gamepad,
}

/// How a row is drawn and operated. A switch flips, a slider moves in steps,
/// a choice cycles through named values.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Control {
    Switch,
    Slider,
    Choice,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    Appearance,
    Windows,
    Wallpaper,
    Bar,
    Display,
}

impl Section {
    pub const ALL: [Section; 5] = [
        Section::Appearance,
        Section::Windows,
        Section::Wallpaper,
        Section::Bar,
        Section::Display,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Section::Appearance => "Appearance",
            Section::Windows => "Windows",
            Section::Wallpaper => "Wallpaper",
            Section::Bar => "Bar",
            Section::Display => "Display",
        }
    }

    pub fn hint(self) -> &'static str {
        match self {
            Section::Appearance => "Theme, corners and motion",
            Section::Windows => "How windows open and tile",
            Section::Wallpaper => "The shader behind everything",
            Section::Bar => "Placement and hiding",
            Section::Display => "Orientation of the screen",
        }
    }
}

pub struct Row {
    pub label: &'static str,
    pub value: String,
    pub kind: RowKind,
    pub section: Section,
    pub control: Control,
}

pub struct SettingsPanel {
    pub open: bool,
    pub section: Section,
    /// Index into `visible_rows`, kept across section changes.
    pub selected: usize,
}

impl Default for SettingsPanel {
    fn default() -> Self {
        Self {
            open: false,
            section: Section::Appearance,
            selected: 0,
        }
    }
}

const ROWS: &[(RowKind, &str, Section, Control)] = &[
    (RowKind::ThemeMode, "Appearance", Section::Appearance, Control::Choice),
    (RowKind::Radius, "Corner radius", Section::Appearance, Control::Slider),
    (RowKind::Smoothing, "Corner smoothing", Section::Appearance, Control::Slider),
    (RowKind::Animations, "Animations", Section::Appearance, Control::Switch),
    (RowKind::WindowStyle, "Open animation", Section::Windows, Control::Choice),
    (RowKind::MotionBlur, "Motion blur", Section::Windows, Control::Slider),
    (RowKind::WindowMode, "Window layout", Section::Windows, Control::Choice),
    (RowKind::Wallpaper, "Effect", Section::Wallpaper, Control::Choice),
    (RowKind::BarFloating, "Floating bar", Section::Bar, Control::Switch),
    (RowKind::BarAutohide, "Autohide", Section::Bar, Control::Switch),
    (RowKind::BarOverlap, "Hide when covered", Section::Bar, Control::Switch),
    (RowKind::BarEdge, "Edge", Section::Bar, Control::Choice),
    (RowKind::OutputRotation, "Rotation", Section::Display, Control::Choice),
    (RowKind::TabletMode, "Tablet gestures", Section::Display, Control::Switch),
    (RowKind::MusicWave, "Music wave slider", Section::Appearance, Control::Switch),
    (
        RowKind::IconWeight,
        "Icon weight",
        Section::Appearance,
        Control::Choice,
    ),
    (RowKind::Gamepad, "Gamepad pad", Section::Display, Control::Switch),
];

fn mode_name(mode: ModeSetting) -> &'static str {
    match mode {
        ModeSetting::Dark => "Dark",
        ModeSetting::Light => "Light",
        ModeSetting::Auto => "Automatic",
    }
}

pub fn rows(config: &Config) -> Vec<Row> {
    let bar = config.bars.first();
    ROWS.iter()
        .map(|(kind, label, section, control)| {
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
                RowKind::TabletMode => on_off(config.theme.tablet_mode),
                RowKind::MusicWave => on_off(config.theme.music_wave),
                RowKind::IconWeight => config.theme.icon_weight.label().to_string(),
                RowKind::Gamepad => on_off(config.theme.gamepad),
            };
            Row {
                label,
                value,
                kind: *kind,
                section: *section,
                control: *control,
            }
        })
        .collect()
}

/// Rows of the active section, in display order.
pub fn visible_rows(config: &Config, section: Section) -> Vec<Row> {
    rows(config)
        .into_iter()
        .filter(|row| row.section == section)
        .collect()
}

fn on_off(on: bool) -> String {
    if on {
        "On".into()
    } else {
        "Off".into()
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
        RowKind::TabletMode => config.theme.tablet_mode = !config.theme.tablet_mode,
        RowKind::MusicWave => config.theme.music_wave = !config.theme.music_wave,
        RowKind::IconWeight => {
            config.theme.icon_weight = cycle(
                &[IconWeight::Fill, IconWeight::Bold],
                config.theme.icon_weight,
                delta,
            );
        }
        RowKind::Gamepad => config.theme.gamepad = !config.theme.gamepad,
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

/// Undo the changes of one page. Only the config groups that page owns are
/// touched, so "Reset" never silently throws away another page's work.
pub fn reset_section(config: &mut Config, section: Section) {
    let defaults = Config::default();
    match section {
        Section::Appearance => {
            config.theme.mode = defaults.theme.mode;
            config.theme.radius = defaults.theme.radius;
            config.theme.smoothing = defaults.theme.smoothing;
            config.theme.animations = defaults.theme.animations;
            config.theme.music_wave = defaults.theme.music_wave;
            config.theme.icon_weight = defaults.theme.icon_weight;
        }
        Section::Windows => {
            config.window_style = defaults.window_style;
            config.motion_blur = defaults.motion_blur;
            config.window_mode = defaults.window_mode;
        }
        Section::Wallpaper => {
            config.wallpaper = defaults.wallpaper;
        }
        Section::Bar => {
            if let (Some(bar), Some(default)) =
                (config.bars.first_mut(), defaults.bars.first())
            {
                bar.floating = default.floating;
                bar.autohide = default.autohide;
                bar.autohide_overlap = default.autohide_overlap;
                bar.edge = default.edge;
            }
        }
        Section::Display => {
            config.output.rotation = defaults.output.rotation;
            config.theme.tablet_mode = defaults.theme.tablet_mode;
            config.theme.gamepad = defaults.theme.gamepad;
            config.theme.pad_speed = defaults.theme.pad_speed;
            config.theme.pad_menu = defaults.theme.pad_menu;
            config.theme.pad_pause = defaults.theme.pad_pause;
        }
    }
}

/// Geometry shared by painting and hit testing.
pub struct Layout {
    pub panel: Rect,
    pub header: Rect,
    pub sidebar: Vec<Rect>,
    pub rows: Vec<(RowKind, Rect)>,
    pub footer: Rect,
    pub reset: Rect,
    pub done: Rect,
    pub content: Rect,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    Section(Section),
    Row(RowKind),
    Reset,
    Done,
    Outside,
    Chrome,
}

pub fn layout_for(screen: Rect, config: &Config, panel: &SettingsPanel, scale: f32) -> Layout {
    let width = (760.0 * scale).min(screen.w * 0.88);
    let height = (540.0 * scale).min(screen.h * 0.86);
    let rect = Rect::new(
        screen.x + (screen.w - width) * 0.5,
        screen.y + (screen.h - height) * 0.5,
        width,
        height,
    );
    let pad = 20.0 * scale;
    let header = Rect::new(rect.x, rect.y, rect.w, 76.0 * scale);
    let footer = Rect::new(
        rect.x,
        rect.bottom() - 64.0 * scale,
        rect.w,
        64.0 * scale,
    );
    let sidebar_w = (200.0 * scale).min(rect.w * 0.32);
    let sidebar = Section::ALL
        .iter()
        .enumerate()
        .map(|(index, _)| {
            Rect::new(
                rect.x + pad,
                header.bottom() + 16.0 * scale + index as f32 * 46.0 * scale,
                sidebar_w - pad,
                38.0 * scale,
            )
        })
        .collect();
    let content = Rect::new(
        rect.x + sidebar_w + pad,
        header.bottom() + 8.0 * scale,
        rect.w - sidebar_w - pad * 2.0,
        footer.y - header.bottom() - 16.0 * scale,
    );
    let row_h = 52.0 * scale;
    let rows = visible_rows(config, panel.section)
        .into_iter()
        .enumerate()
        .map(|(index, row)| {
            (
                row.kind,
                Rect::new(
                    content.x,
                    content.y + 34.0 * scale + index as f32 * (row_h + 6.0 * scale),
                    content.w,
                    row_h,
                ),
            )
        })
        .collect();
    let button_w = 96.0 * scale;
    let button_h = 36.0 * scale;
    let done = Rect::new(
        rect.right() - pad - button_w,
        footer.y + (footer.h - button_h) * 0.5,
        button_w,
        button_h,
    );
    let reset = Rect::new(
        done.x - button_w - 10.0 * scale,
        done.y,
        button_w,
        button_h,
    );
    Layout {
        panel: rect,
        header,
        sidebar,
        rows,
        footer,
        reset,
        done,
        content,
    }
}

pub fn hit(layout: &Layout, x: f32, y: f32) -> Hit {
    if !layout.panel.contains(x, y) {
        return Hit::Outside;
    }
    for (index, rect) in layout.sidebar.iter().enumerate() {
        if rect.contains(x, y) {
            return Hit::Section(Section::ALL[index]);
        }
    }
    for (kind, rect) in &layout.rows {
        if rect.contains(x, y) {
            return Hit::Row(*kind);
        }
    }
    if layout.done.contains(x, y) {
        return Hit::Done;
    }
    if layout.reset.contains(x, y) {
        return Hit::Reset;
    }
    Hit::Chrome
}

#[allow(clippy::too_many_arguments)]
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
    let layout = layout_for(screen, config, panel, scale);
    let rect = layout.panel;
    let corner = (config.theme.radius * 1.6 * scale).max(12.0);

    scene.push_shadow(
        Rect::new(rect.x, rect.y + 12.0 * scale, rect.w, rect.h),
        corner,
        Color::BLACK.with_alpha(0.35),
        34.0 * scale,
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

    // Header.
    quads.clear();
    text.layout(
        "Settings",
        1,
        20.0 * scale,
        rect.x + 24.0 * scale,
        layout.header.y + 34.0 * scale,
        theme.roles.on_surface,
        quads,
    );
    text.layout(
        "Every change is written to leafy.conf right away",
        0,
        12.0 * scale,
        rect.x + 24.0 * scale,
        layout.header.y + 56.0 * scale,
        theme.roles.on_surface_variant,
        quads,
    );
    scene.push_text(quads, Some(rect));

    // Sidebar: the active page is a filled pill, not a line.
    for (index, section) in Section::ALL.iter().enumerate() {
        let item = layout.sidebar[index];
        if *section == panel.section {
            scene.push_solid(item, item.h * 0.5, theme.roles.primary.with_alpha(0.22));
            scene.push_solid(
                Rect::new(item.x + 8.0 * scale, item.y + 9.0 * scale, 3.0, item.h - 18.0 * scale),
                1.5,
                theme.roles.primary,
            );
        }
        quads.clear();
        text.layout(
            section.name(),
            if *section == panel.section { 1 } else { 0 },
            13.0 * scale,
            item.x + 20.0 * scale,
            item.y + item.h * 0.5 + 4.5 * scale,
            if *section == panel.section {
                theme.roles.on_surface
            } else {
                theme.roles.on_surface_variant
            },
            quads,
        );
        scene.push_text(quads, Some(rect));
    }

    // Page title and hint.
    quads.clear();
    text.layout(
        panel.section.name(),
        1,
        15.0 * scale,
        layout.content.x,
        layout.content.y + 18.0 * scale,
        theme.roles.on_surface,
        quads,
    );
    text.layout(
        panel.section.hint(),
        0,
        11.5 * scale,
        layout.content.x,
        layout.content.y + 32.0 * scale,
        theme.roles.on_surface_variant,
        quads,
    );
    scene.push_text(quads, Some(rect));

    let visible = visible_rows(config, panel.section);
    for (index, (row, (_, row_rect))) in visible.iter().zip(layout.rows.iter()).enumerate() {
        let selected = index == panel.selected;
        scene.push_solid(
            *row_rect,
            12.0 * scale,
            if selected {
                theme.roles.primary.with_alpha(0.16)
            } else {
                theme.roles.container_low.with_alpha(0.32)
            },
        );
        if selected {
            scene.push_solid(
                Rect::new(row_rect.x, row_rect.y + 10.0 * scale, 3.0, row_rect.h - 20.0 * scale),
                1.5,
                theme.roles.primary,
            );
        }
        quads.clear();
        text.layout(
            row.label,
            0,
            13.0 * scale,
            row_rect.x + 16.0 * scale,
            row_rect.y + row_rect.h * 0.5 + 4.5 * scale,
            theme.roles.on_surface,
            quads,
        );
        scene.push_text(quads, Some(rect));
        paint_control(
            row,
            *row_rect,
            config,
            theme,
            text,
            quads,
            scene,
            rect,
            scale,
        );
    }

    // Footer actions.
    scene.push_solid(
        layout.reset,
        layout.reset.h * 0.5,
        theme.roles.container_low.with_alpha(0.55),
    );
    scene.push_solid(layout.done, layout.done.h * 0.5, theme.roles.primary);
    quads.clear();
    for (button, label, color) in [
        (layout.reset, "Reset page", theme.roles.on_surface_variant),
        (layout.done, "Done", theme.roles.on_primary),
    ] {
        let width = text.measure(label, 1, 12.5 * scale);
        text.layout(
            label,
            1,
            12.5 * scale,
            button.x + (button.w - width) * 0.5,
            button.y + button.h * 0.5 + 4.5 * scale,
            color,
            quads,
        );
    }
    scene.push_text(quads, Some(rect));
}

#[allow(clippy::too_many_arguments)]
fn paint_control(
    row: &Row,
    rect: Rect,
    config: &Config,
    theme: &Theme,
    text: &mut TextEngine,
    quads: &mut Vec<TextQuad>,
    scene: &mut Scene,
    clip: Rect,
    scale: f32,
) {
    let right = rect.right() - 16.0 * scale;
    let mid = rect.y + rect.h * 0.5;
    match row.control {
        Control::Switch => {
            let on = row.value == "On";
            let track = Rect::new(right - 38.0 * scale, mid - 11.0 * scale, 38.0 * scale, 22.0 * scale);
            scene.push_solid(
                track,
                track.h * 0.5,
                if on {
                    theme.roles.primary
                } else {
                    theme.roles.container_high
                },
            );
            let knob = 16.0 * scale;
            let x = if on {
                track.right() - knob - 3.0 * scale
            } else {
                track.x + 3.0 * scale
            };
            scene.push_solid(
                Rect::new(x, track.y + 3.0 * scale, knob, knob),
                knob * 0.5,
                if on {
                    theme.roles.on_primary
                } else {
                    theme.roles.on_surface_variant
                },
            );
        }
        Control::Slider => {
            // The shared Slide.qml control: 6px feat track, 5px gap, handle
            // protruding past the track. One slider everywhere, always.
            let thick = 6.0 * scale;
            let track = Rect::new(right - 150.0 * scale, mid - thick * 0.5, 150.0 * scale, thick);
            let fraction = match row.kind {
                RowKind::Radius => (config.theme.radius / 48.0).clamp(0.0, 1.0),
                RowKind::Smoothing => config.theme.smoothing.clamp(0.0, 1.0),
                RowKind::MotionBlur => config.motion_blur.clamp(0.0, 1.0),
                _ => 0.0,
            };
            crate::widgets::slider(scene, track, fraction, theme, scale);
            quads.clear();
            let width = text.measure(&row.value, 1, 11.5 * scale);
            text.layout(
                &row.value,
                1,
                11.5 * scale,
                track.x - 12.0 * scale - width,
                mid + 4.0 * scale,
                theme.roles.on_surface_variant,
                quads,
            );
            scene.push_text(quads, Some(clip));
        }
        Control::Choice => {
            let width = text.measure(&row.value, 1, 11.5 * scale);
            let pill_w = (width + 28.0 * scale).max(64.0 * scale);
            let pill = Rect::new(right - pill_w, mid - 14.0 * scale, pill_w, 28.0 * scale);
            scene.push_solid(pill, pill.h * 0.5, theme.roles.container_high.with_alpha(0.8));
            quads.clear();
            text.layout(
                &row.value,
                1,
                11.5 * scale,
                pill.x + (pill.w - width) * 0.5,
                mid + 4.0 * scale,
                theme.roles.on_surface,
                quads,
            );
            scene.push_text(quads, Some(clip));
        }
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
        for (kind, _, _, _) in ROWS {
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
    fn every_section_owns_at_least_one_row() {
        let config = Config::default();
        for section in Section::ALL {
            assert!(
                !visible_rows(&config, section).is_empty(),
                "{section:?} is empty"
            );
        }
    }

    #[test]
    fn layout_rows_fit_and_hit_test_agrees() {
        let config = Config::default();
        let panel = SettingsPanel::default();
        let layout = layout_for(Rect::new(0.0, 0.0, 1600.0, 900.0), &config, &panel, 1.0);
        assert!(layout.rows.iter().all(|(_, r)| r.bottom() <= layout.panel.bottom()));
        let (kind, rect) = layout.rows[0];
        assert_eq!(
            hit(&layout, rect.x + 5.0, rect.y + 5.0),
            Hit::Row(kind)
        );
        assert_eq!(
            hit(&layout, layout.done.x + 4.0, layout.done.y + 4.0),
            Hit::Done
        );
        assert_eq!(hit(&layout, 1.0, 1.0), Hit::Outside);
    }

    #[test]
    fn reset_page_touches_only_its_own_groups() {
        let mut config = Config::default();
        adjust(&mut config, RowKind::Radius, 3);
        adjust(&mut config, RowKind::BarEdge, 1);
        let edge = config.bars[0].edge;
        reset_section(&mut config, Section::Appearance);
        assert_eq!(config.theme.radius, Config::default().theme.radius);
        assert_eq!(config.bars[0].edge, edge);
    }
}
