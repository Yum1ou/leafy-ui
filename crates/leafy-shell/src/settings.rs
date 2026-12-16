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
use leafy_core::layout::{Edge, Rect};
use leafy_core::state::{WindowMode, WindowStyle};
use leafy_core::theme::Theme;
use leafy_core::wallpaper::WallpaperEffect;
use leafy_core::Color;
use crate::iconfont;
use leafy_render::{Corners, Scene, TextEngine, TextQuad};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowKind {
    ThemeMode,
    Radius,
    Smoothing,
    Animations,
    DynamicColor,
    Vividness,
    Sharp,
    UiScale,
    WindowStyle,
    MotionBlur,
    SmoothCorners,
    BlurStrength,
    BlurQuality,
    GlassOpacity,
    Refraction,
    Dispersion,
    GlassThickness,
    GlassBorder,
    GlassNoise,
    GlassBright,
    GlassContrast,
    GlassVibrancy,
    WindowMode,
    FrameShadow,
    Wallpaper,
    WallpaperImage,
    BarFloating,
    BarAutohide,
    BarOverlap,
    BarEdge,
    FloatGap,
    DockAutohide,
    DockOverlap,
    OutputRotation,
    AutoRotate,
    OutputScale,
    AdaptiveSync,
    TabletMode,
    OsdPercent,
    MusicWave,
    IconWeight,
    Gamepad,
    PadSpeed,
    PadMenu,
    PadPause,
    Clock24,
    ActionSound,
    ActionInput,
    ActionNetwork,
    ActionPower,
    ActionStart,
    ActionEditBars,
    ActionFiles,
    ActionCalendar,
    ActionLock,
    ActionClearNotifications,
    ActionResetPage,
    Info,
}

/// Rows that open another panel or a system tool instead of editing config.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsAction {
    OpenVolumeMixer,
    EditConfig,
    OpenNetwork,
    OpenPower,
    OpenStart,
    EditBars,
    OpenFiles,
    OpenCalendar,
    Lock,
    ClearNotifications,
    ResetPage,
}

pub fn action(kind: RowKind) -> Option<SettingsAction> {
    match kind {
        RowKind::ActionSound => Some(SettingsAction::OpenVolumeMixer),
        RowKind::ActionInput => Some(SettingsAction::EditConfig),
        RowKind::ActionNetwork => Some(SettingsAction::OpenNetwork),
        RowKind::ActionPower => Some(SettingsAction::OpenPower),
        RowKind::ActionStart => Some(SettingsAction::OpenStart),
        RowKind::ActionEditBars => Some(SettingsAction::EditBars),
        RowKind::ActionFiles => Some(SettingsAction::OpenFiles),
        RowKind::ActionCalendar => Some(SettingsAction::OpenCalendar),
        RowKind::ActionLock => Some(SettingsAction::Lock),
        RowKind::ActionClearNotifications => Some(SettingsAction::ClearNotifications),
        RowKind::ActionResetPage => Some(SettingsAction::ResetPage),
        _ => None,
    }
}

/// How a row is drawn and operated. A switch flips, a slider moves in steps,
/// a choice cycles through named values, info is read-only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Control {
    Switch,
    Slider,
    Choice,
    Action,
    Info,
}

/// Sidebar pages, in Glitter's `settingsIdx` order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    Appearance,
    Icons,
    Wallpaper,
    Bar,
    Windows,
    Glass,
    Display,
    Sound,
    Input,
    Network,
    Power,
    Apps,
    AppSettings,
    Notifications,
    Language,
    Accessibility,
    Game,
    Login,
    Privacy,
    About,
}

impl Section {
    pub const ALL: [Section; 16] = [
        Section::Network,
        Section::Notifications,
        Section::Appearance,
        Section::Glass,
        Section::Bar,
        Section::Windows,
        Section::Display,
        Section::Sound,
        Section::Input,
        Section::Power,
        Section::Apps,
        Section::Language,
        Section::Accessibility,
        Section::Game,
        Section::Login,
        Section::About,
    ];

    /// Sidebar group: groups are separated by a gap, like Android settings.
    pub fn group(self) -> u8 {
        match self {
            Section::Network | Section::Notifications => 0,
            Section::Appearance | Section::Glass | Section::Bar | Section::Windows => 1,
            Section::Display | Section::Sound | Section::Input | Section::Power => 2,
            Section::Apps | Section::Language | Section::Accessibility | Section::Game => 3,
            _ => 4,
        }
    }

    /// One short line under the title in the sidebar.
    pub fn sub(self) -> &'static str {
        match self {
            Section::Network => "Wi-Fi, Bluetooth",
            Section::Notifications => "Toasts, history",
            Section::Appearance => "Theme, icons, wallpaper",
            Section::Glass => "Blur, refraction, rim",
            Section::Bar => "Bars, dock, elements",
            Section::Windows => "Open animation, layout",
            Section::Display => "Rotation, scale, sync",
            Section::Sound => "Volume, output",
            Section::Input => "Pointer, shortcuts",
            Section::Power => "Power actions",
            Section::Apps => "Start menu, files, terminal",
            Section::Language => "Clock, locale",
            Section::Accessibility => "Motion, scaling",
            Section::Game => "Gamepad, automation",
            Section::Login => "Lock screen, privacy",
            _ => "Version, licence",
        }
    }

    /// Pastel icon-circle colour of the page (Android settings style).
    pub fn tint(self) -> Color {
        let hue = match self {
            Section::Network => 235.0,
            Section::Notifications => 55.0,
            Section::Appearance => 345.0,
            Section::Glass => 205.0,
            Section::Bar => 90.0,
            Section::Windows => 275.0,
            Section::Display => 75.0,
            Section::Sound => 305.0,
            Section::Input => 190.0,
            Section::Power => 145.0,
            Section::Apps => 25.0,
            Section::Language => 220.0,
            Section::Accessibility => 320.0,
            Section::Game => 160.0,
            Section::Login => 35.0,
            _ => 260.0,
        };
        Color::from_oklch(leafy_core::color::Oklch::from_hue_deg(0.82, 0.11, hue))
    }

    pub fn name(self) -> &'static str {
        match self {
            Section::Appearance => "Wallpaper & style",
            Section::Icons => "Icons",
            Section::Wallpaper => "Wallpapers",
            Section::Bar => "Bar & Dock",
            Section::Windows => "Windows & Effects",
            Section::Glass => "Glass & Blur",
            Section::Display => "Display",
            Section::Sound => "Sound",
            Section::Input => "Mouse & Keyboard",
            Section::Network => "Network",
            Section::Power => "Power & Disks",
            Section::Apps => "Apps",
            Section::AppSettings => "App Settings",
            Section::Notifications => "Notifications",
            Section::Language => "Language & Time",
            Section::Accessibility => "Accessibility",
            Section::Game => "Game & Automation",
            Section::Login => "Login & privacy",
            Section::Privacy => "Privacy",
            Section::About => "About",
        }
    }

    pub fn hint(self) -> &'static str {
        match self {
            Section::Appearance => "Theme, icons, wallpaper, corners and motion",
            Section::Icons => "Icon family and weight",
            Section::Wallpaper => "Image or shader behind everything",
            Section::Bar => "Bar and dock placement, hiding, spacing",
            Section::Windows => "How windows open, tile and decorate",
            Section::Glass => "Blur, refraction, thickness and rim",
            Section::Display => "Rotation, scale and tablet gestures",
            Section::Sound => "Volume, output and OSD feedback",
            Section::Input => "Pointer, keyboard and shortcuts",
            Section::Network => "Wi-Fi, Bluetooth and connectivity",
            Section::Power => "Battery, power actions and disks",
            Section::Apps => "Start menu, file manager, terminal and defaults",
            Section::AppSettings => "Terminal, files and per-app defaults",
            Section::Notifications => "Toasts, history and do-not-disturb",
            Section::Language => "Clock format, locale and time zone",
            Section::Accessibility => "Motion, sharp corners and scaling",
            Section::Game => "Gamepad and automation hooks",
            Section::Login => "Lock screen, history and privacy",
            Section::Privacy => "Clipboard, history and temporary files",
            Section::About => "Version, compositor and license",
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
    // Appearance
    (RowKind::ThemeMode, "Theme mode", Section::Appearance, Control::Choice),
    (RowKind::Radius, "Corner radius", Section::Appearance, Control::Slider),
    (RowKind::SmoothCorners, "Apple-style smooth corners", Section::Appearance, Control::Switch),
    (RowKind::Smoothing, "Corner smoothing", Section::Appearance, Control::Slider),
    (RowKind::Animations, "Animations", Section::Appearance, Control::Switch),
    (RowKind::MotionBlur, "Motion blur (animations)", Section::Appearance, Control::Slider),
    (RowKind::DynamicColor, "Dynamic colour from wallpaper", Section::Appearance, Control::Switch),
    (RowKind::Vividness, "Colour vividness", Section::Appearance, Control::Slider),
    (RowKind::MusicWave, "Music wave slider", Section::Appearance, Control::Switch),
    // Icons
    (RowKind::IconWeight, "Icon weight", Section::Appearance, Control::Choice),
    // Wallpapers
    (RowKind::Wallpaper, "Effect", Section::Appearance, Control::Choice),
    (RowKind::WallpaperImage, "Wallpaper file", Section::Appearance, Control::Info),
    // Bar & Dock
    (RowKind::ActionEditBars, "Edit bars and elements", Section::Bar, Control::Action),
    (RowKind::BarFloating, "Floating bar", Section::Bar, Control::Switch),
    (RowKind::BarAutohide, "Autohide bar", Section::Bar, Control::Switch),
    (RowKind::BarOverlap, "Bar hides when covered", Section::Bar, Control::Switch),
    (RowKind::BarEdge, "Bar edge", Section::Bar, Control::Choice),
    (RowKind::FloatGap, "Floating gap", Section::Bar, Control::Slider),
    (RowKind::DockAutohide, "Autohide dock", Section::Bar, Control::Switch),
    (RowKind::DockOverlap, "Dock hides when covered", Section::Bar, Control::Switch),
    // Windows
    (RowKind::WindowStyle, "Open animation", Section::Windows, Control::Choice),
    (RowKind::WindowMode, "Window layout", Section::Windows, Control::Choice),
    (RowKind::FrameShadow, "Window frame shadow", Section::Windows, Control::Switch),
    // Glass & Blur: defaults are plain Android-style blur, no refraction.
    (RowKind::BlurStrength, "Blur strength", Section::Glass, Control::Slider),
    (RowKind::BlurQuality, "Blur quality", Section::Glass, Control::Slider),
    (RowKind::GlassOpacity, "Glass opacity", Section::Glass, Control::Slider),
    (RowKind::Refraction, "Refraction", Section::Glass, Control::Slider),
    (RowKind::Dispersion, "Colour refraction", Section::Glass, Control::Slider),
    (RowKind::GlassThickness, "Glass thickness", Section::Glass, Control::Slider),
    (RowKind::GlassBorder, "Glass border thickness", Section::Glass, Control::Slider),
    (RowKind::GlassNoise, "Grain", Section::Glass, Control::Slider),
    (RowKind::GlassBright, "Brightness", Section::Glass, Control::Slider),
    (RowKind::GlassContrast, "Contrast", Section::Glass, Control::Slider),
    (RowKind::GlassVibrancy, "Vibrancy", Section::Glass, Control::Slider),
    // Display
    (RowKind::OutputRotation, "Rotation", Section::Display, Control::Choice),
    (RowKind::AutoRotate, "Auto rotate", Section::Display, Control::Switch),
    (RowKind::OutputScale, "Output scale", Section::Display, Control::Slider),
    (RowKind::AdaptiveSync, "Adaptive sync", Section::Display, Control::Switch),
    (RowKind::TabletMode, "Tablet gestures", Section::Display, Control::Switch),
    // Sound
    (RowKind::OsdPercent, "Show percent in OSD", Section::Sound, Control::Switch),
    (RowKind::ActionSound, "Volume and output", Section::Sound, Control::Action),
    // Input
    (RowKind::ActionInput, "Keyboard shortcuts", Section::Input, Control::Action),
    // Network
    (RowKind::ActionNetwork, "Wi-Fi and Bluetooth", Section::Network, Control::Action),
    // Power
    (RowKind::ActionPower, "Power actions", Section::Power, Control::Action),
    // Apps
    (RowKind::ActionStart, "Start menu and autostart", Section::Apps, Control::Action),
    // App settings
    (RowKind::ActionFiles, "File manager and terminal", Section::Apps, Control::Action),
    // Notifications
    (RowKind::ActionCalendar, "Toast history", Section::Notifications, Control::Action),
    // Language
    (RowKind::Clock24, "Clock format", Section::Language, Control::Switch),
    // Accessibility
    (RowKind::Animations, "Animations", Section::Accessibility, Control::Switch),
    (RowKind::Sharp, "Sharp corners", Section::Accessibility, Control::Switch),
    (RowKind::UiScale, "UI scale", Section::Accessibility, Control::Slider),
    (RowKind::MotionBlur, "Motion blur", Section::Accessibility, Control::Slider),
    // Game & automation
    (RowKind::Gamepad, "Gamepad pad", Section::Game, Control::Switch),
    (RowKind::PadSpeed, "Pointer speed", Section::Game, Control::Slider),
    (RowKind::PadMenu, "Pad button opens Start", Section::Game, Control::Switch),
    (RowKind::PadPause, "Pad button toggles play", Section::Game, Control::Switch),
    // Login
    (RowKind::ActionLock, "Lock screen", Section::Login, Control::Action),
    // Privacy
    (RowKind::ActionClearNotifications, "History", Section::Notifications, Control::Action),
    // About
    (RowKind::Info, "LeafyUI", Section::About, Control::Info),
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
    let dock = config
        .bars
        .iter()
        .find(|b| b.role == leafy_core::layout::Role::Dock);
    ROWS.iter()
        .map(|(kind, label, section, control)| {
            let value = match kind {
                RowKind::ThemeMode => mode_name(config.theme.mode).to_string(),
                RowKind::Radius => format!("{} px", config.theme.radius.round() as i32),
                RowKind::Smoothing => format!("{:.2}", config.theme.smoothing),
                RowKind::Animations => on_off(config.theme.animations),
                RowKind::DynamicColor => on_off(config.theme.dynamic),
                RowKind::Vividness => format!("{:.2}", config.theme.vividness),
                RowKind::Sharp => on_off(config.theme.sharp),
                RowKind::UiScale => format!("{:.2}×", config.theme.ui_scale),
                RowKind::WindowStyle => config.window_style.name().to_string(),
                RowKind::MotionBlur => if config.motion_blur < 0.01 { "Off".into() } else { format!("{:.0}%", config.motion_blur * 100.0) },
                RowKind::SmoothCorners => on_off(config.theme.smoothing > 0.05),
                RowKind::BlurStrength => format!("{} px", config.glass.blur_radius.round() as i32),
                RowKind::BlurQuality => format!("Level {}", config.glass.blur_passes),
                RowKind::GlassOpacity => format!("{:.0}%", config.glass.opacity * 100.0),
                RowKind::Refraction => if config.glass.refraction < 0.01 { "Off".into() } else { format!("{:.2}", config.glass.refraction) },
                RowKind::Dispersion => if config.glass.dispersion < 0.01 { "Off".into() } else { format!("{:.2}", config.glass.dispersion) },
                RowKind::GlassThickness => format!("{} px", config.glass.thickness.round() as i32),
                RowKind::GlassNoise => format!("{:.0}%", config.glass.noise / 0.1 * 100.0),
                RowKind::GlassBright => format!("{:.2}", config.glass.brightness),
                RowKind::GlassContrast => format!("{:.2}", config.glass.contrast),
                RowKind::GlassVibrancy => format!("{:.2}", config.glass.saturation),
                RowKind::GlassBorder => if config.glass.border < 0.1 { "Off".into() } else { format!("{:.1} px", config.glass.border) },
                RowKind::WindowMode => config.window_mode.name().to_string(),
                RowKind::FrameShadow => on_off(config.decor.frame_shadow),
                RowKind::Wallpaper => config.wallpaper.effect.name().to_string(),
                RowKind::WallpaperImage => {
                    if config.wallpaper_image.trim().is_empty() {
                        "Procedural".to_string()
                    } else {
                        std::path::Path::new(&config.wallpaper_image)
                            .file_name()
                            .map(|n| n.to_string_lossy().to_string())
                            .unwrap_or_else(|| config.wallpaper_image.clone())
                    }
                }
                RowKind::BarFloating => on_off(bar.map_or(false, |b| b.floating)),
                RowKind::BarAutohide => on_off(bar.map_or(false, |b| b.autohide)),
                RowKind::BarOverlap => on_off(bar.map_or(false, |b| b.autohide_overlap)),
                RowKind::BarEdge => bar
                    .map(|b| b.edge.name().to_string())
                    .unwrap_or_else(|| "—".into()),
                RowKind::FloatGap => format!("{} px", config.theme.float_gap.round() as i32),
                RowKind::DockAutohide => on_off(dock.map_or(false, |b| b.autohide)),
                RowKind::DockOverlap => on_off(dock.map_or(false, |b| b.autohide_overlap)),
                RowKind::OutputRotation => config.output.rotation.name().to_string(),
                RowKind::AutoRotate => on_off(config.output.auto_rotate),
                RowKind::OutputScale => format!("{:.2}×", config.output.scale),
                RowKind::AdaptiveSync => on_off(config.output.adaptive_sync),
                RowKind::TabletMode => on_off(config.theme.tablet_mode),
                RowKind::OsdPercent => on_off(config.theme.osd_percent),
                RowKind::MusicWave => on_off(config.theme.music_wave),
                RowKind::IconWeight => config.theme.icon_weight.label().to_string(),
                RowKind::Gamepad => on_off(config.theme.gamepad),
                RowKind::PadSpeed => format!("{:.2}", config.theme.pad_speed),
                RowKind::PadMenu => on_off(config.theme.pad_menu),
                RowKind::PadPause => on_off(config.theme.pad_pause),
                RowKind::Clock24 => {
                    let format = config
                        .bars
                        .iter()
                        .flat_map(|b| b.widgets())
                        .find(|w| w.kind == "clock")
                        .and_then(|w| w.get("format"))
                        .unwrap_or("%H:%M");
                    if format.contains("%H") { "24-hour".into() } else { "12-hour".into() }
                }
                RowKind::ActionSound => "Open mixer ›".into(),
                RowKind::ActionInput => "Edit config ›".into(),
                RowKind::ActionNetwork => "Open editor ›".into(),
                RowKind::ActionPower => "Open menu ›".into(),
                RowKind::ActionStart => "Open Start ›".into(),
                RowKind::ActionEditBars => "Edit ›".into(),
                RowKind::ActionFiles => "Open Files ›".into(),
                RowKind::ActionCalendar => "Open calendar ›".into(),
                RowKind::ActionLock => "Lock now ›".into(),
                RowKind::ActionClearNotifications => "Clear notifications ›".into(),
                RowKind::ActionResetPage => "Reset ›".into(),
                RowKind::Info => match section {
                    Section::Sound => "Control Center".into(),
                    Section::Input => "leafy.conf".into(),
                    Section::Network => "Control Center".into(),
                    Section::Power => "Start menu".into(),
                    Section::Apps => "Start menu".into(),
                    Section::AppSettings => "foot / xdg-open".into(),
                    Section::Notifications => "Clock panel".into(),
                    Section::Language => "Clock widget".into(),
                    Section::Login => "PAM · leafy-lock".into(),
                    Section::Privacy => "Not ported yet".into(),
                    Section::About => concat!("v", env!("CARGO_PKG_VERSION")).into(),
                    _ => "—".into(),
                },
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
    let mut list: Vec<Row> = rows(config)
        .into_iter()
        .filter(|row| row.section == section)
        .collect();
    // Every page ends with its own reset action (no global footer button).
    if section != Section::About {
        list.push(Row {
            label: "Reset this page",
            value: "Reset ›".into(),
            kind: RowKind::ActionResetPage,
            section,
            control: Control::Action,
        });
    }
    list
}

fn toggle_clock(widget: &mut leafy_core::layout::WidgetSpec) -> bool {
    if widget.kind != "clock" {
        return false;
    }
    let is_24 = widget.get("format").map_or(true, |f| f.contains("%H"));
    widget.set("format", if is_24 { "%I:%M %p" } else { "%H:%M" });
    true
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

/// Where a slider row sits, 0..1.
pub fn fraction(config: &Config, kind: RowKind) -> f32 {
    match kind {
        RowKind::Radius => config.theme.radius / 48.0,
        RowKind::Smoothing => config.theme.smoothing,
        RowKind::MotionBlur => config.motion_blur,
        RowKind::Vividness => config.theme.vividness,
        RowKind::UiScale => (config.theme.ui_scale - 0.5) / 1.5,
        RowKind::FloatGap => config.theme.float_gap / 32.0,
        RowKind::OutputScale => (config.output.scale - 0.5) / 2.5,
        RowKind::PadSpeed => config.theme.pad_speed,
        RowKind::BlurStrength => config.glass.blur_radius / 64.0,
        RowKind::BlurQuality => (config.glass.blur_passes as f32 - 1.0) / 4.0,
        RowKind::GlassOpacity => (config.glass.opacity - 0.2) / 0.8,
        RowKind::Refraction => config.glass.refraction / 2.0,
        RowKind::Dispersion => config.glass.dispersion,
        RowKind::GlassThickness => config.glass.thickness / 40.0,
        RowKind::GlassBorder => config.glass.border / 8.0,
        RowKind::GlassNoise => config.glass.noise / 0.1,
        RowKind::GlassBright => (config.glass.brightness - 0.4) / 1.0,
        RowKind::GlassContrast => (config.glass.contrast - 0.4) / 1.0,
        RowKind::GlassVibrancy => config.glass.saturation / 2.0,
        _ => 0.0,
    }
    .clamp(0.0, 1.0)
}

/// Set a slider row from a 0..1 position (click or drag on the track).
pub fn set_fraction(config: &mut Config, kind: RowKind, f: f32) -> bool {
    let f = f.clamp(0.0, 1.0);
    let q = |v: f32, step: f32| (v / step).round() * step;
    match kind {
        RowKind::Radius => config.theme.radius = q(f * 48.0, 2.0),
        RowKind::Smoothing => config.theme.smoothing = q(f, 0.05),
        RowKind::MotionBlur => config.motion_blur = q(f, 0.05),
        RowKind::Vividness => config.theme.vividness = q(f, 0.05),
        RowKind::UiScale => config.theme.ui_scale = q(0.5 + f * 1.5, 0.05),
        RowKind::FloatGap => config.theme.float_gap = q(f * 32.0, 1.0),
        RowKind::OutputScale => config.output.scale = q(0.5 + f * 2.5, 0.25),
        RowKind::PadSpeed => config.theme.pad_speed = q(f, 0.05),
        RowKind::BlurStrength => config.glass.blur_radius = q(f * 64.0, 2.0),
        RowKind::BlurQuality => config.glass.blur_passes = (1.0 + (f * 4.0).round()) as u8,
        RowKind::GlassOpacity => config.glass.opacity = q(0.2 + f * 0.8, 0.01),
        RowKind::Refraction => config.glass.refraction = q(f * 2.0, 0.05),
        RowKind::Dispersion => config.glass.dispersion = q(f, 0.02),
        RowKind::GlassThickness => config.glass.thickness = q(f * 40.0, 1.0),
        RowKind::GlassBorder => config.glass.border = q(f * 8.0, 0.25),
        RowKind::GlassNoise => config.glass.noise = q(f * 0.1, 0.002),
        RowKind::GlassBright => config.glass.brightness = q(0.4 + f, 0.02),
        RowKind::GlassContrast => config.glass.contrast = q(0.4 + f, 0.02),
        RowKind::GlassVibrancy => config.glass.saturation = q(f * 2.0, 0.04),
        _ => return false,
    }
    true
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
        RowKind::DynamicColor => config.theme.dynamic = !config.theme.dynamic,
        RowKind::Vividness => {
            config.theme.vividness = (config.theme.vividness + delta as f32 * 0.1).clamp(0.0, 1.0);
        }
        RowKind::Sharp => config.theme.sharp = !config.theme.sharp,
        RowKind::UiScale => {
            config.theme.ui_scale = (config.theme.ui_scale + delta as f32 * 0.05).clamp(0.5, 2.0);
        }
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
        RowKind::SmoothCorners => {
            config.theme.smoothing = if config.theme.smoothing > 0.05 { 0.0 } else { 0.8 };
        }
        RowKind::BlurStrength => config.glass.blur_radius = (config.glass.blur_radius + delta as f32 * 4.0).clamp(0.0, 64.0),
        RowKind::BlurQuality => config.glass.blur_passes = (config.glass.blur_passes as i32 + delta).clamp(1, 5) as u8,
        RowKind::GlassOpacity => config.glass.opacity = (config.glass.opacity + delta as f32 * 0.05).clamp(0.2, 1.0),
        RowKind::Refraction => config.glass.refraction = (config.glass.refraction + delta as f32 * 0.1).clamp(0.0, 2.0),
        RowKind::Dispersion => config.glass.dispersion = (config.glass.dispersion + delta as f32 * 0.05).clamp(0.0, 1.0),
        RowKind::GlassThickness => config.glass.thickness = (config.glass.thickness + delta as f32 * 2.0).clamp(0.0, 40.0),
        RowKind::GlassBorder => config.glass.border = (config.glass.border + delta as f32 * 0.5).clamp(0.0, 8.0),
        RowKind::GlassNoise => config.glass.noise = (config.glass.noise + delta as f32 * 0.005).clamp(0.0, 0.1),
        RowKind::GlassBright => config.glass.brightness = (config.glass.brightness + delta as f32 * 0.04).clamp(0.4, 1.4),
        RowKind::GlassContrast => config.glass.contrast = (config.glass.contrast + delta as f32 * 0.04).clamp(0.4, 1.4),
        RowKind::GlassVibrancy => config.glass.saturation = (config.glass.saturation + delta as f32 * 0.08).clamp(0.0, 2.0),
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
        RowKind::FrameShadow => {
            config.decor.frame_shadow = !config.decor.frame_shadow;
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
        RowKind::FloatGap => {
            config.theme.float_gap = (config.theme.float_gap + delta as f32).clamp(0.0, 32.0);
        }
        RowKind::DockAutohide => {
            if let Some(dock) = config
                .bars
                .iter_mut()
                .find(|b| b.role == leafy_core::layout::Role::Dock)
            {
                dock.autohide = !dock.autohide;
            }
        }
        RowKind::DockOverlap => {
            if let Some(dock) = config
                .bars
                .iter_mut()
                .find(|b| b.role == leafy_core::layout::Role::Dock)
            {
                dock.autohide_overlap = !dock.autohide_overlap;
                if dock.autohide_overlap {
                    dock.autohide = true;
                }
            }
        }
        RowKind::TabletMode => config.theme.tablet_mode = !config.theme.tablet_mode,
        RowKind::OsdPercent => config.theme.osd_percent = !config.theme.osd_percent,
        RowKind::MusicWave => config.theme.music_wave = !config.theme.music_wave,
        RowKind::IconWeight => {
            config.theme.icon_weight = cycle(
                &[IconWeight::Fill, IconWeight::Bold],
                config.theme.icon_weight,
                delta,
            );
        }
        RowKind::Gamepad => config.theme.gamepad = !config.theme.gamepad,
        RowKind::PadSpeed => {
            config.theme.pad_speed = (config.theme.pad_speed + delta as f32 * 0.1).clamp(0.0, 1.0);
        }
        RowKind::PadMenu => config.theme.pad_menu = !config.theme.pad_menu,
        RowKind::PadPause => config.theme.pad_pause = !config.theme.pad_pause,
        RowKind::AutoRotate => config.output.auto_rotate = !config.output.auto_rotate,
        RowKind::OutputScale => {
            config.output.scale = (config.output.scale + delta as f32 * 0.05).clamp(0.5, 3.0);
        }
        RowKind::AdaptiveSync => config.output.adaptive_sync = !config.output.adaptive_sync,
        RowKind::Clock24 => {
            let mut changed = false;
            for bar in &mut config.bars {
                for widget in &mut bar.start.widgets {
                    changed |= toggle_clock(widget);
                }
                for widget in &mut bar.center.widgets {
                    changed |= toggle_clock(widget);
                }
                for widget in &mut bar.end.widgets {
                    changed |= toggle_clock(widget);
                }
            }
            if !changed {
                return false;
            }
        }
        RowKind::ActionSound
        | RowKind::ActionInput
        | RowKind::ActionNetwork
        | RowKind::ActionPower
        | RowKind::ActionStart
        | RowKind::ActionEditBars
        | RowKind::ActionFiles
        | RowKind::ActionCalendar
        | RowKind::ActionLock
        | RowKind::ActionClearNotifications
        | RowKind::ActionResetPage
        | RowKind::WallpaperImage
        | RowKind::Info => return false,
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
            reset_section(config, Section::Icons);
            reset_section(config, Section::Wallpaper);
            config.theme.mode = defaults.theme.mode;
            config.theme.radius = defaults.theme.radius;
            config.theme.smoothing = defaults.theme.smoothing;
            config.theme.animations = defaults.theme.animations;
            config.theme.dynamic = defaults.theme.dynamic;
            config.theme.vividness = defaults.theme.vividness;
            config.theme.music_wave = defaults.theme.music_wave;
            config.motion_blur = defaults.motion_blur;
        }
        Section::Icons => config.theme.icon_weight = defaults.theme.icon_weight,
        Section::Glass => {
            let d = defaults.glass;
            config.glass.blur_radius = d.blur_radius;
            config.glass.blur_passes = d.blur_passes;
            config.glass.opacity = d.opacity;
            config.glass.refraction = d.refraction;
            config.glass.dispersion = d.dispersion;
            config.glass.thickness = d.thickness;
            config.glass.border = d.border;
            config.glass.noise = d.noise;
            config.glass.brightness = d.brightness;
            config.glass.contrast = d.contrast;
            config.glass.saturation = d.saturation;
        }
        Section::Windows => {
            config.window_style = defaults.window_style;
            config.motion_blur = defaults.motion_blur;
            config.window_mode = defaults.window_mode;
            config.decor.frame_shadow = defaults.decor.frame_shadow;
        }
        Section::Wallpaper => {
            config.wallpaper = defaults.wallpaper;
            config.wallpaper_image = defaults.wallpaper_image;
            config.theme.dynamic = defaults.theme.dynamic;
        }
        Section::Bar => {
            config.theme.float_gap = defaults.theme.float_gap;
            if let (Some(bar), Some(default)) =
                (config.bars.first_mut(), defaults.bars.first())
            {
                bar.floating = default.floating;
                bar.autohide = default.autohide;
                bar.autohide_overlap = default.autohide_overlap;
                bar.edge = default.edge;
            }
            if let (Some(dock), Some(default)) = (
                config
                    .bars
                    .iter_mut()
                    .find(|b| b.role == leafy_core::layout::Role::Dock),
                defaults
                    .bars
                    .iter()
                    .find(|b| b.role == leafy_core::layout::Role::Dock),
            ) {
                dock.autohide = default.autohide;
                dock.autohide_overlap = default.autohide_overlap;
            }
        }
        Section::Display => {
            config.output.rotation = defaults.output.rotation;
            config.output.auto_rotate = defaults.output.auto_rotate;
            config.output.scale = defaults.output.scale;
            config.output.adaptive_sync = defaults.output.adaptive_sync;
            config.theme.tablet_mode = defaults.theme.tablet_mode;
        }
        Section::Sound => config.theme.osd_percent = defaults.theme.osd_percent,
        Section::Language => {
            for bar in &mut config.bars {
                for widget in &mut bar.start.widgets {
                    if widget.kind == "clock" {
                        widget.set("format", "%H:%M");
                    }
                }
                for widget in &mut bar.center.widgets {
                    if widget.kind == "clock" {
                        widget.set("format", "%H:%M");
                    }
                }
                for widget in &mut bar.end.widgets {
                    if widget.kind == "clock" {
                        widget.set("format", "%H:%M");
                    }
                }
            }
        }
        Section::Accessibility => {
            config.theme.animations = defaults.theme.animations;
            config.theme.sharp = defaults.theme.sharp;
            config.theme.ui_scale = defaults.theme.ui_scale;
            config.motion_blur = defaults.motion_blur;
        }
        Section::Game => {
            config.theme.gamepad = defaults.theme.gamepad;
            config.theme.pad_speed = defaults.theme.pad_speed;
            config.theme.pad_menu = defaults.theme.pad_menu;
            config.theme.pad_pause = defaults.theme.pad_pause;
        }
        Section::Input
        | Section::Network
        | Section::Power
        | Section::Apps
        | Section::AppSettings
        | Section::Notifications
        | Section::Login
        | Section::Privacy
        | Section::About => {}
    }
}

/// Geometry shared by painting and hit testing.
pub struct Layout {
    pub panel: Rect,
    pub header: Rect,
    pub sidebar: Vec<Rect>,
    pub rows: Vec<(RowKind, Rect)>,
    pub close: Rect,
    pub footer: Rect,
    pub content: Rect,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    Section(Section),
    Row(RowKind),
    Close,
    Outside,
    Chrome,
}

pub fn layout_for(screen: Rect, config: &Config, panel: &SettingsPanel, scale: f32) -> Layout {
    let width = (980.0 * scale).min(screen.w * 0.92);
    let height = (800.0 * scale).min(screen.h * 0.94);
    let rect = Rect::new(
        screen.x + (screen.w - width) * 0.5,
        screen.y + (screen.h - height) * 0.5,
        width,
        height,
    );
    let pad = 24.0 * scale;
    let header = Rect::new(rect.x, rect.y, rect.w, 40.0 * scale);
    let footer = Rect::new(rect.x, rect.bottom() - 18.0 * scale, rect.w, 18.0 * scale);
    let sidebar_w = (280.0 * scale).min(rect.w * 0.3);
    // Sidebar: grouped cards that shrink to fit short screens.
    let groups = Section::ALL.last().map_or(0, |s| s.group()) as f32;
    let group_gap = 12.0 * scale;
    let item_gap = 2.0 * scale;
    let avail = rect.h - 48.0 * scale - footer.h - groups * group_gap;
    let n = Section::ALL.len() as f32;
    let item_h = (avail / n - item_gap).clamp(26.0 * scale, 46.0 * scale);
    let mut sy = rect.y + 48.0 * scale;
    let mut last_group = Section::ALL[0].group();
    let sidebar = Section::ALL
        .iter()
        .map(|section| {
            if section.group() != last_group {
                last_group = section.group();
                sy += group_gap;
            }
            let r = Rect::new(rect.x + 16.0 * scale, sy, sidebar_w - 16.0 * scale, item_h);
            sy += item_h + item_gap;
            r
        })
        .collect();
    let content = Rect::new(
        rect.x + sidebar_w + pad,
        rect.y + 44.0 * scale,
        rect.w - sidebar_w - pad * 2.0,
        footer.y - rect.y - 48.0 * scale,
    );
    // Rows sit under a large title; they are touching cards (3 px apart).
    let top = content.y + 74.0 * scale;
    let count_rows = visible_rows(config, panel.section).len().max(1) as f32;
    let row_h = ((footer.y - top - 10.0 * scale) / count_rows - 3.0 * scale).clamp(38.0 * scale, 58.0 * scale);
    let rows = visible_rows(config, panel.section)
        .into_iter()
        .enumerate()
        .map(|(index, row)| {
            (
                row.kind,
                Rect::new(content.x, top + index as f32 * (row_h + 3.0 * scale), content.w, row_h),
            )
        })
        .collect();
    let close = Rect::new(rect.x + 18.0 * scale, rect.y + 14.0 * scale, 14.0 * scale, 14.0 * scale);
    Layout {
        panel: rect,
        header,
        close,
        sidebar,
        rows,
        footer,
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
    if layout.close.contains(x, y) {
        return Hit::Close;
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

    scene.push_shadow_off(rect, 12.0 * scale,
        corner,
        Color::BLACK.with_alpha(0.35),
        34.0 * scale,
    );
    scene.push_glass(rect, corner, theme.panel_glass(theme.roles.container, 0.96));

    // Title bar: window controls in the accent colour and a centred title,
    // the same language as every other LeafyUI window.
    let dot = layout.close.w;
    for (i, c) in [theme.roles.primary, theme.roles.primary.with_alpha(0.6), theme.roles.primary.with_alpha(0.35)].into_iter().enumerate() {
        scene.push_solid(
            Rect::new(layout.close.x + i as f32 * (dot + 8.0 * scale), layout.close.y, dot, dot),
            dot * 0.5,
            c,
        );
    }
    quads.clear();
    let title = "Settings";
    let tw = text.measure(title, 1, 13.0 * scale);
    text.layout(
        title,
        1,
        13.0 * scale,
        rect.x + (rect.w - tw) * 0.5,
        rect.y + 25.0 * scale,
        theme.roles.on_surface_variant,
        quads,
    );
    scene.push_text(quads, Some(rect));

    // Sidebar: grouped cards like Android settings. Items of one group touch
    // (small inner corners); the first/last of a group keep big outer ones.
    // Each page has a pastel icon circle, a title and a one-line subtitle.
    let icon_w = config.theme.icon_weight;
    for (index, section) in Section::ALL.iter().enumerate() {
        let item = layout.sidebar[index];
        let selected = *section == panel.section;
        let first = index == 0 || Section::ALL[index - 1].group() != section.group();
        let last = index + 1 == Section::ALL.len() || Section::ALL[index + 1].group() != section.group();
        let big = (item.h * 0.36).min(18.0 * scale);
        let small = 5.0 * scale;
        let corners = Corners {
            tl: if first { big } else { small },
            tr: if first { big } else { small },
            bl: if last { big } else { small },
            br: if last { big } else { small },
        };
        scene.push_solid_corners(
            item,
            corners,
            if selected {
                theme.roles.secondary_container
            } else {
                theme.roles.container_low.with_alpha(0.55)
            },
        );
        let fg = if selected { theme.roles.on_secondary_container } else { theme.roles.on_surface };
        let sub_fg = if selected { theme.roles.on_secondary_container.with_alpha(0.75) } else { theme.roles.on_surface_variant };
        let circle = (item.h * 0.66).min(32.0 * scale);
        let cx = item.x + 10.0 * scale;
        let cy = item.y + (item.h - circle) * 0.5;
        scene.push_solid(Rect::new(cx, cy, circle, circle), circle * 0.5, section.tint());
        let d = circle * 0.58;
        iconfont::draw(
            scene,
            text,
            Rect::new(cx + (circle - d) * 0.5, cy + (circle - d) * 0.5, d, d),
            section_glyph(*section),
            icon_w,
            Color::rgb(34, 34, 48),
        );
        quads.clear();
        let tx = cx + circle + 12.0 * scale;
        let two_lines = item.h >= 38.0 * scale;
        let title_base = if two_lines { item.y + item.h * 0.42 } else { item.y + item.h * 0.5 + 4.5 * scale };
        text.layout(section.name(), 1, 13.5 * scale, tx, title_base, fg, quads);
        if two_lines {
            text.layout(section.sub(), 0, 11.0 * scale, tx, item.y + item.h * 0.72, sub_fg, quads);
        }
        scene.push_text(quads, Some(rect));
    }

    // Large page title, like Settings on Android 16.
    quads.clear();
    text.layout(
        panel.section.name(),
        1,
        28.0 * scale,
        layout.content.x + 4.0 * scale,
        layout.content.y + 34.0 * scale,
        theme.roles.on_surface,
        quads,
    );
    text.layout(
        panel.section.hint(),
        0,
        12.5 * scale,
        layout.content.x + 4.0 * scale,
        layout.content.y + 56.0 * scale,
        theme.roles.on_surface_variant,
        quads,
    );
    scene.push_text(quads, Some(rect));

    // Rows are segmented cards: big outer corners, small inner ones.
    let visible = visible_rows(config, panel.section);
    let count = visible.len();
    for (index, (row, (_, row_rect))) in visible.iter().zip(layout.rows.iter()).enumerate() {
        let selected = index == panel.selected;
        let big = row_rect.h * 0.5;
        let small = 6.0 * scale;
        let corners = Corners {
            tl: if index == 0 { big } else { small },
            tr: if index == 0 { big } else { small },
            bl: if index + 1 == count { big } else { small },
            br: if index + 1 == count { big } else { small },
        };
        scene.push_solid_corners(
            *row_rect,
            corners,
            if selected {
                theme.roles.secondary_container.with_alpha(0.55)
            } else {
                theme.roles.container_low.with_alpha(0.6)
            },
        );
        quads.clear();
        text.layout(
            row.label,
            1,
            14.5 * scale,
            row_rect.x + 20.0 * scale,
            row_rect.y + row_rect.h * 0.5 + 5.0 * scale,
            theme.roles.on_surface,
            quads,
        );
        scene.push_text(quads, Some(rect));
        paint_control(row, *row_rect, config, theme, text, quads, scene, rect, scale);
    }

}

/// Slider track of a settings row (also used to turn a click into a value).
pub fn slider_track(rect: Rect, scale: f32) -> Rect {
    let thick = 22.0 * scale;
    let w = 240.0 * scale;
    Rect::new(rect.right() - 20.0 * scale - w, rect.y + (rect.h - thick) * 0.5, w, thick)
}

fn section_glyph(section: Section) -> char {
    use crate::iconfont::glyph as g;
    match section {
        Section::Appearance => g::PALETTE,
        Section::Icons => g::SQUARES,
        Section::Wallpaper => g::IMAGE,
        Section::Bar => g::SLIDERS,
        Section::Windows => g::DESKTOP,
        Section::Glass => g::EYEDROPPER,
        Section::Display => g::DESKTOP,
        Section::Sound => g::SPEAKER_HIGH,
        Section::Input => g::SLIDERS,
        Section::Network => g::WIFI_HIGH,
        Section::Power => g::POWER,
        Section::Apps => g::SQUARES,
        Section::AppSettings => g::TERMINAL,
        Section::Notifications => g::BELL,
        Section::Language => g::GLOBE,
        Section::Accessibility => g::SPARKLE,
        Section::Game => g::LEAF,
        Section::Login => g::LOCK,
        Section::Privacy => g::CLIPBOARD,
        Section::About => g::GEAR,
    }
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
            let track = Rect::new(right - 52.0 * scale, mid - 16.0 * scale, 52.0 * scale, 32.0 * scale);
            scene.push_solid(
                track,
                track.h * 0.5,
                if on { theme.roles.primary } else { theme.roles.surface_variant },
            );
            let knob = if on { 24.0 } else { 16.0 } * scale;
            let x = if on { track.right() - 4.0 * scale - knob } else { track.x + 8.0 * scale };
            scene.push_solid(
                Rect::new(x, mid - knob * 0.5, knob, knob),
                knob * 0.5,
                if on { theme.roles.on_primary } else { theme.roles.outline },
            );
        }
        Control::Slider => {
            // The shared Slide.qml control: 6px feat track, 5px gap, handle
            // protruding past the track. One slider everywhere, always.
            let track = slider_track(rect, scale);
            let fraction = fraction(config, row.kind);
            crate::widgets::slider_dotted(scene, track, fraction, theme, scale);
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
            let pill = Rect::new(right - pill_w, mid - 16.0 * scale, pill_w, 32.0 * scale);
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
        Control::Action | Control::Info => {
            let width = text.measure(&row.value, 1, 11.5 * scale);
            quads.clear();
            text.layout(
                &row.value,
                1,
                11.5 * scale,
                right - width,
                mid + 4.0 * scale,
                if matches!(row.control, Control::Action) {
                    theme.roles.primary
                } else {
                    theme.roles.on_surface_variant
                },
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
        for (kind, _, _, control) in ROWS {
            if matches!(control, Control::Info | Control::Action) {
                continue;
            }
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
            hit(&layout, layout.close.x + 2.0, layout.close.y + 2.0),
            Hit::Close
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
