//! Settings — a real window, not a dialog with one list.
//!
//! Left sidebar with sections, a content pane whose rows are actual Material
//! controls (switches, sliders, choice pills), a footer with the two actions a
//! settings window needs (reset this page, done) and full keyboard operation.
//!
//! Every row reads and writes `Config` directly; there is no shadow copy that
//! could drift. `Shell::key` and the pointer handlers both call `activate` or
//! `adjust`, so clicking and pressing a key cannot diverge.

use leafy_core::config::{Config, IconStyle, IconWeight, ModeSetting};
use leafy_core::layout::{Edge, Rect};
use leafy_core::state::{WindowMode, WindowStyle};
use leafy_core::theme::Theme;
use leafy_core::wallpaper::WallpaperEffect;
use leafy_core::Color;
use crate::iconfont;
use leafy_render::{Corners, Scene, TextEngine, TextQuad};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RowKind {
    ThemeMode,
    Language,
    Radius,
    Smoothing,
    Animations,
    DynamicColor,
    Vividness,
    Accent,
    AccentHue,
    Scheme,
    BgSaturation,
    BgLightness,
    Amoled,
    Sharp,
    UiScale,
    WindowStyle,
    MotionBlur,
    /// Springs, a curve or none; the user's curve; the speed.
    MotionKind,
    MotionCurve,
    MotionSpeed,
    CursorSystem,
    CursorCutout,
    CursorStem,
    CursorSize,
    CursorImage,
    CursorShake,
    NaturalScroll,
    SmoothWheel,
    Bounce,
    TapToClick,
    DisableWhileTyping,
    LeftHanded,
    PointerAccel,
    PointerSpeed,
    ScrollSpeed,
    CursorShakeFlips,
    CursorLight,
    KeyRepeat,
    KbLayout,
    CursorShakeSize,
    CursorTail,
    CursorBlur,
    WindowJelly,
    Xwayland,
    WindowGlide,
    MinimizeEffect,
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
    AccentBorder,
    AccentAll,
    DecorMode,
    DecorSide,
    DecorStyle,
    DecorCompact,
    DecorAutohide,
    TiledBars,
    DecorBorder,
    DecorRounding,
    DimInactive,
    DimStrength,
    InactiveOpacity,
    NotifMax,
    NotifMark,
    NotifIcons,
    NotifLines,
    DockEdge,
    DockAlign,
    WallSpeed,
    WallIntensity,
    WallRipples,
    /// A named theme (`palettes`), and the one for the day.
    Palette,
    PaletteDay,
    OwnPalette,
    /// One of the three effects over the wallpaper.
    WallFx(u8),
    WallLook,
    WallParallax,
    WallPulse,
    WallMusic,
    WallFxBattery,
    WallPerTheme,
    WallHidden,
    WindowBlur,
    SeeWindows,
    GlassFps,
    /// Everything flat and light at once (`leafy_core::ultra`).
    Ultra,
    /// `appset::PREFS[i]`; `LIST` = all of them.
    App(u8),
    /// A heading, and a group folded into one row (`GROUPS[i]`).
    Head(u8),
    Fold(u8),
    Wallpaper,
    WallpaperImage,
    BarFloating,
    BarAutohide,
    BarOverlap,
    BarEdge,
    FloatGap,
    DockAutohide,
    BarAccent,
    BarAccentPx,
    DockAccentPx,
    DockOverlap,
    OutputRotation,
    AutoRotate,
    OutputScale,
    AdaptiveSync,
    TabletMode,
    Brightness,
    NightLight,
    NightWarmth,
    NightSchedule,
    ScreenTimeout,
    Awake,
    LowBattery,
    /// Battery saver (`leafy_core::saver`): the switch, when it comes on by
    /// itself, and what it turns down.
    Saver,
    SaverAuto,
    SaverCpu,
    SaverStill,
    SaverFlat,
    SaverCalm,
    SaverDim,
    SaverScreen,
    Resolution,
    DrawerStyle,
    StartStyle,
    StartTiles,
    BatteryStyle,
    HomeLabels,
    HomeDock,
    SplitShade,
    TapSleep,
    HomeIcon,
    HomeCols,
    HomeRows,
    HomeLocked,
    DrawerIcon,
    DrawerCols,
    DrawerLabels,
    DrawerFill,
    DrawerSearch,
    DesktopIcons,
    DesktopEndings,
    DesktopPack,
    DesktopSize,
    WidgetBg,
    IconPack,
    /// Which emoji (`emojiset`).
    Emoji,
    IconTint,
    /// Of the icon (0), of its background (1).
    IconColor(u8),
    /// The gesture handle's width and height and its strip's height (0..2).
    NavSize(u8),
    /// Colours of the handle and of the strip.
    NavColor(u8),
    IconFill,
    IconPlate,
    GestureHandle,
    RecentsStyle,
    OsdPercent,
    MusicWave,
    IconWeight,
    Gamepad,
    PadSpeed,
    PadMenu,
    PadPause,
    PadLayout,
    RomDir,
    /// `leafy_browser::OPTIONS[i]`.
    Browser(u8),
    BrowserLayout,
    BrowserFonts,
    Clock24,
    /// System state (`sysstate`), not config.
    Volume,
    /// An output (sink) or input (source) device, by its index in the list;
    /// `LIST` in `ROWS` stands for the whole list.
    OutputDevice(u8),
    /// The volume of an app that plays; `LIST` = all.
    AppVolume(u8),
    MicVolume,
    MicMute,
    InputDevice(u8),
    SoundsOn,
    /// XDG sound theme (`sounds::themes`).
    SoundTheme,
    SoundsVolume,
    /// `sounds::CATALOG[i]`; `LIST` = every event.
    SoundEvent(u8),
    PowerProfile,
    Ntp,
    Timezone,
    /// An app that sent notifications (or is blocked); `LIST` = all.
    NotifApp(u8),
    /// A hidden or renamed app: pressing puts it back (hidden ones first).
    ChangedApp(u8),
    /// Addon by its place in `addons::list`.
    Addon(u8),
    AddonsHint,
    AddonsFolder,
    AddonNew,
    AppsHint,
    /// A row of `syspage`; `LIST` = all of its page.
    Sys(Section, u8),
    /// Block an app's notifications by its name (asks for it).
    BlockApp,
    FocusFollows,
    WindowGap,
    Workspaces,
    /// One of the four, upper left first.
    HotCorner(u8),
    SearchEdge,
    SearchAt,
    HotCommand,
    ColorFilter,
    Magnifier,
    MouseKeys,
    LockClock,
    LockMedia,
    LockBattery,
    LockDate,
    LockNotifs,
    LockOnBlank,
    LoginEdit,
    LoginPreview,
    LoginBlur,
    LoginDim,
    LoginHide,
    LoginIdle,
    LoginPin,
    LoginOnLock,
    LoginMessage,
    PlayOn,
    /// An automation (`LIST` = all of them), and adding one of each kind.
    Automations,
    RestoreApps,
    Dnd,
    ActionStore,
    ActionSound,
    ActionInput,
    /// The window with the equalizer.
    SoundFx,
    ActionNetwork,
    ActionPower,
    ActionStart,
    ActionEditBars,
    ActionFiles,
    ActionCalendar,
    ActionLock,
    /// The plain leaf again (`leafy_core::pride`).
    PrideOff,
    FetchLogo,
    FetchStyle,
    FetchAuto,
    UpdateCheck,
    UpdateNow,
    Credit,
    ActionClearNotifications,
    ActionResetPage,
    Info,
}

/// Rows that open another panel or a system tool instead of editing config.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsAction {
    OpenVolumeMixer,
    OpenStore,
    Update,
    Automations,
    /// The window with the wallpapers.
    PickWallpaper,
    /// Ask for text, then [`answer`].
    Ask(RowKind),
    Shortcuts,
    SoundFx,
    OpenNetwork,
    OpenPower,
    OpenStart,
    EditBars,
    OpenFiles,
    OpenCalendar,
    /// Pick a PNG for the pointer: the gallery, with its "Use as cursor".
    PickCursor,
    Lock,
    /// Leafy Login's editor, or its preview.
    Login { edit: bool },
    ClearNotifications,
    ResetPage,
    /// The folder of the addons, and an example put in it first.
    Addons { new: bool },
}

pub fn action(kind: RowKind) -> Option<SettingsAction> {
    match kind {
        RowKind::ActionSound => Some(SettingsAction::OpenVolumeMixer),
        RowKind::ActionStore => Some(SettingsAction::OpenStore),
        RowKind::UpdateNow => Some(SettingsAction::Update),
        RowKind::BlockApp | RowKind::OwnPalette | RowKind::HotCommand | RowKind::RomDir | RowKind::BrowserFonts | RowKind::LoginMessage => Some(SettingsAction::Ask(kind)),
        RowKind::LoginEdit | RowKind::LoginPreview => Some(SettingsAction::Login { edit: kind == RowKind::LoginEdit }),
        RowKind::Automations => Some(SettingsAction::Automations),
        RowKind::WallpaperImage => Some(SettingsAction::PickWallpaper),
        RowKind::Sys(s, i) if matches!(crate::syspage::item(s, i).map(|x| x.act), Some(crate::syspage::Act::Ask { .. })) => Some(SettingsAction::Ask(kind)),
        RowKind::ActionInput => Some(SettingsAction::Shortcuts),
        RowKind::SoundFx => Some(SettingsAction::SoundFx),
        RowKind::ActionNetwork => Some(SettingsAction::OpenNetwork),
        RowKind::ActionPower => Some(SettingsAction::OpenPower),
        RowKind::ActionStart => Some(SettingsAction::OpenStart),
        RowKind::ActionEditBars => Some(SettingsAction::EditBars),
        RowKind::ActionFiles => Some(SettingsAction::OpenFiles),
        RowKind::ActionCalendar => Some(SettingsAction::OpenCalendar),
        RowKind::CursorImage => Some(SettingsAction::PickCursor),
        RowKind::AddonsFolder => Some(SettingsAction::Addons { new: false }),
        RowKind::AddonNew => Some(SettingsAction::Addons { new: true }),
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
    /// Colours to pick from (`accent::swatches`).
    Swatches,
    /// The user's animation curve, as an equaliser (`curve_box`).
    Curve,
    Head,
    Fold,
}

/// Sidebar pages, in Glitter's `settingsIdx` order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Section {
    Appearance,
    Icons,
    Wallpaper,
    Bar,
    Windows,
    Glass,
    Display,
    Tablet,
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
    Addons,
}

impl Section {
    pub const ALL: [Section; 17] = [
        Section::Network,
        Section::Notifications,
        Section::Appearance,
        Section::Bar,
        Section::Windows,
        Section::Display,
        Section::Tablet,
        Section::Sound,
        Section::Input,
        Section::Power,
        Section::Apps,
        Section::AppSettings,
        Section::Addons,
        Section::Language,
        Section::Accessibility,
        Section::Login,
        Section::About,
    ];

    /// The page that has what this one had (some were joined).
    pub fn page(self) -> Section {
        match self {
            Section::Icons | Section::Glass | Section::Wallpaper => Section::Appearance,
            Section::Game => Section::Input,
            Section::Privacy => Section::Login,
            s => s,
        }
    }

    /// A page by its name in English, small letters (old names too).
    pub fn by_name(name: &str) -> Option<Section> {
        let name = name.to_lowercase();
        Self::ALL.into_iter().chain([Section::Icons, Section::Glass, Section::Wallpaper, Section::Game, Section::Privacy]).find(|s| format!("{s:?}").to_lowercase() == name).map(Section::page)
    }

    /// Sidebar group: groups are separated by a gap, like Android settings.
    pub fn group(self) -> u8 {
        match self {
            Section::Network | Section::Notifications => 0,
            Section::Appearance | Section::Icons | Section::Glass | Section::Bar | Section::Windows => 1,
            Section::Display | Section::Tablet | Section::Sound | Section::Input | Section::Power => 2,
            Section::Apps | Section::AppSettings | Section::Addons | Section::Language | Section::Accessibility | Section::Game => 3,
            _ => 4,
        }
    }

    /// One short line under the title in the sidebar.
    pub fn sub(self) -> &'static str {
        leafy_core::i18n::t(match self {
            Section::Network => "Wi-Fi, Bluetooth, DNS, VPN",
            Section::Notifications => "Toasts, history",
            Section::Appearance => "Theme, icons, glass",
            Section::AppSettings => "Files, Music, Recorder…",
            Section::Addons => "Own elements, tiles, looks",
            Section::Glass => "Blur, refraction, rim",
            Section::Bar => "Bars, dock, elements",
            Section::Windows => "Open animation, layout",
            Section::Display => "Brightness, night light, rotation",
            Section::Tablet => "Gestures, drawer, recents",
            Section::Sound => "Volume, output",
            Section::Input => "Pointer, shortcuts, gamepad",
            Section::Power => "Battery, disks, printers",
            Section::Apps => "Default apps, automation",
            Section::Language => "Clock, locale",
            Section::Icons => "Icon family, app icons",
            Section::Accessibility => "Motion, scaling",
            Section::Game => "Gamepad, automation",
            Section::Login => "Lock screen, privacy",
            _ => "Version, licence",
        })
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
            Section::Tablet => 120.0,
            Section::Sound => 305.0,
            Section::Input => 190.0,
            Section::Power => 145.0,
            Section::Apps => 25.0,
            Section::Language => 220.0,
            Section::Addons => 330.0,
            Section::Accessibility => 320.0,
            Section::Game | Section::AppSettings => 160.0,
            Section::Login => 35.0,
            _ => 260.0,
        };
        Color::from_oklch(leafy_core::color::Oklch::from_hue_deg(0.82, 0.11, hue))
    }

    pub fn name(self) -> &'static str {
        leafy_core::i18n::t(match self {
            Section::Appearance => "Wallpaper & style",
            Section::Icons => "Icons",
            Section::Wallpaper => "Wallpapers",
            Section::Bar => "Bar & Dock",
            Section::Windows => "Windows & Effects",
            Section::Glass => "Glass & Blur",
            Section::Display => "Display",
            Section::Tablet => "Tablet",
            Section::Sound => "Sound",
            Section::Input => "Mouse & Keyboard",
            Section::Network => "Network",
            Section::Power => "Power & Disks",
            Section::Apps => "Apps",
            Section::AppSettings => "Leafy apps",
            Section::Addons => "Addons",
            Section::Notifications => "Notifications",
            Section::Language => "Language & Time",
            Section::Accessibility => "Accessibility",
            Section::Game => "Game & Automation",
            Section::Login => "Login & privacy",
            Section::Privacy => "Privacy",
            Section::About => "About",
        })
    }

    pub fn hint(self) -> &'static str {
        leafy_core::i18n::t(match self {
            Section::Appearance => "Theme, wallpaper, icons, glass and motion",
            Section::Icons => "Icon family, app icons and colours",
            Section::Wallpaper => "Image or shader behind everything",
            Section::Bar => "Bar and dock placement, hiding, spacing",
            Section::Windows => "How windows open, tile and decorate",
            Section::Glass => "Blur, refraction, thickness and rim",
            Section::Display => "Brightness, night light, rotation and scale",
            Section::Tablet => "Android-style tablet mode: gestures, app drawer and recents",
            Section::Sound => "Volume, output and OSD feedback",
            Section::Input => "Pointer, keyboard, shortcuts and gamepad",
            Section::Network => "Wi-Fi, Bluetooth and connectivity",
            Section::Power => "Battery, power actions and disks",
            Section::Apps => "Default apps, autostart and automation",
            Section::Addons => "Elements of the bar, tiles and looks made by you or others",
            Section::AppSettings => "The settings of every Leafy app in one place",
            Section::Notifications => "Toasts, history and do-not-disturb",
            Section::Language => "Clock format, locale and time zone",
            Section::Accessibility => "Motion, sharp corners and scaling",
            Section::Game => "Gamepad and automation hooks",
            Section::Login => "Lock screen, history and privacy",
            Section::Privacy => "Clipboard, history and temporary files",
            Section::About => "Version, compositor and license",
        })
    }
}

#[derive(Clone)]
pub struct Row {
    /// Translated; a device or app row carries its own name.
    pub label: std::borrow::Cow<'static, str>,
    pub value: String,
    /// A switch's state, read before `value` is translated ("On" is
    /// "Wł." in Polish: comparing the text left every switch looking off).
    pub on: bool,
    pub kind: RowKind,
    pub section: Section,
    pub control: Control,
    /// In an unfolded group.
    pub inset: bool,
}

pub struct SettingsPanel {
    pub open: bool,
    pub section: Section,
    /// Index into `visible_rows`, kept across section changes.
    pub selected: usize,
    /// Drawn as the content of a real window (`leafy-app settings`): the
    /// compositor gives the frame and title bar, so no card or fake bar.
    pub windowed: bool,
    /// Something is searched for: the results are drawn over this page.
    pub searching: bool,
    pub anim: SettingsAnim,
}

/// Motion state the settings window feeds in (the shell panel leaves it at
/// rest): the sidebar highlight gliding between pages, the page rising in,
/// switches sliding, hover.
#[derive(Clone, Debug)]
pub struct SettingsAnim {
    /// Page the highlight leaves and how far it is (0 → 1).
    pub from: Option<(Section, f32)>,
    /// New page entrance, 0 → 1 (1 = at rest).
    pub page: f32,
    /// Knob position per switch, 0 (off) → 1 (on).
    pub knobs: std::collections::HashMap<RowKind, f32>,
    pub hover: Option<(f32, f32)>,
    /// Content scroll for long pages, px.
    pub scroll: f32,
    /// Sidebar scroll, px: the categories keep their size and the list
    /// scrolls when the window is too short for it.
    pub side_scroll: f32,
}

impl Default for SettingsAnim {
    fn default() -> Self {
        Self { from: None, page: 1.0, knobs: Default::default(), hover: None, scroll: 0.0, side_scroll: 0.0 }
    }
}

impl Default for SettingsPanel {
    fn default() -> Self {
        Self {
            open: false,
            section: Section::Appearance,
            selected: 0,
            windowed: false,
            searching: false,
            anim: SettingsAnim::default(),
        }
    }
}

const ICON_CHOICES: [(IconStyle, IconWeight); 4] = [
    (IconStyle::Phosphor, IconWeight::Fill),
    (IconStyle::Phosphor, IconWeight::Bold),
    (IconStyle::Material, IconWeight::Fill),
    (IconStyle::Material, IconWeight::Bold),
];

fn icons_label(style: IconStyle, weight: IconWeight) -> String {
    let weight = match (style, weight) {
        (IconStyle::Material, IconWeight::Bold) => leafy_core::i18n::t("Outline"),
        (_, w) => w.label(),
    };
    format!("{} · {}", style.label(), weight)
}

const ROWS: &[(RowKind, &str, Section, Control)] = &[
    // Appearance
    (RowKind::ThemeMode, "Theme mode", Section::Appearance, Control::Choice),
    (RowKind::Palette, "Colour theme", Section::Appearance, Control::Choice),
    (RowKind::PaletteDay, "Theme by day (automatic mode)", Section::Appearance, Control::Choice),
    (RowKind::OwnPalette, "Your own theme", Section::Appearance, Control::Action),
    (RowKind::DynamicColor, "Dynamic colour from wallpaper", Section::Appearance, Control::Switch),
    (RowKind::Accent, "Accent colour", Section::Appearance, Control::Swatches),
    (RowKind::AccentHue, "Your own colour", Section::Appearance, Control::Slider),
    (RowKind::Scheme, "Palette style", Section::Appearance, Control::Choice),
    (RowKind::Vividness, "Accent saturation", Section::Appearance, Control::Slider),
    (RowKind::BgSaturation, "Background saturation", Section::Appearance, Control::Slider),
    (RowKind::BgLightness, "Background lightness", Section::Appearance, Control::Slider),
    (RowKind::Amoled, "Black background (AMOLED)", Section::Appearance, Control::Switch),
    (RowKind::Radius, "Corner radius", Section::Appearance, Control::Slider),
    (RowKind::SmoothCorners, "Apple-style smooth corners", Section::Appearance, Control::Switch),
    (RowKind::Smoothing, "Corner smoothing", Section::Appearance, Control::Slider),
    (RowKind::Animations, "Animations", Section::Appearance, Control::Switch),
    (RowKind::MotionBlur, "Motion blur (animations)", Section::Appearance, Control::Slider),
    (RowKind::MotionKind, "How things move", Section::Appearance, Control::Choice),
    (RowKind::MotionCurve, "My own curve", Section::Appearance, Control::Curve),
    (RowKind::MotionSpeed, "Speed of animations", Section::Appearance, Control::Slider),
    (RowKind::MusicWave, "Music wave slider", Section::Appearance, Control::Switch),
    // Icons
    (RowKind::IconWeight, "Icons", Section::Appearance, Control::Choice),
    (RowKind::Emoji, "Emoji", Section::Appearance, Control::Choice),
    (RowKind::IconPack, "App icons", Section::Appearance, Control::Choice),
    (RowKind::IconTint, "Icon colours", Section::Appearance, Control::Choice),
    (RowKind::IconColor(0), "Colour of the icon", Section::Appearance, Control::Choice),
    (RowKind::IconColor(1), "Colour of its background", Section::Appearance, Control::Choice),
    (RowKind::IconFill, "Size of the icon on its background", Section::Appearance, Control::Slider),
    (RowKind::IconPlate, "Icon background", Section::Appearance, Control::Choice),
    (RowKind::Ultra, "Ultra Leafy: flat and light", Section::Appearance, Control::Switch),
    (RowKind::App(LIST), "", Section::AppSettings, Control::Info),
    (RowKind::AddonsHint, "Addons run commands as you: turn on only those you trust", Section::Addons, Control::Info),
    (RowKind::Addon(LIST), "", Section::Addons, Control::Switch),
    (RowKind::AddonNew, "Make your own from an example", Section::Addons, Control::Action),
    (RowKind::AddonsFolder, "Folder with addons", Section::Addons, Control::Action),
    // Wallpapers
    (RowKind::WallpaperImage, "Wallpaper", Section::Appearance, Control::Action),
    (RowKind::WallPerTheme, "Own wallpaper for every theme", Section::Appearance, Control::Switch),
    (RowKind::WallHidden, "Bring back wallpapers taken off the list", Section::Appearance, Control::Action),
    (RowKind::WallParallax, "Wallpaper follows the pointer (parallax)", Section::Appearance, Control::Switch),
    (RowKind::WallPulse, "Wallpaper swells with the music", Section::Appearance, Control::Switch),
    (RowKind::WallLook, "Wallpaper look", Section::Appearance, Control::Choice),
    (RowKind::WallFx(0), "Wallpaper effect 1", Section::Appearance, Control::Choice),
    (RowKind::WallFx(1), "Wallpaper effect 2", Section::Appearance, Control::Choice),
    (RowKind::WallFx(2), "Wallpaper effect 3", Section::Appearance, Control::Choice),
    (RowKind::WallMusic, "Effects follow the music", Section::Appearance, Control::Switch),
    (RowKind::WallFxBattery, "Effects also on battery power", Section::Appearance, Control::Switch),
    (RowKind::WallSpeed, "Wallpaper animation speed", Section::Appearance, Control::Slider),
    (RowKind::WallIntensity, "Wallpaper effect strength", Section::Appearance, Control::Slider),
    // Bar & Dock
    (RowKind::ActionEditBars, "Edit bars and elements", Section::Bar, Control::Action),
    (RowKind::BarFloating, "Floating bar", Section::Bar, Control::Switch),
    (RowKind::BarAutohide, "Autohide bar", Section::Bar, Control::Switch),
    (RowKind::BarOverlap, "Bar hides when covered", Section::Bar, Control::Switch),
    (RowKind::BatteryStyle, "Battery", Section::Bar, Control::Choice),
    (RowKind::BarEdge, "Bar edge", Section::Bar, Control::Choice),
    (RowKind::FloatGap, "Floating gap", Section::Bar, Control::Slider),
    (RowKind::DockAutohide, "Autohide dock", Section::Bar, Control::Switch),
    (RowKind::DockOverlap, "Dock hides when covered", Section::Bar, Control::Switch),
    (RowKind::DockEdge, "Dock position", Section::Bar, Control::Choice),
    (RowKind::DockAlign, "Dock alignment", Section::Bar, Control::Choice),
    (RowKind::BarAccent, "Accent border of the bar", Section::Bar, Control::Choice),
    (RowKind::BarAccentPx, "Thickness of the accent border", Section::Bar, Control::Slider),
    (RowKind::DockAccentPx, "Accent border of the dock", Section::Bar, Control::Slider),
    (RowKind::SearchEdge, "Search handle", Section::Bar, Control::Choice),
    (RowKind::SearchAt, "Search opens at", Section::Bar, Control::Choice),
    // Windows
    (RowKind::WindowStyle, "Open animation", Section::Windows, Control::Choice),
    (RowKind::WindowMode, "Window layout", Section::Windows, Control::Choice),
    (RowKind::DecorMode, "Title bars and window frames", Section::Windows, Control::Choice),
    (RowKind::DecorSide, "Buttons on the", Section::Windows, Control::Choice),
    (RowKind::DecorStyle, "Button look", Section::Windows, Control::Choice),
    (RowKind::DecorCompact, "Compact title bars", Section::Windows, Control::Choice),
    (RowKind::TiledBars, "Title bars on tiled windows", Section::Windows, Control::Switch),
    (RowKind::DecorAutohide, "Hide the bar on windows snapped to a half", Section::Windows, Control::Switch),
    (RowKind::DecorBorder, "Window border", Section::Windows, Control::Slider),
    (RowKind::AccentBorder, "Second border in the accent colour", Section::Windows, Control::Slider),
    (RowKind::AccentAll, "Accent border on inactive windows too", Section::Windows, Control::Switch),
    (RowKind::DecorRounding, "Window corner radius", Section::Windows, Control::Slider),
    (RowKind::FrameShadow, "Window frame shadow", Section::Windows, Control::Switch),
    (RowKind::DimInactive, "Dim inactive windows", Section::Windows, Control::Switch),
    (RowKind::DimStrength, "Dim strength", Section::Windows, Control::Slider),
    (RowKind::InactiveOpacity, "Inactive window opacity", Section::Windows, Control::Slider),
    (RowKind::WindowBlur, "Blur behind windows", Section::Appearance, Control::Switch),
    (RowKind::SeeWindows, "See what is under windows", Section::Appearance, Control::Switch),
    (RowKind::GlassFps, "Glass refreshes", Section::Appearance, Control::Choice),
    (RowKind::WindowJelly, "Jelly windows", Section::Windows, Control::Slider),
    (RowKind::WindowGlide, "Windows glide when let go", Section::Windows, Control::Slider),
    (RowKind::MinimizeEffect, "Minimize animation", Section::Windows, Control::Choice),
    (RowKind::FocusFollows, "Focus follows the pointer", Section::Windows, Control::Switch),
    (RowKind::WindowGap, "Gap between tiled windows", Section::Windows, Control::Slider),
    (RowKind::Workspaces, "Desktops", Section::Windows, Control::Slider),
    (RowKind::HotCorner(0), "Upper left corner of the screen", Section::Windows, Control::Choice),
    (RowKind::HotCorner(1), "Upper right corner", Section::Windows, Control::Choice),
    (RowKind::HotCorner(2), "Lower left corner", Section::Windows, Control::Choice),
    (RowKind::HotCorner(3), "Lower right corner", Section::Windows, Control::Choice),
    (RowKind::HotCommand, "Own command for the corners", Section::Windows, Control::Action),
    (RowKind::Xwayland, "X11 apps (Xwayland)", Section::Windows, Control::Switch),
    // Glass & Blur: defaults are plain Android-style blur, no refraction.
    (RowKind::BlurStrength, "Blur strength", Section::Appearance, Control::Slider),
    (RowKind::BlurQuality, "Blur quality", Section::Appearance, Control::Slider),
    (RowKind::GlassOpacity, "Glass opacity", Section::Appearance, Control::Slider),
    (RowKind::Refraction, "Refraction", Section::Appearance, Control::Slider),
    (RowKind::Dispersion, "Colour refraction", Section::Appearance, Control::Slider),
    (RowKind::GlassThickness, "Glass thickness", Section::Appearance, Control::Slider),
    (RowKind::GlassBorder, "Liquid glass rim", Section::Appearance, Control::Slider),
    (RowKind::GlassNoise, "Grain", Section::Appearance, Control::Slider),
    (RowKind::GlassBright, "Brightness", Section::Appearance, Control::Slider),
    (RowKind::GlassContrast, "Contrast", Section::Appearance, Control::Slider),
    (RowKind::GlassVibrancy, "Vibrancy", Section::Appearance, Control::Slider),
    // Display
    (RowKind::Brightness, "Brightness", Section::Display, Control::Slider),
    (RowKind::NightLight, "Night light", Section::Display, Control::Switch),
    (RowKind::NightWarmth, "Night light warmth", Section::Display, Control::Slider),
    (RowKind::NightSchedule, "Night light schedule", Section::Display, Control::Choice),
    (RowKind::Awake, "Keep the screen on", Section::Display, Control::Switch),
    (RowKind::LowBattery, "Warn about a low battery", Section::Power, Control::Slider),
    (RowKind::Saver, "Battery saver", Section::Power, Control::Switch),
    (RowKind::SaverAuto, "On by itself at", Section::Power, Control::Choice),
    (RowKind::SaverCpu, "Slower processor", Section::Power, Control::Switch),
    (RowKind::SaverStill, "Still wallpaper", Section::Power, Control::Switch),
    (RowKind::SaverFlat, "No blur or glass", Section::Power, Control::Switch),
    (RowKind::SaverCalm, "No animations", Section::Power, Control::Switch),
    (RowKind::SaverDim, "Screen brightness at most", Section::Power, Control::Choice),
    (RowKind::SaverScreen, "Screen off after at most", Section::Power, Control::Choice),
    (RowKind::ScreenTimeout, "Screen timeout", Section::Display, Control::Choice),
    (RowKind::AutoRotate, "Auto rotate", Section::Display, Control::Switch),
    (RowKind::OutputRotation, "Rotation", Section::Display, Control::Choice),
    (RowKind::Resolution, "Resolution", Section::Display, Control::Choice),
    (RowKind::OutputScale, "Output scale", Section::Display, Control::Slider),
    (RowKind::AdaptiveSync, "Adaptive sync", Section::Display, Control::Switch),
    (RowKind::TabletMode, "Tablet gestures", Section::Tablet, Control::Switch),
    (RowKind::StartStyle, "Start menu style", Section::Apps, Control::Choice),
    (RowKind::StartTiles, "Tiles in the start menu", Section::Apps, Control::Switch),
    (RowKind::DrawerStyle, "App drawer", Section::Tablet, Control::Choice),
    (RowKind::GestureHandle, "Gesture handle", Section::Tablet, Control::Switch),
    (RowKind::NavSize(0), "Handle width", Section::Tablet, Control::Slider),
    (RowKind::NavSize(1), "Handle height", Section::Tablet, Control::Slider),
    (RowKind::NavColor(0), "Handle colour", Section::Tablet, Control::Choice),
    (RowKind::NavSize(2), "Height of the strip behind it", Section::Tablet, Control::Slider),
    (RowKind::NavColor(1), "Colour of the strip behind it", Section::Tablet, Control::Choice),
    (RowKind::HomeIcon, "Icon size on the Home screen", Section::Tablet, Control::Slider),
    (RowKind::HomeCols, "Columns on the Home screen", Section::Tablet, Control::Choice),
    (RowKind::HomeRows, "Rows on the Home screen", Section::Tablet, Control::Choice),
    (RowKind::HomeLocked, "Lock the Home screen layout", Section::Tablet, Control::Switch),
    (RowKind::DrawerIcon, "Icon size in the app drawer", Section::Tablet, Control::Slider),
    (RowKind::DrawerCols, "Columns in the app drawer", Section::Tablet, Control::Choice),
    (RowKind::DrawerLabels, "App names in the app drawer", Section::Tablet, Control::Switch),
    (RowKind::DrawerFill, "App drawer background", Section::Tablet, Control::Slider),
    (RowKind::DrawerSearch, "Search field in the app drawer", Section::Tablet, Control::Choice),
    (RowKind::TapSleep, "Double tap the Home screen to sleep", Section::Tablet, Control::Switch),
    (RowKind::SplitShade, "Control centre apart from notifications", Section::Tablet, Control::Switch),
    (RowKind::HomeDock, "Dock size", Section::Tablet, Control::Slider),
    (RowKind::HomeLabels, "App names on the Home screen", Section::Tablet, Control::Switch),
    (RowKind::DesktopIcons, "Icons on the desktop", Section::Appearance, Control::Switch),
    (RowKind::WidgetBg, "Background of widgets", Section::Appearance, Control::Choice),
    (RowKind::DesktopSize, "Size of desktop icons", Section::Appearance, Control::Slider),
    (RowKind::DesktopPack, "Icon pack on the desktop too", Section::Appearance, Control::Switch),
    (RowKind::DesktopEndings, "File extensions on the desktop", Section::Appearance, Control::Switch),
    (RowKind::RecentsStyle, "Recent apps", Section::Tablet, Control::Choice),
    // Sound (as Glitter: output, devices, microphone, system sounds)
    (RowKind::Volume, "Volume", Section::Sound, Control::Slider),
    (RowKind::SoundFx, "Equalizer and sound effects", Section::Sound, Control::Action),
    (RowKind::ActionSound, "Sound mixer", Section::Sound, Control::Action),
    (RowKind::AppVolume(LIST), "", Section::Sound, Control::Slider),
    (RowKind::OutputDevice(LIST), "", Section::Sound, Control::Action),
    (RowKind::MicVolume, "Microphone volume", Section::Sound, Control::Slider),
    (RowKind::MicMute, "Mute microphone", Section::Sound, Control::Switch),
    (RowKind::InputDevice(LIST), "", Section::Sound, Control::Action),
    (RowKind::OsdPercent, "Show percent in OSD", Section::Sound, Control::Switch),
    (RowKind::SoundsOn, "System sounds", Section::Sound, Control::Switch),
    (RowKind::SoundTheme, "Sound theme", Section::Sound, Control::Choice),
    (RowKind::SoundsVolume, "Sound volume", Section::Sound, Control::Slider),
    (RowKind::SoundEvent(LIST), "", Section::Sound, Control::Switch),
    // Input
    (RowKind::SmoothWheel, "Smooth wheel scrolling in other apps", Section::Input, Control::Switch),
    (RowKind::Bounce, "Bounce at the end of the content", Section::Input, Control::Switch),
    (RowKind::NaturalScroll, "Natural scrolling", Section::Input, Control::Switch),
    (RowKind::TapToClick, "Tap to click", Section::Input, Control::Switch),
    (RowKind::DisableWhileTyping, "Disable touchpad while typing", Section::Input, Control::Switch),
    (RowKind::LeftHanded, "Left-handed mouse", Section::Input, Control::Switch),
    (RowKind::PointerAccel, "Pointer acceleration", Section::Input, Control::Switch),
    (RowKind::PointerSpeed, "Pointer speed", Section::Input, Control::Slider),
    (RowKind::ScrollSpeed, "Touchpad scroll speed", Section::Input, Control::Slider),
    (RowKind::KeyRepeat, "Key repeat", Section::Input, Control::Choice),
    (RowKind::KbLayout, "Keyboard layout", Section::Input, Control::Choice),
    (RowKind::CursorSystem, "System cursor theme", Section::Input, Control::Switch),
    (RowKind::CursorCutout, "Notch in the arrow", Section::Input, Control::Switch),
    (RowKind::CursorStem, "Arrow tail", Section::Input, Control::Switch),
    (RowKind::CursorSize, "Cursor size", Section::Input, Control::Slider),
    (RowKind::CursorImage, "Own cursor (flat PNG)", Section::Input, Control::Action),
    (RowKind::CursorShake, "Shake to find the cursor", Section::Input, Control::Switch),
    (RowKind::CursorShakeSize, "Size when shaken", Section::Input, Control::Slider),
    (RowKind::CursorShakeFlips, "Shake sensitivity", Section::Input, Control::Choice),
    (RowKind::CursorLight, "Light cursor outline", Section::Input, Control::Switch),
    (RowKind::CursorTail, "Cursor motion blur", Section::Input, Control::Switch),
    (RowKind::CursorBlur, "Motion blur strength", Section::Input, Control::Slider),
    (RowKind::ActionInput, "Shortcuts and keys", Section::Input, Control::Action),
    // Network
    (RowKind::Sys(Section::Network, LIST), "", Section::Network, Control::Info),
    (RowKind::ActionNetwork, "All connections", Section::Network, Control::Action),
    // Power
    (RowKind::PowerProfile, "Power profile", Section::Power, Control::Choice),
    (RowKind::Sys(Section::Power, LIST), "", Section::Power, Control::Info),
    (RowKind::ActionPower, "Power actions", Section::Power, Control::Action),
    // Apps
    (RowKind::Sys(Section::Apps, LIST), "", Section::Apps, Control::Info),
    (RowKind::ActionStore, "Install and remove apps", Section::Apps, Control::Action),
    (RowKind::ActionStart, "Start menu", Section::Apps, Control::Action),
    // App settings
    (RowKind::ActionFiles, "File manager and terminal", Section::Apps, Control::Action),
    // Notifications
    (RowKind::Dnd, "Do not disturb", Section::Notifications, Control::Switch),
    (RowKind::NotifMax, "Visible notifications", Section::Notifications, Control::Slider),
    (RowKind::NotifMark, "Notifications by the clock", Section::Notifications, Control::Choice),
    (RowKind::NotifIcons, "Icons by the clock", Section::Notifications, Control::Slider),
    (RowKind::NotifLines, "Notification text length", Section::Notifications, Control::Choice),
    (RowKind::ActionCalendar, "Toast history", Section::Notifications, Control::Action),
    (RowKind::AppsHint, "Right-click an app to hide or rename it", Section::Apps, Control::Info),
    (RowKind::ChangedApp(LIST), "", Section::Apps, Control::Action),
    (RowKind::NotifApp(LIST), "", Section::Notifications, Control::Switch),
    (RowKind::BlockApp, "Block an app by name", Section::Notifications, Control::Action),
    // Language
    (RowKind::Language, "Language", Section::Language, Control::Choice),
    (RowKind::Clock24, "Clock format", Section::Language, Control::Switch),
    (RowKind::Ntp, "Time from the internet", Section::Language, Control::Switch),
    (RowKind::Timezone, "Time zone", Section::Language, Control::Choice),
    (RowKind::Sys(Section::Language, LIST), "", Section::Language, Control::Info),
    // Accessibility
    (RowKind::Animations, "Animations", Section::Accessibility, Control::Switch),
    (RowKind::Sharp, "Sharp corners", Section::Accessibility, Control::Switch),
    (RowKind::UiScale, "UI scale", Section::Accessibility, Control::Slider),
    (RowKind::ColorFilter, "Colour filter", Section::Accessibility, Control::Choice),
    (RowKind::Magnifier, "Screen magnifier", Section::Accessibility, Control::Slider),
    (RowKind::MouseKeys, "Move the pointer with keys (Super+F7)", Section::Accessibility, Control::Switch),
    // Game & automation
    (RowKind::Gamepad, "The gamepad moves the pointer", Section::Input, Control::Switch),
    (RowKind::PadSpeed, "Pointer speed", Section::Input, Control::Slider),
    (RowKind::PadMenu, "The Guide button opens the console screen", Section::Input, Control::Switch),
    (RowKind::PadLayout, "Console layout", Section::Input, Control::Choice),
    (RowKind::BrowserLayout, "Tabs in Firefox and its kin", Section::Apps, Control::Choice),
    (RowKind::BrowserFonts, "Websites with the system's font", Section::Apps, Control::Action),
    (RowKind::Browser(0), "Browsers in the system's colours", Section::Apps, Control::Switch),
    (RowKind::Browser(1), "Colour websites", Section::Apps, Control::Switch),
    (RowKind::Browser(2), "See-through browser", Section::Apps, Control::Switch),
    (RowKind::Browser(3), "Text of websites in the system's colours", Section::Apps, Control::Switch),
    (RowKind::Browser(4), "See-through backgrounds inside websites", Section::Apps, Control::Switch),
    (RowKind::Browser(5), "Popular websites in Material 3 style", Section::Apps, Control::Switch),
    (RowKind::Browser(6), "Block trackers", Section::Apps, Control::Switch),
    (RowKind::Browser(7), "Only encrypted websites (HTTPS)", Section::Apps, Control::Switch),
    (RowKind::Browser(8), "Ask websites not to track", Section::Apps, Control::Switch),
    (RowKind::Browser(9), "Clear history and cache when the browser closes", Section::Apps, Control::Switch),
    (RowKind::Browser(10), "Encrypted DNS in the browser (Cloudflare)", Section::Apps, Control::Switch),
    (RowKind::Browser(11), "Hide the local address in calls (WebRTC)", Section::Apps, Control::Switch),
    (RowKind::Browser(12), "Separate cookies for every website", Section::Apps, Control::Switch),
    (RowKind::Browser(13), "Resist fingerprinting", Section::Apps, Control::Switch),
    (RowKind::Browser(15), "See-through websites", Section::Apps, Control::Switch),
    (RowKind::Browser(16), "Buttons and fields of websites as in Leafy", Section::Apps, Control::Switch),
    (RowKind::Browser(17), "Short address: only the website's name (LibreWolf)", Section::Apps, Control::Switch),
    (RowKind::Browser(18), "Button that copies the address (LibreWolf)", Section::Apps, Control::Switch),
    (RowKind::Browser(19), "YouTube in H.264: lighter, up to 1080p (LibreWolf, Chromium)", Section::Apps, Control::Switch),
    (RowKind::Browser(20), "YouTube does not pause by itself (LibreWolf, Chromium)", Section::Apps, Control::Switch),
    (RowKind::Browser(21), "YouTube without Shorts", Section::Apps, Control::Switch),
    (RowKind::Browser(22), "Hide AI on YouTube, Google and DuckDuckGo", Section::Apps, Control::Switch),
    (RowKind::Browser(23), "YouTube without cards over the film", Section::Apps, Control::Switch),
    (RowKind::Browser(24), "YouTube without mixes, games and promotions", Section::Apps, Control::Switch),
    (RowKind::Browser(25), "YouTube without comments", Section::Apps, Control::Switch),
    (RowKind::Browser(14), "Mobile YouTube in place of the full one (LibreWolf)", Section::Apps, Control::Switch),
    (RowKind::RomDir, "Folder with games for emulators", Section::Input, Control::Action),
    (RowKind::PadPause, "Pause the game on this screen", Section::Input, Control::Switch),
    (RowKind::Automations, "Automations", Section::Apps, Control::Action),
    // Login
    (RowKind::ActionLock, "Lock screen", Section::Login, Control::Action),
    (RowKind::LockClock, "Large clock in two lines", Section::Login, Control::Switch),
    (RowKind::LockMedia, "Player on the lock screen", Section::Login, Control::Choice),
    (RowKind::LockBattery, "Battery on the lock screen", Section::Login, Control::Switch),
    (RowKind::LockDate, "Date card on the lock screen", Section::Login, Control::Switch),
    (RowKind::LockNotifs, "Notifications on the lock screen", Section::Login, Control::Choice),
    (RowKind::LockOnBlank, "Lock when the screen turns off", Section::Login, Control::Switch),
    (RowKind::PlayOn, "Music goes on after putting to sleep", Section::Login, Control::Switch),
    (RowKind::RestoreApps, "Open the apps of the last session", Section::Login, Control::Switch),
    (RowKind::LoginPreview, "Preview", Section::Login, Control::Action),
    (RowKind::LoginEdit, "Layout and widgets", Section::Login, Control::Action),
    (RowKind::LoginMessage, "Your message", Section::Login, Control::Action),
    (RowKind::LoginOnLock, "The same look on the lock screen", Section::Login, Control::Switch),
    (RowKind::LoginBlur, "Blurred wallpaper", Section::Login, Control::Switch),
    (RowKind::LoginDim, "Darker wallpaper", Section::Login, Control::Slider),
    (RowKind::LoginHide, "Hide the password field when nobody is there", Section::Login, Control::Slider),
    (RowKind::LoginIdle, "Sleep on the login screen", Section::Login, Control::Slider),
    (RowKind::LoginPin, "A tap opens the PIN pad", Section::Login, Control::Switch),
    // (`syspage` keeps what is installed under this name.)
    (RowKind::Sys(Section::Privacy, LIST), "", Section::Login, Control::Info),
    (RowKind::Sys(Section::Login, LIST), "", Section::Login, Control::Info),
    // Privacy
    (RowKind::ActionClearNotifications, "History", Section::Notifications, Control::Action),
    // About
    (RowKind::Info, "LeafyUI", Section::About, Control::Info),
    (RowKind::UpdateNow, "New version of LeafyUI", Section::About, Control::Action),
    (RowKind::UpdateCheck, "Look for updates at start", Section::About, Control::Switch),
    (RowKind::PrideOff, "Bring back the plain leaf", Section::About, Control::Action),
    (RowKind::Sys(Section::About, LIST), "", Section::About, Control::Info),
    (RowKind::FetchLogo, "Logo in fastfetch", Section::About, Control::Choice),
    (RowKind::FetchStyle, "Look of fastfetch", Section::About, Control::Choice),
    (RowKind::FetchAuto, "Fastfetch in every new terminal", Section::About, Control::Switch),
    (RowKind::Credit, "Designed with <3 by Yumiou, coded with Claude", Section::About, Control::Info),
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
    let sys = crate::sysstate::get();
    let mut out = Vec::with_capacity(ROWS.len() + 24);
    for (kind, label, section, control) in ROWS.iter() {
        if let Some(list) = list_rows(config, &sys, *kind, *section, *control) {
            out.extend(list);
            continue;
        }
        out.push({
            let value = match kind {
                RowKind::ThemeMode => mode_name(config.theme.mode).to_string(),
                RowKind::Radius => format!("{} px", config.theme.radius.round() as i32),
                RowKind::Smoothing => format!("{:.2}", config.theme.smoothing),
                RowKind::Animations => on_off(config.theme.animations),
                RowKind::CursorSystem => on_off(config.cursor_system),
                RowKind::CursorCutout => on_off(config.cursor_cutout),
                RowKind::CursorStem => on_off(config.cursor_stem),
                RowKind::CursorSize => format!("{} px", config.cursor_size),
                RowKind::CursorImage => {
                    if config.cursor_image.trim().is_empty() {
                        "Choose ›".to_string()
                    } else {
                        std::path::Path::new(&config.cursor_image)
                            .file_name()
                            .map(|n| n.to_string_lossy().to_string())
                            .unwrap_or_else(|| config.cursor_image.clone())
                    }
                }
                RowKind::CursorShake => on_off(config.cursor_shake),
                RowKind::Xwayland => on_off(config.xwayland),
                RowKind::CursorShakeSize => format!("{} px", config.cursor_shake_size),
                RowKind::CursorShakeFlips => SHAKE_LEVELS[nearest(&SHAKE_LEVELS.map(|l| l.0 as f32), config.cursor_shake_flips as f32)].1.into(),
                RowKind::CursorLight => on_off(config.cursor_light),
                RowKind::SmoothWheel => on_off(config.input.smooth_wheel),
                RowKind::Bounce => on_off(config.input.bounce),
                RowKind::NaturalScroll => on_off(config.input.natural_scroll),
                RowKind::TapToClick => on_off(config.input.tap_to_click),
                RowKind::DisableWhileTyping => on_off(config.input.disable_while_typing),
                RowKind::LeftHanded => on_off(config.input.left_handed),
                RowKind::PointerAccel => on_off(config.input.accel),
                RowKind::PointerSpeed => format!("{:+.2}", config.input.pointer_speed),
                RowKind::ScrollSpeed => format!("{:.2}×", config.input.scroll_speed),
                RowKind::KeyRepeat => REPEATS[nearest(&REPEATS.map(|r| r.1 as f32), config.input.repeat_rate as f32)].2.into(),
                RowKind::KbLayout => match KB_LAYOUTS.iter().find(|(code, _)| *code == config.input.kb_layout) {
                    Some((_, name)) => (*name).into(),
                    None => config.input.kb_layout.clone(),
                },
                RowKind::CursorTail => on_off(config.cursor_tail),
                RowKind::CursorBlur => format!("{:.0}%", config.cursor_blur * 100.0),
                RowKind::WindowJelly => if config.window_jelly < 0.01 { "Off".into() } else { format!("{:.0}%", config.window_jelly * 100.0) },
                RowKind::WindowGlide => if config.window_glide < 0.01 { "Off".into() } else { format!("{:.0}%", config.window_glide * 100.0) },
                RowKind::MinimizeEffect => match config.minimize_effect {
                    leafy_core::config::MinimizeEffect::Hybrid => "Hybrid".into(),
                    leafy_core::config::MinimizeEffect::Genie => "Genie (macOS)".into(),
                    leafy_core::config::MinimizeEffect::Scale => "Shrink (Android)".into(),
                    leafy_core::config::MinimizeEffect::Fade => "Fade".into(),
                    leafy_core::config::MinimizeEffect::Off => "Off".into(),
                },
                RowKind::DynamicColor => on_off(config.theme.dynamic),
                RowKind::Vividness => format!("{:.0}%", config.theme.vividness * 100.0),
                RowKind::BgSaturation => format!("{:.0}%", config.theme.bg_saturation * 100.0),
                RowKind::BgLightness => format!("{:.0}%", config.theme.bg_lightness * 100.0),
                RowKind::Accent => String::new(),
                RowKind::AccentHue => format!("{:.0}°", crate::accent::hue(config) * 360.0),
                RowKind::Scheme => config.theme.scheme.label().into(),
                RowKind::Amoled => on_off(config.theme.amoled),
                RowKind::Sharp => on_off(config.theme.sharp),
                RowKind::UiScale => format!("{:.2}×", config.theme.ui_scale),
                RowKind::WindowStyle => config.window_style.name().to_string(),
                RowKind::MotionBlur => if config.motion_blur < 0.01 { "Off".into() } else { format!("{:.0}%", config.motion_blur * 100.0) },
                RowKind::SmoothCorners => on_off(config.theme.smoothing > 0.05),
                RowKind::BlurStrength => format!("{} px", config.glass.blur_radius.round() as i32),
                RowKind::BlurQuality => format!("{} {}", leafy_core::i18n::t("Level"), config.glass.blur_passes),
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
                RowKind::AccentBorder => if config.decor.accent_border < 0.25 { "Off".into() } else { format!("{} px", config.decor.accent_border) },
                RowKind::AccentAll => on_off(config.decor.accent_all),
                RowKind::FrameShadow => on_off(config.decor.frame_shadow),
                RowKind::DecorMode => match config.decor.mode.as_str() {
                    "off" => "Off",
                    "hyprbars" => "Thin",
                    _ => "With title bars",
                }
                .into(),
                RowKind::DecorSide => if config.decor.side == "right" { "Right" } else { "Left" }.into(),
                RowKind::DecorStyle => match config.decor.style.as_str() {
                    "icons" => "Icons",
                    "dotsx" => "Dots with symbols",
                    _ => "Dots",
                }
                .into(),
                RowKind::DecorCompact => if config.decor.compact == 0 { "Off".into() } else { format!("{} s", config.decor.compact) },
                RowKind::TiledBars => on_off(config.decor.tiled_bars),
                RowKind::DecorAutohide => on_off(config.decor.autohide),
                RowKind::DecorBorder => format!("{} px", config.decor.border.round() as i32),
                RowKind::DecorRounding => format!("{} px", config.decor.rounding.round() as i32),
                RowKind::DimInactive => on_off(config.decor.dim_inactive),
                RowKind::DimStrength => format!("{:.0}%", config.decor.dim_strength * 100.0),
                RowKind::InactiveOpacity => format!("{:.0}%", config.decor.inact_opacity * 100.0),
                RowKind::NotifMark => config.theme.notif_mark.label().into(),
                RowKind::NotifIcons => config.theme.notif_icons.to_string(),
                RowKind::NotifMax => format!("{}", config.theme.notif_max),
                RowKind::NotifLines => if config.theme.notif_lines == 0 { "No limit".into() } else { leafy_core::i18n::counted(config.theme.notif_lines as usize, ["line", "lines"], ["linia", "linie", "linii"]) },
                RowKind::DockEdge => match dock.map(|b| b.edge) {
                    Some(Edge::Top) => "Top",
                    Some(Edge::Left) => "Left",
                    Some(Edge::Right) => "Right",
                    _ => "Bottom",
                }
                .into(),
                RowKind::DockAlign => match dock.map(|b| b.align) {
                    Some(leafy_core::layout::Align::Start) => "Start",
                    Some(leafy_core::layout::Align::End) => "End",
                    _ => "Centre",
                }
                .into(),
                RowKind::WallSpeed => format!("{:.0}%", config.wallpaper.speed * 100.0),
                RowKind::WallIntensity => format!("{:.0}%", config.wallpaper.intensity * 100.0),
                RowKind::Palette => palette_name(config, &config.theme.palette),
                RowKind::PaletteDay => if config.theme.palette_day.is_empty() { "The same".into() } else { palette_name(config, &config.theme.palette_day) },
                RowKind::OwnPalette => "Type ›".into(),
                RowKind::WallFx(i) => {
                    let now = &config.wall.fx[*i as usize % 3];
                    leafy_core::wallfx::EFFECTS.iter().find(|(k, _)| k == now).map_or("None", |(_, n)| n).into()
                }
                RowKind::WallLook => leafy_core::wallfx::LOOKS.iter().find(|(k, _)| *k == config.wall.look).map_or("As it is", |(_, n)| n).into(),
                RowKind::WallParallax => on_off(config.wall.parallax),
                RowKind::WallPulse => on_off(config.wall.pulse),
                RowKind::WallMusic => on_off(config.wall.music),
                RowKind::WallFxBattery => on_off(config.wall.on_battery),
                RowKind::WallPerTheme => on_off(config.wall.per_theme),
                RowKind::WallHidden => config.wall.hidden.len().to_string(),
                RowKind::WallRipples => on_off(config.wallpaper.pointer_ripples),
                RowKind::WindowBlur => on_off(config.decor.window_blur),
                RowKind::SeeWindows => on_off(config.decor.see_windows),
                RowKind::GlassFps => match config.decor.glass_fps {
                    0 => "Every frame".into(),
                    n => leafy_core::i18n::t("%n times a second").replace("%n", &n.to_string()),
                },
                RowKind::Ultra => on_off(config.ultra.is_some()),
                RowKind::Wallpaper => config.wallpaper.effect.name().to_string(),
                RowKind::WallpaperImage => {
                    if config.wallpaper_image.trim().is_empty() {
                        "Choose ›".to_string()
                    } else {
                        std::path::Path::new(&config.wallpaper_image)
                            .file_name()
                            .map(|n| n.to_string_lossy().to_string())
                            .unwrap_or_else(|| config.wallpaper_image.clone())
                    }
                }
                RowKind::BarAccent => match bar.map(|b| (b.accent_border, b.accent_bar)) {
                    Some((true, true)) => "Elements and the whole bar",
                    Some((true, false)) => "Elements",
                    Some((false, true)) => "The whole bar",
                    _ => "Off",
                }
                .into(),
                RowKind::BarAccentPx => format!("{:.1} px", bar.map_or(0.0, |b| b.border_px)),
                RowKind::DockAccentPx => dock.filter(|b| b.accent_border).map_or("Off".into(), |b| format!("{:.1} px", b.border_px)),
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
                RowKind::Brightness => format!("{:.0}%", crate::display::brightness() * 100.0),
                RowKind::NightLight => on_off(config.output.night_light),
                RowKind::NightWarmth => format!("{:.0} K", config.output.night_kelvin().round()),
                RowKind::NightSchedule => match config.output.night_schedule {
                    Some((a, b)) => format!("{a:02}:00–{b:02}:00"),
                    None => "Off".into(),
                },
                RowKind::Awake => on_off(config.output.awake),
                RowKind::LowBattery => if config.output.low_battery == 0 { on_off(false) } else { format!("{}%", config.output.low_battery) },
                RowKind::Saver => on_off(config.saver.on),
                RowKind::SaverAuto => if config.saver.auto_at == 0 { "Never".into() } else { format!("{}%", config.saver.auto_at) },
                RowKind::SaverCpu => on_off(config.saver.cpu),
                RowKind::SaverStill => on_off(config.saver.still),
                RowKind::SaverFlat => on_off(config.saver.flat),
                RowKind::SaverCalm => on_off(config.saver.calm),
                RowKind::SaverDim => if config.saver.dim == 0 { "Unchanged".into() } else { format!("{}%", config.saver.dim) },
                RowKind::SaverScreen => if config.saver.screen_off_s == 0 { "Unchanged".into() } else { timeout_label(config.saver.screen_off_s) },
                RowKind::ScreenTimeout => timeout_label(config.output.screen_off_s),
                RowKind::Resolution => config.output.mode.as_deref().map(crate::display::mode_label).unwrap_or_else(|| "Automatic".into()),
                RowKind::StartStyle => config.theme.start_style.label().into(),
                RowKind::StartTiles => on_off(config.theme.start_tiles),
                RowKind::DrawerStyle => config.theme.drawer_style.label().into(),
                RowKind::BatteryStyle => config.theme.battery_style.label().into(),
                RowKind::Emoji => crate::emojiset::label(),
                RowKind::IconPack => icon_pack_label(&config.theme.icon_pack),
                RowKind::IconTint => config.theme.icon_tint.label().into(),
                RowKind::IconColor(i) => {
                    let name = if *i == 0 { &config.theme.icon_color } else { &config.theme.plate_color };
                    leafy_core::config::ICON_COLORS.iter().find(|c| c.0 == name).map_or("", |c| c.1).into()
                }
                RowKind::NavColor(i) => {
                    let name = if *i == 0 { &config.theme.handle_color } else { &config.theme.nav_color };
                    leafy_core::config::ICON_COLORS.iter().find(|c| c.0 == name).map_or("", |c| c.1).into()
                }
                RowKind::NavSize(i) => format!("{:.0}", nav_size(&config.theme, *i).0),
                RowKind::IconFill => format!("{:.0}%", config.theme.icon_fill * 100.0),
                RowKind::IconPlate => config.theme.icon_plate.label().into(),
                RowKind::GestureHandle => on_off(config.theme.gesture_handle),
                RowKind::WidgetBg => leafy_core::config::WIDGET_BGS.iter().find(|w| w.0 == config.theme.widget_bg).map_or("", |w| w.1).into(),
                RowKind::DesktopSize => format!("{:.0}%", config.theme.desktop_size * 100.0),
                RowKind::DesktopPack => on_off(config.theme.desktop_pack),
                RowKind::DesktopEndings => on_off(config.theme.desktop_endings),
                RowKind::DesktopIcons => on_off(config.theme.desktop_icons),
                RowKind::HomeIcon => format!("{:.0} %", config.theme.home_icon * 100.0),
                RowKind::HomeCols => grid_label(config.theme.home_cols),
                RowKind::HomeRows => grid_label(config.theme.home_rows),
                RowKind::HomeLocked => on_off(config.theme.home_locked),
                RowKind::DrawerIcon => format!("{:.0} %", config.theme.drawer_icon * 100.0),
                RowKind::DrawerCols => grid_label(config.theme.drawer_cols),
                RowKind::DrawerLabels => on_off(config.theme.drawer_labels),
                RowKind::DrawerFill => format!("{:.0} %", config.theme.drawer_fill * 100.0),
                RowKind::DrawerSearch => match config.theme.drawer_search {
                    leafy_core::config::DrawerSearch::Top => "Top".into(),
                    leafy_core::config::DrawerSearch::Bottom => "Bottom".into(),
                    leafy_core::config::DrawerSearch::Hidden => "Hidden".into(),
                },
                RowKind::TapSleep => on_off(config.theme.tap_sleep),
                RowKind::SplitShade => on_off(config.theme.split_shade),
                RowKind::HomeDock => format!("{:.0}%", config.theme.home_dock * 100.0),
                RowKind::HomeLabels => on_off(config.theme.home_labels),
                RowKind::RecentsStyle => config.theme.recents_style.label().into(),
                RowKind::OsdPercent => on_off(config.theme.osd_percent),
                RowKind::MotionKind => if config.theme.animations { config.theme.motion.label().into() } else { "Off".into() },
                RowKind::MotionCurve => String::new(),
                RowKind::MotionSpeed => format!("{:.0}%", config.theme.motion_speed * 100.0),
                RowKind::MusicWave => on_off(config.theme.music_wave),
                RowKind::IconWeight => icons_label(config.theme.icon_style, config.theme.icon_weight),
                RowKind::Gamepad => on_off(config.theme.gamepad),
                RowKind::PadSpeed => format!("{:.2}", config.theme.pad_speed),
                RowKind::PadMenu => on_off(config.theme.pad_menu),
                RowKind::PadPause => on_off(config.theme.pad_pause),
                RowKind::PadLayout => label_of(&crate::console::LAYOUTS, &config.theme.pad_layout).into(),
                RowKind::Language => leafy_core::i18n::Lang::display(&config.theme.language).into(),
                RowKind::Volume => sys.volume.map_or("—".into(), |(v, muted)| {
                    if muted { format!("{:.0}% · {}", v * 100.0, leafy_core::i18n::t("Muted")) } else { format!("{:.0}%", v * 100.0) }
                }),
                RowKind::MicVolume => sys.mic.map_or("—".into(), |(v, _)| format!("{:.0}%", v * 100.0)),
                RowKind::MicMute => on_off(sys.mic.is_some_and(|m| m.1)),
                RowKind::SoundsOn => on_off(config.sounds.enabled),
                RowKind::SoundTheme => {
                    let id = leafy_core::sounds::resolve(&config.sounds.theme);
                    leafy_core::sounds::themes().into_iter().find(|(t, _)| *t == id).map_or(id, |(_, name)| name)
                }
                RowKind::SoundsVolume => format!("{:.0}%", config.sounds.volume * 100.0),
                RowKind::PowerProfile => match sys.profile.as_deref() {
                    Some(p) => profile_name(p).into(),
                    None if sys.loaded => "Not available".into(),
                    None => "—".into(),
                },
                RowKind::Ntp => on_off(sys.ntp.unwrap_or(false)),
                RowKind::Timezone => sys.timezone.as_deref().map_or("—".into(), zone_name),
                RowKind::Dnd => on_off(config.theme.dnd),
                RowKind::FocusFollows => on_off(config.focus_follows),
                RowKind::WindowGap => format!("{} px", config.window_gap.round() as i32),
                RowKind::Workspaces => config.workspaces.to_string(),
                RowKind::HotCorner(i) => HOT_CORNERS.iter().find(|c| c.0 == config.hot_corners[*i as usize & 3]).unwrap_or(&HOT_CORNERS[0]).1.into(),
                RowKind::SearchEdge => label_of(crate::search::EDGES, &config.search_edge).into(),
                RowKind::SearchAt => label_of(crate::search::PLACES, &config.search_at).into(),
                RowKind::BrowserFonts => match leafy_browser::font_sites(&config.browser) {
                    l if l.is_empty() => "Type ›".into(),
                    l if l.iter().any(|s| s == "*") => "All".into(),
                    l => l.join(", "),
                },
                RowKind::BrowserLayout => leafy_browser::LAYOUTS[leafy_browser::layout(&config.browser)].1.into(),
                RowKind::Browser(i) => on_off(leafy_browser::is_on(&config.browser, leafy_browser::OPTIONS[*i as usize].0)),
                RowKind::RomDir => if config.theme.rom_dir.is_empty() { "Automatic ›".into() } else { config.theme.rom_dir.clone() },
                RowKind::HotCommand => if config.hot_command.is_empty() { "Type ›".into() } else { config.hot_command.clone() },
                RowKind::ColorFilter => leafy_core::config::FILTERS.iter().find(|f| f.0 == config.access.filter).map_or("None", |f| f.1).into(),
                RowKind::Magnifier => if config.access.zoom <= 1.0 { "Off".into() } else { format!("{:.2}×", config.access.zoom) },
                RowKind::MouseKeys => on_off(config.access.mouse_keys),
                RowKind::LockClock => on_off(config.lock.tall_clock),
                RowKind::LockMedia => leafy_core::config::LOCK_MEDIA.iter().find(|f| f.0 == config.lock.media).map_or("Off", |f| f.1).into(),
                RowKind::LockBattery => on_off(config.lock.battery),
                RowKind::LockDate => on_off(config.lock.date),
                RowKind::LockNotifs => leafy_core::config::LOCK_NOTIFS.iter().find(|f| f.0 == config.lock.notifs).map_or("Off", |f| f.1).into(),
                RowKind::LockOnBlank => on_off(config.lock.on_blank),
                RowKind::LoginEdit | RowKind::LoginPreview => "Open ›".into(),
                RowKind::LoginBlur => on_off(config.login.blur),
                RowKind::LoginPin => on_off(config.login.pin),
                RowKind::LoginOnLock => on_off(config.login.on_lock),
                RowKind::LoginMessage => if config.login.message.is_empty() { "Type ›".into() } else { config.login.message.clone() },
                RowKind::LoginDim => format!("{:.0}%", config.login.dim * 100.0),
                RowKind::LoginHide => if config.login.hide_s == 0 { on_off(false) } else { format!("{} s", config.login.hide_s) },
                RowKind::LoginIdle => if config.login.idle_min == 0 { on_off(false) } else { format!("{} min", config.login.idle_min) },
                RowKind::PlayOn => on_off(config.lock.play_on),
                RowKind::RestoreApps => on_off(config.auto.restore),
                RowKind::Automations | RowKind::SoundFx => "Open ›".into(),
                RowKind::BlockApp => "Type ›".into(),
                RowKind::ActionStore => "Open Store ›".into(),
                RowKind::Sys(..) | RowKind::AppVolume(_) | RowKind::OutputDevice(_) | RowKind::InputDevice(_) | RowKind::App(_) | RowKind::Head(_) | RowKind::Fold(_) | RowKind::SoundEvent(_) | RowKind::NotifApp(_) | RowKind::ChangedApp(_) | RowKind::Addon(_) | RowKind::AddonsHint | RowKind::AppsHint => String::new(),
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
                RowKind::ActionInput => "Open ›".into(),
                RowKind::ActionNetwork => "Open editor ›".into(),
                RowKind::ActionPower => "Open menu ›".into(),
                RowKind::ActionStart => "Open Start ›".into(),
                RowKind::ActionEditBars => "Edit ›".into(),
                RowKind::ActionFiles => "Open Files ›".into(),
                RowKind::ActionCalendar => "Open calendar ›".into(),
                RowKind::ActionLock => "Lock now ›".into(),
                RowKind::AddonNew => "Create ›".into(),
                RowKind::AddonsFolder => "Open ›".into(),
                RowKind::PrideOff => "Restore ›".into(),
                RowKind::FetchLogo => leafy_core::fetch::LOGOS.iter().find(|l| l.0 == config.fetch.logo).map_or("", |l| l.1).into(),
                RowKind::FetchStyle => leafy_core::fetch::STYLES.iter().find(|l| l.0 == config.fetch.style).map_or("", |l| l.1).into(),
                RowKind::FetchAuto => on_off(config.fetch.auto),
                RowKind::UpdateCheck => on_off(config.update_check),
                RowKind::UpdateNow => "Check ›".into(),
                RowKind::Credit => String::new(),
                RowKind::ActionClearNotifications => "Clear notifications ›".into(),
                RowKind::ActionResetPage => "Reset ›".into(),
                RowKind::Info => match section {
                    Section::Sound => "Control Center".into(),
                    Section::Input => "leafy.conf".into(),
                    Section::Network => "Control Center".into(),
                    Section::Power => "Start menu".into(),
                    Section::Apps => "Start menu".into(),
                    Section::AppSettings => format!("{} / xdg-open", crate::apps::terminal()),
                    Section::Notifications => "Clock panel".into(),
                    Section::Language => "Clock widget".into(),
                    Section::Login => "PAM · leafy-lock".into(),
                    Section::Privacy => "Not ported yet".into(),
                    Section::About => concat!("v", env!("CARGO_PKG_VERSION")).into(),
                    _ => "—".into(),
                },
            };
            Row {
                label: leafy_core::i18n::t(label).into(),
                on: value == "On",
                value: leafy_core::i18n::t(&value).to_string(),
                kind: *kind,
                section: *section,
                control: *control,
                inset: false,
            }
        });
    }
    out
}

/// `ROWS` entries with a `LIST` payload: one row per device, sound event or
/// app. `None` for every other entry.
fn list_rows(config: &Config, sys: &crate::sysstate::SysState, kind: RowKind, section: Section, control: Control) -> Option<Vec<Row>> {
    let t = |s: &str| leafy_core::i18n::t(s).to_string();
    // Short values: the device's name needs the room (the rows sit under
    // the output's or the microphone's own rows, which say which is which).
    let device = |list: &[crate::sysstate::Device], make: fn(u8) -> RowKind, active: &str, pick: &str| {
        list.iter()
            .take(LIST as usize)
            .enumerate()
            .map(|(i, d)| Row {
                label: d.name.clone().into(),
                on: d.default,
                value: if d.default { t(active) } else { t(pick) },
                kind: make(i as u8),
                section,
                control,
                inset: false,
            })
            .collect::<Vec<_>>()
    };
    Some(match kind {
        RowKind::Sys(page, LIST) => {
            use crate::syspage::Act;
            crate::syspage::items(page)
                .into_iter()
                .take(LIST as usize)
                .enumerate()
                .map(|(i, x)| Row {
                    label: x.label.into(),
                    on: x.on,
                    control: match x.act {
                        Act::None => Control::Info,
                        Act::Toggle(..) => Control::Switch,
                        Act::Pick(_) => Control::Choice,
                        Act::Run(_) | Act::Ask { .. } => Control::Action,
                    },
                    value: x.value,
                    kind: RowKind::Sys(page, i as u8),
                    section,
                    inset: false,
                })
                .collect()
        }
        RowKind::AppVolume(LIST) => sys
            .playing
            .iter()
            .take(LIST as usize)
            .enumerate()
            .map(|(i, p)| Row { label: p.1.clone().into(), on: false, value: format!("{:.0}%", p.2 * 100.0), kind: RowKind::AppVolume(i as u8), section, control, inset: false })
            .collect(),
        RowKind::OutputDevice(LIST) => device(&sys.sinks, RowKind::OutputDevice, "Active", "Use ›"),
        RowKind::InputDevice(LIST) => device(&sys.sources, RowKind::InputDevice, "Active", "Use ›"),
        RowKind::SoundEvent(LIST) => leafy_core::sounds::CATALOG
            .iter()
            .enumerate()
            .map(|(i, (id, label))| {
                let on = !config.sounds.off.iter().any(|o| o == id);
                Row { label: leafy_core::i18n::t(label).into(), on, value: t(if on { "On" } else { "Off" }), kind: RowKind::SoundEvent(i as u8), section, control, inset: false }
            })
            .collect(),
        RowKind::App(LIST) => {
            use leafy_core::appset::Kind;
            leafy_core::appset::PREFS
                .iter()
                .enumerate()
                .filter(|(_, p)| p.is_there())
                .map(|(i, p)| Row {
                    label: leafy_core::i18n::t(p.label).into(),
                    on: p.on(config),
                    value: t(&p.text(config)),
                    kind: RowKind::App(i as u8),
                    section,
                    control: match p.kind {
                        Kind::Switch(_) => Control::Switch,
                        Kind::Pick(..) => Control::Choice,
                        Kind::Slide(..) => Control::Slider,
                    },
                    inset: false,
                })
                .collect()
        }
        RowKind::Addon(LIST) => leafy_core::addons::list()
            .iter()
            .take(LIST as usize)
            .enumerate()
            .map(|(i, a)| {
                let on = config.addons.contains_key(&a.id);
                let label = if a.about.is_empty() { t(&a.name) } else { format!("{} · {}", t(&a.name), t(&a.about)) };
                Row { label: label.into(), on, value: t(if on { "On" } else { "Off" }), kind: RowKind::Addon(i as u8), section, control, inset: false }
            })
            .collect(),
        RowKind::ChangedApp(LIST) => {
            let hidden = config.theme.apps_hidden.iter().map(|h| (h.1.clone(), "Show again"));
            let named = config.theme.app_names.iter().map(|n| (n.1.clone(), "Restore its name"));
            hidden
                .chain(named)
                .take(LIST as usize)
                .enumerate()
                .map(|(i, (name, what))| Row { label: name.into(), on: false, value: t(what), kind: RowKind::ChangedApp(i as u8), section, control, inset: false })
                .collect()
        }
        RowKind::NotifApp(LIST) => notif_app_names(config, sys)
            .into_iter()
            .take(LIST as usize)
            .enumerate()
            .map(|(i, app)| {
                let on = !config.theme.notif_blocked.iter().any(|b| b.eq_ignore_ascii_case(&app));
                Row { label: app.into(), on, value: t(if on { "On" } else { "Off" }), kind: RowKind::NotifApp(i as u8), section, control, inset: false }
            })
            .collect(),
        _ => return None,
    })
}

/// `ROWS` payload standing for a whole list (devices, events, apps).
const LIST: u8 = u8::MAX;

/// Rows showing system state (`sysstate`), not config: changing one runs a
/// command and leaves the config alone.
pub fn is_system(kind: RowKind) -> bool {
    matches!(
        kind,
        RowKind::Sys(..)
            | RowKind::Volume
            | RowKind::MicVolume
            | RowKind::MicMute
            | RowKind::OutputDevice(_)
            | RowKind::AppVolume(_)
            | RowKind::InputDevice(_)
            | RowKind::PowerProfile
            | RowKind::Ntp
            | RowKind::Timezone
    )
}

/// Apps the Notifications page lists: those that sent something (kept by
/// the shell) and those blocked by name, A–Z, each once.
pub fn notif_app_names(config: &Config, sys: &crate::sysstate::SysState) -> Vec<String> {
    let mut apps: Vec<String> = Vec::new();
    for a in sys.notif_apps.iter().chain(config.theme.notif_blocked.iter()) {
        if !apps.iter().any(|x| x.eq_ignore_ascii_case(a)) {
            apps.push(a.clone());
        }
    }
    apps.sort_by_key(|a| a.to_lowercase());
    apps
}

fn profile_name(p: &str) -> &'static str {
    match p {
        "power-saver" => "Power saver",
        "balanced" => "Balanced",
        "performance" => "Performance",
        _ => "Other",
    }
}

/// Every time zone there is, by city, with its country's English name to
/// find it by (`zone.tab`; just UTC without it).
fn zones() -> Vec<(String, String)> {
    let read = |name: &str| std::fs::read_to_string(format!("/usr/share/zoneinfo/{name}")).unwrap_or_default();
    let (tab, names) = (read("zone.tab"), read("iso3166.tab"));
    let country = |code: &str| names.lines().find_map(|l| l.strip_prefix(code)?.strip_prefix('\t')).unwrap_or("").to_string();
    let mut out: Vec<(String, String)> = tab
        .lines()
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| {
            let mut f = l.split('\t');
            let code = f.next()?;
            Some((f.nth(1)?.to_string(), country(code)))
        })
        .collect();
    out.sort_by_key(|(z, _)| zone_name(z));
    out.insert(0, ("UTC".into(), String::new()));
    out
}

/// One of the values a Choice row can take.
#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    pub label: String,
    /// What the system calls it (rows that are not in the config).
    pub id: String,
    /// More words to find it by.
    pub find: String,
    pub on: bool,
    /// Colours shown beside it (a colour theme: background, accents).
    pub dots: Vec<Color>,
}

fn value_of(config: &Config, kind: RowKind) -> Option<String> {
    rows(config).into_iter().find(|r| r.kind == kind).map(|r| r.value)
}

fn palette_name(config: &Config, key: &str) -> String {
    leafy_core::palettes::find(&config.theme, key).map_or_else(|| "From the accent".into(), |p| p.name)
}

/// The themes to choose from, "" first (`first` is its name).
fn palette_choices(config: &Config, now: &str, first: &str) -> Vec<Choice> {
    let t = leafy_core::i18n::t;
    let mut v = vec![Choice { label: t(first).to_string(), id: String::new(), find: String::new(), on: now.is_empty(), dots: Vec::new() }];
    v.extend(leafy_core::palettes::all(&config.theme).into_iter().map(|p| Choice {
        dots: std::iter::once(p.base()).chain(p.accents().iter().take(3).copied()).collect(),
        label: t(&p.name).to_string(),
        find: format!("{} {}", p.name, t(if p.light() { "Light" } else { "Dark" })),
        on: p.key == now,
        id: p.key,
    }));
    v
}

/// All values of a Choice row, always in the same order.
pub fn choices(config: &Config, kind: RowKind) -> Vec<Choice> {
    let named = |id: &str, label: String, find: String, on: bool| Choice { label, id: id.to_string(), find, on, dots: Vec::new() };
    let sys = crate::sysstate::get();
    match kind {
        RowKind::Sys(s, i) => return crate::syspage::choices(s, i),
        RowKind::Timezone => {
            let now = sys.timezone.unwrap_or_default();
            return zones().into_iter().map(|(z, c)| named(&z, zone_name(&z), format!("{z} {c}"), z == now)).collect();
        }
        RowKind::PowerProfile => {
            return sys.profiles.iter().map(|p| named(p, leafy_core::i18n::t(profile_name(p)).to_string(), String::new(), Some(p) == sys.profile.as_ref())).collect();
        }
        RowKind::Palette => return palette_choices(config, &config.theme.palette, "From the accent"),
        RowKind::PaletteDay => return palette_choices(config, &config.theme.palette_day, "The same"),
        RowKind::Emoji => {
            let now = crate::emojiset::now();
            return crate::emojiset::list().into_iter().map(|(id, name)| named(&id, name, String::new(), id == now)).collect();
        }
        RowKind::SoundTheme => {
            let now = leafy_core::sounds::resolve(&config.sounds.theme);
            return leafy_core::sounds::themes().into_iter().map(|(id, name)| named(&id, name, String::new(), id == now)).collect();
        }
        _ => {}
    }
    // The rest cycle within the config: walk once round on a copy.
    let Some(now) = value_of(config, kind) else { return Vec::new() };
    let mut copy = config.clone();
    let mut labels = vec![now.clone()];
    while labels.len() < 200 {
        adjust(&mut copy, kind, 1);
        match value_of(&copy, kind) {
            Some(v) if !labels.contains(&v) => labels.push(v),
            _ => break,
        }
    }
    let first = value_of(&Config::default(), kind).and_then(|d| labels.iter().position(|l| *l == d)).unwrap_or(0);
    labels.rotate_left(first);
    labels.into_iter().map(|l| named("", l.clone(), String::new(), l == now)).collect()
}

/// Take one of [`choices`]; `true` when the config changed.
pub fn choose(config: &mut Config, kind: RowKind, choice: &Choice) -> bool {
    match kind {
        RowKind::Sys(s, i) => crate::syspage::choose(s, i, choice),
        RowKind::Timezone => crate::sysstate::set_timezone(&choice.id),
        RowKind::PowerProfile => crate::sysstate::set_profile(&choice.id),
        RowKind::Palette => {
            crate::accent::set_palette(config, &choice.id);
            return true;
        }
        RowKind::PaletteDay => {
            config.theme.palette_day = choice.id.clone();
            return true;
        }
        // (Not in the config: it is a font in the user's folder.)
        RowKind::Emoji if !cfg!(test) => crate::emojiset::choose(&choice.id),
        RowKind::SoundTheme => {
            config.sounds.theme = choice.id.clone();
            // Heard at once, like a ringtone picker.
            if !cfg!(test) {
                leafy_core::sounds::preview(&config.sounds.theme, "notify", config.sounds.volume);
            }
            return true;
        }
        _ => {
            let mut copy = config.clone();
            for _ in 0..200 {
                if value_of(&copy, kind).as_deref() == Some(choice.label.as_str()) {
                    *config = copy;
                    return true;
                }
                adjust(&mut copy, kind, 1);
            }
        }
    }
    false
}


/// "America/Argentina/Buenos_Aires" → "Buenos Aires (America)".
fn zone_name(zone: &str) -> String {
    let mut parts = zone.split('/');
    let region = parts.next().unwrap_or(zone);
    match parts.last() {
        Some(city) => format!("{} ({})", city.replace('_', " "), region),
        None => zone.to_string(),
    }
}

/// The question a row asks: its title, a hint, whether to hide the answer.
pub fn question(config: &Config, kind: RowKind) -> (String, &'static str, bool) {
    let title = visible_label(config, kind);
    match kind {
        RowKind::Sys(s, i) => match crate::syspage::item(s, i).map(|x| x.act) {
            Some(crate::syspage::Act::Ask { hint, secret, .. }) => (title, hint, secret),
            _ => (title, "", false),
        },
        RowKind::HotCommand => (title, "Command", false),
        RowKind::LoginMessage => (title, "Your message", false),
        RowKind::BrowserFonts => (title, "reddit.com github.com (* means all)", false),
        RowKind::RomDir => (title, "~/ROMs (empty: found by itself)", false),
        RowKind::OwnPalette => (title, "Name #background #text #accent", false),
        _ => (title, "Name of the app", false),
    }
}

fn visible_label(config: &Config, kind: RowKind) -> String {
    rows(config).into_iter().find(|r| r.kind == kind).map_or(String::new(), |r| r.label.into_owned())
}

/// The answer to [`question`]; `true` when the config changed.
pub fn answer(config: &mut Config, kind: RowKind, text: &str) -> bool {
    // Names are kept in a comma separated list.
    let text = text.trim();
    let name = text.replace(',', " ");
    match kind {
        RowKind::Sys(s, i) => {
            if let Some(crate::syspage::Act::Ask { run, .. }) = crate::syspage::item(s, i).map(|x| x.act) {
                crate::syspage::run(s, run, Some(text.to_string()));
            }
            false
        }
        RowKind::OwnPalette => {
            // A bare name of one that exists takes it off again.
            let named = |l: &String, n: &str| leafy_core::palettes::parse_own(l).is_some_and(|p| p.name == n);
            if let Some(at) = config.theme.own_palettes.iter().position(|l| named(l, text)) {
                config.theme.own_palettes.remove(at);
                if config.theme.palette == format!("own:{text}") {
                    crate::accent::set_palette(config, "");
                }
                return true;
            }
            let Some(p) = leafy_core::palettes::parse_own(text) else { return false };
            config.theme.own_palettes.retain(|l| !named(l, &p.name));
            let hex = |c: leafy_core::Color| c.to_hex();
            config.theme.own_palettes.push(format!("{} {} {} {}", p.name, hex(p.base()), hex(p.text()), hex(p.accent(0))));
            crate::accent::set_palette(config, &p.key);
            true
        }
        RowKind::BrowserFonts => {
            leafy_browser::set_font_sites(&mut config.browser, text);
            true
        }
        RowKind::RomDir => {
            config.theme.rom_dir = text.to_string();
            true
        }
        RowKind::LoginMessage => {
            config.login.message = text.chars().take(200).collect();
            if !text.is_empty() && !config.login.has("message") {
                config.login.spots.push(leafy_core::login::Spot { y: 0.9, x: 0.5, ..leafy_core::login::Spot::widget("message") });
            }
            true
        }
        RowKind::HotCommand => {
            config.hot_command = text.to_string();
            true
        }
        RowKind::BlockApp if !text.is_empty() && !config.theme.notif_blocked.iter().any(|b| b.eq_ignore_ascii_case(&name)) => {
            config.theme.notif_blocked.push(name);
            true
        }
        _ => false,
    }
}

/// What the pointer in a corner of the screen does.
pub const HOT_CORNERS: [(&str, &str); 9] = [
    ("none", "Nothing"),
    ("start", "Start"),
    ("search", "Search"),
    ("cc", "Control Center"),
    ("wallpapers", "Wallpapers"),
    ("desktop", "Show desktop"),
    ("lock", "Lock screen"),
    ("console", "Console screen"),
    ("cmd", "Own command"),
];

/// How the pages are laid out: a heading ("" = none), whether the group is
/// folded into one row until asked for, and its rows (`LIST` for a list).
#[rustfmt::skip]
const GROUPS: &[(Section, &str, bool, &[RowKind])] = {
    use RowKind::*;
    type S = Section;
    &[
        (S::Appearance, "Theme and colours", false, &[ThemeMode, Palette, DynamicColor, Scheme, Accent, WallpaperImage]),
        (S::Appearance, "Lighter and faster", false, &[Ultra, Animations]),
        (S::Appearance, "Motion", false, &[MotionKind, MotionCurve, MotionSpeed]),
        (S::Appearance, "Icons", false, &[IconPack, IconWeight, Emoji]),
        (S::Appearance, "Colours in detail", true, &[AccentHue, Vividness, BgSaturation, BgLightness, Amoled, PaletteDay, OwnPalette]),
        (S::Appearance, "Icons in detail", true, &[IconTint, IconColor(0), IconPlate, IconColor(1), IconFill]),
        (S::Appearance, "Corners and motion", true, &[Radius, SmoothCorners, Smoothing, MotionBlur, MusicWave]),
        (S::Appearance, "Glass and blur", true, &[WindowBlur, SeeWindows, GlassFps, BlurStrength, GlassOpacity, GlassBorder, BlurQuality, Refraction, Dispersion, GlassThickness, GlassNoise, GlassBright, GlassContrast, GlassVibrancy]),
        (S::Appearance, "Desktop", false, &[DesktopIcons, DesktopSize, DesktopPack, DesktopEndings, WidgetBg]),
        (S::Appearance, "Moving wallpaper", true, &[WallLook, WallFx(0), WallFx(1), WallFx(2), WallSpeed, WallIntensity, WallParallax, WallPulse, WallMusic, WallFxBattery]),
        (S::Appearance, "List of wallpapers", true, &[WallPerTheme, WallHidden]),

        (S::Bar, "", false, &[ActionEditBars]),
        (S::Bar, "Bar", false, &[BarEdge, BarFloating, BarAutohide, BarOverlap, BarAccent, BarAccentPx]),
        (S::Bar, "Dock", false, &[DockEdge, DockAlign, DockAutohide, DockOverlap, DockAccentPx]),
        (S::Bar, "Search", true, &[SearchEdge, SearchAt]),
        (S::Bar, "Details", true, &[BatteryStyle, FloatGap]),

        (S::Windows, "Arranging", false, &[WindowMode, TiledBars, WindowGap, Workspaces, FocusFollows]),
        (S::Windows, "Title bars", false, &[DecorMode, DecorSide, DecorStyle]),
        (S::Windows, "Title bars and frames in detail", true, &[DecorCompact, DecorAutohide, DecorBorder, AccentBorder, AccentAll, DecorRounding, FrameShadow]),
        (S::Windows, "Window animations", true, &[WindowStyle, MinimizeEffect, WindowJelly, WindowGlide]),
        (S::Windows, "Windows not in use", true, &[DimInactive, DimStrength, InactiveOpacity]),
        (S::Windows, "Corners of the screen", true, &[HotCorner(0), HotCorner(1), HotCorner(2), HotCorner(3), HotCommand]),
        (S::Windows, "Older apps", true, &[Xwayland]),

        (S::Display, "", false, &[Brightness, ScreenTimeout, Awake]),
        (S::Display, "Night light", false, &[NightLight, NightWarmth, NightSchedule]),
        (S::Display, "Screen", false, &[OutputScale, Resolution, OutputRotation, AutoRotate, AdaptiveSync]),

        (S::Tablet, "", false, &[TabletMode]),
        (S::Tablet, "Look", false, &[RecentsStyle, SplitShade, TapSleep]),
        (S::Tablet, "Gesture handle", false, &[GestureHandle, NavSize(0), NavSize(1), NavColor(0), NavSize(2), NavColor(1)]),
        (S::Tablet, "Home screen", false, &[HomeIcon, HomeCols, HomeRows, HomeLabels, HomeDock, HomeLocked]),
        (S::Tablet, "App drawer", false, &[DrawerStyle, DrawerSearch, DrawerIcon, DrawerCols, DrawerLabels, DrawerFill]),

        (S::Sound, "Playing", false, &[Volume, AppVolume(LIST), SoundFx, ActionSound, OutputDevice(LIST)]),
        (S::Sound, "Microphone", false, &[MicVolume, MicMute, InputDevice(LIST)]),
        (S::Sound, "System sounds", false, &[SoundsOn, SoundTheme, SoundsVolume]),
        (S::Sound, "Which sounds to play", true, &[SoundEvent(LIST), OsdPercent]),

        (S::Input, "Touchpad and mouse", false, &[PointerSpeed, ScrollSpeed, SmoothWheel, Bounce, NaturalScroll, TapToClick]),
        (S::Input, "Keyboard", false, &[KbLayout, KeyRepeat, ActionInput]),
        (S::Input, "Touchpad and mouse in detail", true, &[PointerAccel, DisableWhileTyping, LeftHanded]),
        (S::Input, "Look of the pointer", true, &[CursorSize, CursorLight, CursorCutout, CursorStem, CursorImage, CursorSystem]),
        (S::Input, "Movement of the pointer", true, &[CursorShake, CursorShakeSize, CursorShakeFlips, CursorTail, CursorBlur]),
        (S::Input, "Gamepad and console screen", true, &[PadLayout, RomDir, PadMenu, PadPause, Gamepad, PadSpeed]),

        (S::Network, "", false, &[Sys(S::Network, LIST), ActionNetwork]),

        (S::Power, "", false, &[PowerProfile, LowBattery, Sys(S::Power, LIST), ActionPower]),
        (S::Power, "Battery saver", false, &[Saver, SaverAuto, SaverCpu, SaverStill, SaverFlat, SaverCalm, SaverDim, SaverScreen]),

        (S::Apps, "", false, &[ActionStore, ActionFiles, ActionStart, StartStyle, StartTiles]),
        (S::Apps, "Default apps and autostart", false, &[Sys(S::Apps, LIST)]),
        (S::Apps, "Hidden and renamed apps", false, &[AppsHint, ChangedApp(LIST)]),
        (S::Apps, "Browsers", false, &[BrowserLayout, Browser(17), Browser(18), Browser(0), Browser(2), Browser(1), Browser(3), Browser(15), Browser(4), Browser(16), Browser(5), BrowserFonts, Browser(22)]),
        (S::Apps, "YouTube", false, &[Browser(14), Browser(20), Browser(19), Browser(21), Browser(23), Browser(24), Browser(25)]),
        (S::Apps, "Privacy in Firefox and its kin", true, &[Browser(6), Browser(7), Browser(8), Browser(9), Browser(10), Browser(11), Browser(12), Browser(13)]),
        (S::Apps, "Do something by itself", false, &[Automations]),

        (S::Notifications, "", false, &[Dnd, NotifMark, NotifIcons, NotifMax, NotifLines]),
        (S::Notifications, "History", false, &[ActionCalendar, ActionClearNotifications]),
        (S::Notifications, "Who may send them", true, &[NotifApp(LIST), BlockApp]),

        (S::Addons, "", false, &[AddonsHint, Addon(LIST)]),
        (S::Addons, "Your own", false, &[AddonNew, AddonsFolder]),

        (S::Language, "", false, &[Language, Clock24, Timezone, Ntp]),
        (S::Language, "System", false, &[Sys(S::Language, LIST)]),

        (S::Accessibility, "Seeing", false, &[UiScale, Magnifier, ColorFilter, Sharp, Animations]),
        (S::Accessibility, "Moving the pointer", false, &[MouseKeys]),

        (S::Login, "", false, &[ActionLock, LockOnBlank, PlayOn, RestoreApps]),
        (S::Login, "On the lock screen", false, &[LockClock, LockMedia, LockNotifs, LockBattery, LockDate]),
        (S::Login, "Leafy Login", false, &[Sys(S::Privacy, LIST), LoginPreview, LoginEdit, LoginMessage, LoginBlur, LoginDim, LoginPin, LoginHide, LoginIdle, LoginOnLock]),
        (S::Login, "Privacy", false, &[Sys(S::Login, LIST)]),

        (S::About, "", false, &[Info, UpdateNow, UpdateCheck, PrideOff, Credit, Sys(S::About, LIST)]),
        (S::About, "Terminal", false, &[FetchLogo, FetchStyle, FetchAuto]),
    ]
};

/// The kind a row has in `ROWS` and `GROUPS`: an item of a list is its list.
fn listed(kind: RowKind) -> RowKind {
    match kind {
        RowKind::OutputDevice(_) => RowKind::OutputDevice(LIST),
        RowKind::AppVolume(_) => RowKind::AppVolume(LIST),
        RowKind::InputDevice(_) => RowKind::InputDevice(LIST),
        RowKind::SoundEvent(_) => RowKind::SoundEvent(LIST),
        RowKind::NotifApp(_) => RowKind::NotifApp(LIST),
        RowKind::ChangedApp(_) => RowKind::ChangedApp(LIST),
        RowKind::Addon(_) => RowKind::Addon(LIST),
        RowKind::App(_) => RowKind::App(LIST),
        RowKind::Sys(s, _) => RowKind::Sys(s, LIST),
        k => k,
    }
}

/// Folded groups that are open now (indexes into `GROUPS`), until the
/// window closes.
static OPEN: std::sync::Mutex<Vec<u8>> = std::sync::Mutex::new(Vec::new());

fn is_open(i: u8) -> bool {
    OPEN.lock().is_ok_and(|o| o.contains(&i))
}

fn toggle_open(i: u8) {
    if let Ok(mut o) = OPEN.lock() {
        match o.iter().position(|x| *x == i) {
            Some(at) => drop(o.remove(at)),
            None => o.push(i),
        }
    }
}

/// Unfold the group that has the option called `label` and say which row it
/// is, for the search.
pub fn reveal(config: &Config, section: Section, label: &str) -> Option<usize> {
    let row = rows(config).into_iter().find(|r| r.section == section && (r.label == label || r.label == leafy_core::i18n::t(label)))?;
    let kind = listed(row.kind);
    if let Some(i) = GROUPS.iter().position(|g| g.0 == section && g.2 && g.3.contains(&kind)) {
        if !is_open(i as u8) {
            toggle_open(i as u8);
        }
    }
    visible_rows(config, section).iter().position(|r| r.kind == row.kind)
}

/// The row the arrows go to from `at`: headings are passed over.
pub fn step(rows: &[Row], at: usize, by: i32) -> usize {
    let n = rows.len().max(1) as i32;
    let mut i = at as i32;
    for _ in 0..n {
        i = (i + by).rem_euclid(n);
        if rows.get(i as usize).is_some_and(|r| r.control != Control::Head) {
            break;
        }
    }
    i as usize
}

/// Rows of the active section, in display order.
/// The label of `value` in a `(value, label)` list; the first is the default.
fn label_of(list: &[(&'static str, &'static str)], value: &str) -> &'static str {
    list.iter().find(|e| e.0 == value).unwrap_or(&list[0]).1
}

/// The value `delta` places after `value`, around.
fn turn(list: &[(&str, &str)], value: &str, delta: i32) -> String {
    let i = list.iter().position(|e| e.0 == value).unwrap_or(0) as i32;
    list[(i + delta).rem_euclid(list.len() as i32) as usize].0.into()
}

/// Lower case without accents, so "jezyk" finds "Język".
pub fn plain(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .map(|c| match c {
            'ą' | 'á' | 'à' | 'â' | 'ä' | 'ã' => 'a',
            'ć' | 'ç' | 'č' => 'c',
            'ď' => 'd',
            'ę' | 'é' | 'è' | 'ê' | 'ë' | 'ě' => 'e',
            'í' | 'ì' | 'î' | 'ï' => 'i',
            'ł' => 'l',
            'ń' | 'ñ' | 'ň' => 'n',
            'ó' | 'ò' | 'ô' | 'ö' | 'õ' => 'o',
            'ř' => 'r',
            'ś' | 'š' => 's',
            'ť' => 't',
            'ú' | 'ù' | 'û' | 'ü' | 'ů' => 'u',
            'ý' => 'y',
            'ź' | 'ż' | 'ž' => 'z',
            c => c,
        })
        .collect()
}

/// Options whose name (or its group's or page's) has every word of `query`,
/// for the search; those named so come first.
pub fn find_options(query: &str, limit: usize) -> Vec<(String, Section)> {
    use leafy_core::i18n::t;
    let q = plain(query);
    let words: Vec<&str> = q.split_whitespace().collect();
    let mut found: Vec<(u8, String, Section)> = Vec::new();
    for (kind, label, section, _) in ROWS {
        let own = t(label);
        if words.is_empty() || label.is_empty() || found.iter().any(|o| o.1 == own && o.2 == *section) {
            continue;
        }
        let name = plain(&format!("{own} {label}"));
        let group = GROUPS.iter().find(|g| g.0 == *section && g.3.contains(kind)).map_or("", |g| g.1);
        let around = plain(&format!("{name} {} {group} {} {}", t(group), section.name(), section.sub()));
        let rank = if name.starts_with(&q) {
            0
        } else if words.iter().all(|w| name.contains(w)) {
            1
        } else if words.iter().all(|w| around.contains(w)) {
            2
        } else {
            continue;
        };
        found.push((rank, own.to_string(), *section));
    }
    found.sort_by_key(|f| f.0);
    found.into_iter().take(limit).map(|f| (f.1, f.2)).collect()
}

thread_local!(static ROWS_KEPT: std::cell::RefCell<Option<Option<(Section, u64, std::time::Instant, Config, Vec<Row>)>>> = const { std::cell::RefCell::new(None) });

/// From now on the page's rows are kept between questions (the window asks a
/// dozen times a frame): until the settings or the system change, a second
/// passes, or this is called again.
pub fn forget_rows() {
    ROWS_KEPT.with_borrow_mut(|k| *k = Some(None));
}

pub fn visible_rows(config: &Config, section: Section) -> Vec<Row> {
    let gen = crate::sysstate::generation();
    let kept = ROWS_KEPT.with_borrow(|k| match k {
        Some(Some((s, g, at, c, rows))) if *s == section && *g == gen && at.elapsed().as_millis() < 1000 && c == config => Some(rows.clone()),
        _ => None,
    });
    kept.unwrap_or_else(|| {
        let rows = rows_now(config, section);
        ROWS_KEPT.with_borrow_mut(|k| {
            if let Some(k) = k {
                *k = Some((section, gen, std::time::Instant::now(), config.clone(), rows.clone()));
            }
        });
        rows
    })
}

fn rows_now(config: &Config, section: Section) -> Vec<Row> {
    crate::syspage::touch(section);
    if section == Section::Login {
        crate::syspage::touch(Section::Privacy);
    }
    if matches!(section, Section::Sound | Section::Power | Section::Language | Section::Notifications) {
        crate::sysstate::touch();
    }
    let mut all: Vec<Row> = rows(config).into_iter().filter(|row| row.section == section && (row.kind != RowKind::MotionCurve || config.theme.motion == leafy_core::spring::Motion::Custom && config.theme.animations) && (row.kind != RowKind::PrideOff || !config.theme.pride.is_empty())).collect();
    let mut list: Vec<Row> = Vec::with_capacity(all.len() + 8);
    let head = |label: &str, kind, control, value: String, on| Row { label: leafy_core::i18n::t(label).to_string().into(), value, on, kind, section, control, inset: false };
    for (i, (_, name, fold, kinds)) in GROUPS.iter().enumerate().filter(|(_, g)| g.0 == section) {
        // In the group's own order; the items of a list stay together.
        let mut part: Vec<Row> = Vec::new();
        for k in kinds.iter() {
            let (mine, rest) = all.into_iter().partition(|r| listed(r.kind) == *k);
            part.extend::<Vec<Row>>(mine);
            all = rest;
        }
        if part.is_empty() {
            continue;
        }
        if *fold {
            let open = is_open(i as u8);
            list.push(head(name, RowKind::Fold(i as u8), Control::Fold, part.len().to_string(), open));
            if open {
                list.extend(part.into_iter().map(|r| Row { inset: true, ..r }));
            }
            continue;
        }
        if !name.is_empty() {
            list.push(head(name, RowKind::Head(i as u8), Control::Head, String::new(), false));
        }
        list.extend(part);
    }
    // The apps' own settings, under the name of each app.
    let mut app = "";
    for row in all {
        if let RowKind::App(i) = row.kind {
            let own = leafy_core::appset::PREFS[i as usize].app;
            if own != app {
                app = own;
                list.push(head(own, RowKind::Head(100 + i), Control::Head, String::new(), false));
            }
        }
        list.push(row);
    }
    // Every page ends with its own reset action (no global footer button).
    if section != Section::About {
        list.push(Row {
            label: leafy_core::i18n::t("Reset this page").into(),
            value: leafy_core::i18n::t("Reset ›").into(),
            on: false,
            kind: RowKind::ActionResetPage,
            section,
            control: Control::Action,
            inset: false,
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

/// A number of columns or rows; 0 = as many as fit.
fn grid_label(n: u8) -> String {
    if n == 0 { "Automatic".into() } else { n.to_string() }
}

fn timeout_label(s: u32) -> String {
    match s {
        0 => "Never".into(),
        s if s < 60 => format!("{s} s"),
        s if s < 3600 => format!("{} min", s / 60),
        s => format!("{} h", s / 3600),
    }
}

/// Glitter's shake sensitivities (direction changes that count as a shake).
const SHAKE_LEVELS: [(u32, &str); 4] = [(11, "Low"), (8, "Medium"), (6, "High"), (5, "Very high")];
/// Glitter's key repeat presets: delay ms, keys per second.
const REPEATS: [(u32, u32, &str); 3] = [(500, 20, "Slow"), (350, 35, "Normal"), (250, 55, "Fast")];
/// Glitter's keyboard layouts ("" = the system's).
const KB_LAYOUTS: [(&str, &str); 15] = [
    ("", "System"),
    ("us", "English (US)"),
    ("gb", "English (UK)"),
    ("pl", "Polish (programmer)"),
    ("de", "German"),
    ("fr", "French"),
    ("es", "Spanish"),
    ("it", "Italian"),
    ("cz", "Czech"),
    ("sk", "Slovak"),
    ("ua", "Ukrainian"),
    ("ru", "Russian"),
    ("pt", "Portuguese"),
    ("se", "Swedish"),
    ("no", "Norwegian"),
];

/// Index of the value closest to `v`.
fn nearest(values: &[f32], v: f32) -> usize {
    let mut best = 0;
    for (i, x) in values.iter().enumerate() {
        if (x - v).abs() < (values[best] - v).abs() {
            best = i;
        }
    }
    best
}

fn on_off(on: bool) -> String {
    if on {
        "On".into()
    } else {
        "Off".into()
    }
}

fn dock_accent(config: &Config) -> f32 {
    config.bars.iter().find(|b| b.role == leafy_core::layout::Role::Dock).filter(|b| b.accent_border).map_or(0.0, |b| b.border_px)
}

fn set_dock_accent(config: &mut Config, px: f32) {
    if let Some(b) = config.bars.iter_mut().find(|b| b.role == leafy_core::layout::Role::Dock) {
        b.accent_border = px >= 0.5;
        b.border_px = px.clamp(0.5, 8.0);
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

/// `NavSize` rows: value, least, most, step.
fn nav_size(t: &leafy_core::config::ThemeConfig, i: u8) -> (f32, f32, f32, f32) {
    match i {
        0 => (t.handle_width, 40.0, 600.0, 10.0),
        1 => (t.handle_height, 2.0, 16.0, 1.0),
        _ => (t.nav_height, 0.0, 64.0, 2.0),
    }
}

fn nav_size_mut(t: &mut leafy_core::config::ThemeConfig, i: u8) -> &mut f32 {
    match i {
        0 => &mut t.handle_width,
        1 => &mut t.handle_height,
        _ => &mut t.nav_height,
    }
}

/// Where a slider row sits, 0..1.
pub fn fraction(config: &Config, kind: RowKind) -> f32 {
    match kind {
        RowKind::App(i) => match leafy_core::appset::PREFS.get(i as usize).map(|p| (p, p.kind)) {
            Some((p, leafy_core::appset::Kind::Slide(lo, hi, ..))) => (p.num(config) - lo) / (hi - lo),
            _ => 0.0,
        },
        RowKind::Radius => config.theme.radius / 48.0,
        RowKind::Smoothing => config.theme.smoothing,
        RowKind::NavSize(i) => {
            let (v, lo, hi, _) = nav_size(&config.theme, i);
            (v - lo) / (hi - lo)
        }
        RowKind::HomeDock => (config.theme.home_dock - 0.6) / 1.0,
        RowKind::DesktopSize => (config.theme.desktop_size - 0.5) / 2.0,
        RowKind::IconFill => (config.theme.icon_fill - 0.4) / 0.6,
        RowKind::MotionBlur => config.motion_blur,
        RowKind::MotionSpeed => (config.theme.motion_speed - 0.25) / 1.75,
        RowKind::CursorBlur => config.cursor_blur,
        RowKind::CursorSize => (config.cursor_size as f32 - 16.0) / 48.0,
        RowKind::CursorShakeSize => (config.cursor_shake_size as f32 - 32.0) / 96.0,
        RowKind::WindowJelly => config.window_jelly,
        RowKind::WindowGlide => config.window_glide,
        RowKind::Vividness => config.theme.vividness / 2.0,
        RowKind::BgSaturation => config.theme.bg_saturation / 2.0,
        RowKind::BgLightness => config.theme.bg_lightness / 2.0,
        RowKind::AccentHue => crate::accent::hue(config),
        RowKind::HomeIcon => config.theme.home_icon - 0.6,
        RowKind::DrawerIcon => config.theme.drawer_icon - 0.6,
        RowKind::DrawerFill => (config.theme.drawer_fill - 0.2) / 0.8,
        RowKind::UiScale => (config.theme.ui_scale - 0.5) / 1.5,
        RowKind::Magnifier => (config.access.zoom - 1.0) / 5.0,
        RowKind::FloatGap => config.theme.float_gap / 32.0,
        RowKind::PointerSpeed => (config.input.pointer_speed + 1.0) / 2.0,
        RowKind::ScrollSpeed => (config.input.scroll_speed - 0.5) / 1.5,
        RowKind::BarAccentPx => (config.bars.first().map_or(0.5, |b| b.border_px) - 0.5) / 7.5,
        RowKind::DockAccentPx => dock_accent(config) / 8.0,
        RowKind::DecorBorder => config.decor.border / 24.0,
        RowKind::AccentBorder => config.decor.accent_border / 8.0,
        RowKind::DecorRounding => config.decor.rounding / 60.0,
        RowKind::DimStrength => config.decor.dim_strength / 0.8,
        RowKind::InactiveOpacity => (config.decor.inact_opacity - 0.4) / 0.6,
        RowKind::NotifIcons => (config.theme.notif_icons as f32 - 1.0) / 9.0,
        RowKind::NotifMax => (config.theme.notif_max as f32 - 1.0) / 19.0,
        RowKind::WindowGap => config.window_gap / 40.0,
        RowKind::Workspaces => (config.workspaces as f32 - 1.0) / 8.0,
        RowKind::WallSpeed => config.wallpaper.speed / 3.0,
        RowKind::WallIntensity => config.wallpaper.intensity / 2.0,
        RowKind::OutputScale => (config.output.scale - 0.5) / 2.5,
        RowKind::Brightness => crate::display::brightness(),
        RowKind::Volume => crate::sysstate::get().volume.map_or(0.0, |v| v.0),
        RowKind::MicVolume => crate::sysstate::get().mic.map_or(0.0, |v| v.0),
        RowKind::AppVolume(i) => crate::sysstate::get().playing.get(i as usize).map_or(0.0, |p| p.2),
        RowKind::LowBattery => config.output.low_battery as f32 / 50.0,
        RowKind::LoginDim => config.login.dim / 0.8,
        RowKind::LoginHide => config.login.hide_s as f32 / 60.0,
        RowKind::LoginIdle => config.login.idle_min as f32 / 60.0,
        RowKind::SoundsVolume => config.sounds.volume,
        RowKind::NightWarmth => config.output.night_warmth,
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
        RowKind::App(i) => {
            let Some(p) = leafy_core::appset::PREFS.get(i as usize) else { return false };
            let leafy_core::appset::Kind::Slide(lo, hi, ..) = p.kind else { return false };
            p.set_num(config, lo + f * (hi - lo));
        }
        RowKind::Radius => config.theme.radius = q(f * 48.0, 2.0),
        RowKind::Smoothing => config.theme.smoothing = q(f, 0.05),
        RowKind::NavSize(i) => {
            let (_, lo, hi, step) = nav_size(&config.theme, i);
            *nav_size_mut(&mut config.theme, i) = q(lo + f * (hi - lo), step);
        }
        RowKind::HomeDock => config.theme.home_dock = q(0.6 + f, 0.05),
        RowKind::DesktopSize => config.theme.desktop_size = q(0.5 + f * 2.0, 0.05),
        RowKind::IconFill => config.theme.icon_fill = q(0.4 + f * 0.6, 0.01),
        RowKind::MotionBlur => config.motion_blur = q(f, 0.05),
        RowKind::MotionSpeed => config.theme.motion_speed = q(0.25 + f * 1.75, 0.05),
        RowKind::CursorBlur => config.cursor_blur = q(f, 0.05),
        RowKind::CursorSize => config.cursor_size = q(16.0 + f * 48.0, 2.0) as u32,
        RowKind::CursorShakeSize => config.cursor_shake_size = q(32.0 + f * 96.0, 4.0) as u32,
        RowKind::WindowJelly => config.window_jelly = q(f, 0.05),
        RowKind::WindowGlide => config.window_glide = q(f, 0.05),
        RowKind::Vividness => config.theme.vividness = q(f * 2.0, 0.05),
        RowKind::BgSaturation => config.theme.bg_saturation = q(f * 2.0, 0.05),
        RowKind::BgLightness => config.theme.bg_lightness = q(f * 2.0, 0.05),
        RowKind::AccentHue => crate::accent::set_hue(config, f),
        RowKind::HomeIcon => config.theme.home_icon = q(0.6 + f, 0.05),
        RowKind::DrawerIcon => config.theme.drawer_icon = q(0.6 + f, 0.05),
        RowKind::DrawerFill => config.theme.drawer_fill = q(0.2 + f * 0.8, 0.05),
        RowKind::UiScale => config.theme.ui_scale = q(0.5 + f * 1.5, 0.05),
        RowKind::Magnifier => config.access.zoom = q(1.0 + f * 5.0, 0.25),
        RowKind::FloatGap => config.theme.float_gap = q(f * 32.0, 1.0),
        RowKind::PointerSpeed => config.input.pointer_speed = q(f * 2.0 - 1.0, 0.05),
        RowKind::ScrollSpeed => config.input.scroll_speed = q(0.5 + f * 1.5, 0.05),
        RowKind::BarAccentPx => {
            if let Some(b) = config.bars.first_mut() {
                b.border_px = q(0.5 + f * 7.5, 0.5);
            }
        }
        RowKind::DockAccentPx => set_dock_accent(config, q(f * 8.0, 0.5)),
        RowKind::AccentBorder => config.decor.accent_border = q(f * 8.0, 0.5),
        RowKind::DecorBorder => config.decor.border = q(f * 24.0, 1.0),
        RowKind::DecorRounding => config.decor.rounding = q(f * 60.0, 2.0),
        RowKind::DimStrength => config.decor.dim_strength = q(f * 0.8, 0.05),
        RowKind::InactiveOpacity => config.decor.inact_opacity = q(0.4 + f * 0.6, 0.05),
        RowKind::WindowGap => config.window_gap = (f * 40.0).round(),
        RowKind::Workspaces => config.workspaces = (1.0 + (f * 8.0).round()) as u8,
        RowKind::NotifIcons => config.theme.notif_icons = (1.0 + (f * 9.0).round()) as u32,
        RowKind::NotifMax => config.theme.notif_max = (1.0 + (f * 19.0).round()) as u32,
        RowKind::WallSpeed => config.wallpaper.speed = q(f * 3.0, 0.05),
        RowKind::WallIntensity => config.wallpaper.intensity = q(f * 2.0, 0.05),
        RowKind::OutputScale => (config.output.scale, config.output.scale_chosen) = (q(0.5 + f * 2.5, 0.25), true),
        RowKind::Brightness => {
            // System state, not config (saving the rest again is harmless).
            crate::display::queue_brightness(f);
        }
        RowKind::Volume => {
            crate::sysstate::set_volume(q(f, 0.01));
            return false;
        }
        RowKind::AppVolume(i) => {
            crate::sysstate::set_app_volume(i as usize, q(f, 0.01));
            return false;
        }
        RowKind::LowBattery => config.output.low_battery = q(f * 50.0, 5.0) as u32,
        RowKind::LoginDim => config.login.dim = q(f * 0.8, 0.02),
        RowKind::LoginHide => config.login.hide_s = q(f * 60.0, 2.0) as u32,
        RowKind::LoginIdle => config.login.idle_min = q(f * 60.0, 1.0) as u32,
        RowKind::MicVolume => {
            crate::sysstate::set_mic(q(f, 0.01));
            return false;
        }
        RowKind::SoundsVolume => config.sounds.volume = q(f, 0.05),
        RowKind::NightWarmth => config.output.night_warmth = q(f, 0.05),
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
            crate::accent::fit_mode(config);
        }
        RowKind::Radius => {
            config.theme.radius = (config.theme.radius + delta as f32 * 2.0).clamp(0.0, 48.0);
        }
        RowKind::Smoothing => {
            config.theme.smoothing =
                (config.theme.smoothing + delta as f32 * 0.1).clamp(0.0, 1.0);
        }
        RowKind::Animations => config.theme.animations = !config.theme.animations,
        RowKind::CursorSystem => config.cursor_system = !config.cursor_system,
        RowKind::CursorCutout => config.cursor_cutout = !config.cursor_cutout,
        RowKind::CursorStem => config.cursor_stem = !config.cursor_stem,
        RowKind::CursorSize => config.cursor_size = (config.cursor_size as i32 + delta * 2).clamp(16, 64) as u32,
        RowKind::CursorShake => config.cursor_shake = !config.cursor_shake,
        RowKind::CursorShakeFlips => {
            let i = nearest(&SHAKE_LEVELS.map(|l| l.0 as f32), config.cursor_shake_flips as f32) as i32;
            config.cursor_shake_flips = SHAKE_LEVELS[(i + delta).rem_euclid(SHAKE_LEVELS.len() as i32) as usize].0;
        }
        RowKind::CursorLight => config.cursor_light = !config.cursor_light,
        RowKind::SmoothWheel => config.input.smooth_wheel = !config.input.smooth_wheel,
        RowKind::Bounce => config.input.bounce = !config.input.bounce,
        RowKind::NaturalScroll => config.input.natural_scroll = !config.input.natural_scroll,
        RowKind::TapToClick => config.input.tap_to_click = !config.input.tap_to_click,
        RowKind::DisableWhileTyping => config.input.disable_while_typing = !config.input.disable_while_typing,
        RowKind::LeftHanded => config.input.left_handed = !config.input.left_handed,
        RowKind::PointerAccel => config.input.accel = !config.input.accel,
        RowKind::PointerSpeed => config.input.pointer_speed = (config.input.pointer_speed + 0.1 * delta as f32).clamp(-1.0, 1.0),
        RowKind::ScrollSpeed => config.input.scroll_speed = (config.input.scroll_speed + 0.1 * delta as f32).clamp(0.5, 2.0),
        RowKind::KeyRepeat => {
            let i = nearest(&REPEATS.map(|r| r.1 as f32), config.input.repeat_rate as f32) as i32;
            let (delay, rate, _) = REPEATS[(i + delta).rem_euclid(REPEATS.len() as i32) as usize];
            config.input.repeat_delay = delay;
            config.input.repeat_rate = rate;
        }
        RowKind::KbLayout => {
            let i = KB_LAYOUTS.iter().position(|(code, _)| *code == config.input.kb_layout).unwrap_or(0) as i32;
            config.input.kb_layout = KB_LAYOUTS[(i + delta).rem_euclid(KB_LAYOUTS.len() as i32) as usize].0.into();
            config.input.kb_variant.clear();
        }
        RowKind::Xwayland => config.xwayland = !config.xwayland,
        RowKind::Dnd => config.theme.dnd = !config.theme.dnd,
        RowKind::FocusFollows => config.focus_follows = !config.focus_follows,
        RowKind::WindowGap => config.window_gap = (config.window_gap + delta as f32 * 2.0).clamp(0.0, 40.0),
        RowKind::Workspaces => config.workspaces = (config.workspaces as i32 + delta).clamp(1, 9) as u8,
        RowKind::ColorFilter => {
            let list = &leafy_core::config::FILTERS;
            let i = list.iter().position(|f| f.0 == config.access.filter).unwrap_or(0) as i32;
            config.access.filter = list[(i + delta).rem_euclid(list.len() as i32) as usize].0.into();
        }
        RowKind::Magnifier => config.access.zoom = (config.access.zoom + delta as f32 * 0.25).clamp(1.0, 6.0),
        RowKind::MouseKeys => config.access.mouse_keys = !config.access.mouse_keys,
        RowKind::LockClock => config.lock.tall_clock = !config.lock.tall_clock,
        RowKind::LockBattery => config.lock.battery = !config.lock.battery,
        RowKind::LockDate => config.lock.date = !config.lock.date,
        RowKind::LockOnBlank => config.lock.on_blank = !config.lock.on_blank,
        RowKind::LoginBlur => config.login.blur = !config.login.blur,
        RowKind::LoginPin => config.login.pin = !config.login.pin,
        RowKind::LoginOnLock => config.login.on_lock = !config.login.on_lock,
        RowKind::PlayOn => config.lock.play_on = !config.lock.play_on,
        RowKind::LockMedia | RowKind::LockNotifs => {
            let media = kind == RowKind::LockMedia;
            let list: Vec<&str> = if media { leafy_core::config::LOCK_MEDIA.iter().map(|x| x.0).collect() } else { leafy_core::config::LOCK_NOTIFS.iter().map(|x| x.0).collect() };
            let to = if media { &mut config.lock.media } else { &mut config.lock.notifs };
            *to = cycle(&list, to.as_str(), delta).to_string();
        }
        RowKind::RestoreApps => config.auto.restore = !config.auto.restore,
        RowKind::SearchEdge => config.search_edge = turn(crate::search::EDGES, &config.search_edge, delta),
        RowKind::SearchAt => config.search_at = turn(crate::search::PLACES, &config.search_at, delta),
        RowKind::HotCorner(c) => {
            let corner = &mut config.hot_corners[c as usize & 3];
            let i = HOT_CORNERS.iter().position(|a| a.0 == *corner).unwrap_or(0) as i32;
            *corner = HOT_CORNERS[(i + delta).rem_euclid(HOT_CORNERS.len() as i32) as usize].0.into();
        }
        RowKind::Sys(s, i) => {
            crate::syspage::activate(s, i);
            return false;
        }
        RowKind::BlockApp | RowKind::ActionStore | RowKind::UpdateNow | RowKind::OwnPalette | RowKind::HotCommand | RowKind::RomDir | RowKind::BrowserFonts | RowKind::Automations | RowKind::SoundFx => return false,
        RowKind::Palette | RowKind::PaletteDay => {
            let day = kind == RowKind::PaletteDay;
            let mut keys = vec![String::new()];
            keys.extend(leafy_core::palettes::all(&config.theme).into_iter().map(|p| p.key));
            let now = if day { &config.theme.palette_day } else { &config.theme.palette };
            let at = keys.iter().position(|k| k == now).unwrap_or(0) as i32;
            let next = keys.swap_remove((at + delta).rem_euclid(keys.len() as i32) as usize);
            if day {
                config.theme.palette_day = next;
            } else {
                crate::accent::set_palette(config, &next);
            }
        }
        RowKind::WallFx(i) => {
            let fx = leafy_core::wallfx::EFFECTS;
            let now = &mut config.wall.fx[i as usize % 3];
            let at = fx.iter().position(|(k, _)| k == now).map_or(0, |p| p + 1) as i32;
            let next = (at + delta).rem_euclid(fx.len() as i32 + 1) as usize;
            *now = if next == 0 { String::new() } else { fx[next - 1].0.to_string() };
        }
        RowKind::WallLook => {
            let all = leafy_core::wallfx::LOOKS;
            let at = all.iter().position(|(k, _)| *k == config.wall.look).map_or(0, |p| p + 1) as i32;
            let next = (at + delta).rem_euclid(all.len() as i32 + 1) as usize;
            config.wall.look = if next == 0 { String::new() } else { all[next - 1].0.to_string() };
        }
        RowKind::WallParallax => config.wall.parallax = !config.wall.parallax,
        RowKind::WallPulse => config.wall.pulse = !config.wall.pulse,
        RowKind::WallMusic => config.wall.music = !config.wall.music,
        RowKind::WallFxBattery => config.wall.on_battery = !config.wall.on_battery,
        RowKind::WallPerTheme => config.wall.per_theme = !config.wall.per_theme,
        RowKind::WallHidden => {
            if config.wall.hidden.is_empty() {
                return false;
            }
            config.wall.hidden.clear();
        }
        RowKind::CursorShakeSize => config.cursor_shake_size = (config.cursor_shake_size as i32 + delta * 8).clamp(32, 128) as u32,
        RowKind::CursorTail => config.cursor_tail = !config.cursor_tail,
        RowKind::CursorBlur => config.cursor_blur = (config.cursor_blur + delta as f32 * 0.1).clamp(0.0, 1.0),
        RowKind::WindowJelly => config.window_jelly = (config.window_jelly + delta as f32 * 0.1).clamp(0.0, 1.0),
        RowKind::WindowGlide => config.window_glide = (config.window_glide + delta as f32 * 0.1).clamp(0.0, 1.0),
        RowKind::MinimizeEffect => {
            use leafy_core::config::MinimizeEffect as M;
            config.minimize_effect = cycle(&[M::Hybrid, M::Genie, M::Scale, M::Fade, M::Off], config.minimize_effect, delta);
        }
        RowKind::DynamicColor => {
            config.theme.dynamic = !config.theme.dynamic;
            if config.theme.dynamic {
                crate::accent::set_palette(config, "");
            }
        }
        RowKind::Vividness => {
            config.theme.vividness = (config.theme.vividness + delta as f32 * 0.1).clamp(0.0, 2.0);
        }
        RowKind::BgSaturation => config.theme.bg_saturation = (config.theme.bg_saturation + delta as f32 * 0.1).clamp(0.0, 2.0),
        RowKind::BgLightness => config.theme.bg_lightness = (config.theme.bg_lightness + delta as f32 * 0.1).clamp(0.0, 2.0),
        RowKind::AccentHue => crate::accent::set_hue(config, (crate::accent::hue(config) + delta as f32 / 36.0).rem_euclid(1.0)),
        RowKind::Scheme => config.theme.scheme = cycle(&leafy_core::color::Variant::ALL, config.theme.scheme, delta),
        RowKind::Amoled => config.theme.amoled = !config.theme.amoled,
        RowKind::Accent => {
            let (list, on) = crate::accent::swatches(config);
            let next = (on.map_or(-1, |i| i as i32) + delta).rem_euclid(list.len() as i32);
            crate::accent::pick(config, next as usize);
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
        RowKind::DecorMode => {
            let all = ["quickshell", "hyprbars", "off"];
            let i = all.iter().position(|m| *m == config.decor.mode).unwrap_or(0) as i32;
            config.decor.mode = all[(i + delta).rem_euclid(all.len() as i32) as usize].into();
        }
        RowKind::DecorSide => config.decor.side = if config.decor.side == "right" { "left" } else { "right" }.into(),
        RowKind::DecorStyle => {
            let all = ["dots", "dotsx", "icons"];
            let i = all.iter().position(|m| *m == config.decor.style).unwrap_or(0) as i32;
            config.decor.style = all[(i + delta).rem_euclid(all.len() as i32) as usize].into();
        }
        RowKind::DecorCompact => {
            let all = [0u32, 1, 3, 5];
            let i = all.iter().position(|m| *m == config.decor.compact).unwrap_or(0) as i32;
            config.decor.compact = all[(i + delta).rem_euclid(all.len() as i32) as usize];
        }
        RowKind::TiledBars => config.decor.tiled_bars = !config.decor.tiled_bars,
        RowKind::DecorAutohide => config.decor.autohide = !config.decor.autohide,
        RowKind::AccentAll => config.decor.accent_all = !config.decor.accent_all,
        RowKind::AccentBorder => config.decor.accent_border = (config.decor.accent_border + 0.5 * delta as f32).clamp(0.0, 8.0),
        RowKind::DecorBorder => config.decor.border = (config.decor.border + delta as f32).clamp(0.0, 24.0),
        RowKind::DecorRounding => config.decor.rounding = (config.decor.rounding + 2.0 * delta as f32).clamp(0.0, 60.0),
        RowKind::DimInactive => config.decor.dim_inactive = !config.decor.dim_inactive,
        RowKind::DimStrength => config.decor.dim_strength = (config.decor.dim_strength + 0.05 * delta as f32).clamp(0.0, 0.8),
        RowKind::InactiveOpacity => config.decor.inact_opacity = (config.decor.inact_opacity + 0.05 * delta as f32).clamp(0.4, 1.0),
        RowKind::NotifMark => config.theme.notif_mark = cycle(&leafy_core::config::NotifMark::ALL, config.theme.notif_mark, delta),
        RowKind::NotifIcons => config.theme.notif_icons = (config.theme.notif_icons as i32 + delta).clamp(1, 10) as u32,
        RowKind::NotifMax => config.theme.notif_max = (config.theme.notif_max as i32 + delta).clamp(1, 20) as u32,
        RowKind::NotifLines => {
            let all = [1u32, 2, 3, 4, 6, 0];
            let i = all.iter().position(|m| *m == config.theme.notif_lines).unwrap_or(1) as i32;
            config.theme.notif_lines = all[(i + delta).rem_euclid(all.len() as i32) as usize];
        }
        RowKind::DockEdge | RowKind::DockAlign => {
            if let Some(dock) = config.bars.iter_mut().find(|b| b.role == leafy_core::layout::Role::Dock) {
                if kind == RowKind::DockEdge {
                    dock.set_edge(cycle(&[Edge::Bottom, Edge::Left, Edge::Right, Edge::Top], dock.edge, delta));
                } else {
                    use leafy_core::layout::Align;
                    dock.align = cycle(&[Align::Center, Align::Start, Align::End], dock.align, delta);
                }
            }
        }
        RowKind::WallSpeed => config.wallpaper.speed = (config.wallpaper.speed + 0.1 * delta as f32).clamp(0.0, 3.0),
        RowKind::WallIntensity => config.wallpaper.intensity = (config.wallpaper.intensity + 0.1 * delta as f32).clamp(0.0, 2.0),
        RowKind::WallRipples => config.wallpaper.pointer_ripples = !config.wallpaper.pointer_ripples,
        RowKind::Saver => leafy_core::saver::set(config, !config.saver.on),
        RowKind::SaverCpu => leafy_core::saver::change(config, |s| s.cpu = !s.cpu),
        RowKind::SaverStill => leafy_core::saver::change(config, |s| s.still = !s.still),
        RowKind::SaverFlat => leafy_core::saver::change(config, |s| s.flat = !s.flat),
        RowKind::SaverCalm => leafy_core::saver::change(config, |s| s.calm = !s.calm),
        RowKind::SaverAuto => config.saver.auto_at = cycle(&leafy_core::saver::AUTO_AT, config.saver.auto_at, delta),
        RowKind::SaverDim => config.saver.dim = cycle(&leafy_core::saver::DIM, config.saver.dim, delta),
        RowKind::SaverScreen => config.saver.screen_off_s = cycle(&leafy_core::saver::SCREEN_OFF, config.saver.screen_off_s, delta),
        RowKind::Ultra => {
            let on = config.ultra.is_none();
            leafy_core::ultra::set(config, on);
        }
        RowKind::App(i) => {
            use leafy_core::appset::Kind;
            let Some(p) = leafy_core::appset::PREFS.get(i as usize) else { return false };
            match p.kind {
                Kind::Switch(_) => p.set_on(config, !p.on(config)),
                Kind::Pick(l, _) => p.set_index(config, (p.index(config) as i32 + delta).rem_euclid(l.len() as i32) as usize),
                Kind::Slide(_, _, step, ..) => p.set_num(config, p.num(config) + step * delta as f32),
            }
        }
        RowKind::Fold(i) => {
            toggle_open(i);
            return false;
        }
        RowKind::Head(_) => return false,
        RowKind::SeeWindows => config.decor.see_windows = !config.decor.see_windows,
        RowKind::GlassFps => config.decor.glass_fps = cycle(&[0, 60, 30, 15, 5], config.decor.glass_fps, delta),
        RowKind::WindowBlur => {
            config.decor.window_blur = !config.decor.window_blur;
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
        RowKind::BarAccent => {
            if let Some(b) = config.bars.first_mut() {
                let list = [(false, false), (true, false), (false, true), (true, true)];
                (b.accent_border, b.accent_bar) = cycle(&list, (b.accent_border, b.accent_bar), delta);
            }
        }
        RowKind::BarAccentPx => {
            if let Some(b) = config.bars.first_mut() {
                b.border_px = (b.border_px + 0.5 * delta as f32).clamp(0.5, 8.0);
            }
        }
        RowKind::DockAccentPx => set_dock_accent(config, dock_accent(config) + 0.5 * delta as f32),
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
                bar.set_edge(cycle(&[Edge::Top, Edge::Right, Edge::Bottom, Edge::Left], bar.edge, delta));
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
        RowKind::MotionKind => {
            use leafy_core::spring::Motion;
            let all = [Some(Motion::Spring), Some(Motion::Quad), Some(Motion::Linear), Some(Motion::Custom), None];
            let next = cycle(&all, config.theme.animations.then_some(config.theme.motion), delta);
            config.theme.animations = next.is_some();
            config.theme.motion = next.unwrap_or(config.theme.motion);
        }
        // (The points are dragged: `set_curve`.) Between two to begin from.
        RowKind::MotionCurve => {
            const SOFT: [f32; leafy_core::spring::BANDS] = [0.03, 0.12, 0.30, 0.52, 0.74, 0.88, 0.96, 0.99];
            config.theme.motion_curve = if config.theme.motion_curve == SOFT { leafy_core::spring::CURVE } else { SOFT };
        }
        RowKind::MotionSpeed => config.theme.motion_speed = (config.theme.motion_speed + 0.1 * delta as f32).clamp(0.25, 2.0),
        RowKind::MusicWave => config.theme.music_wave = !config.theme.music_wave,
        RowKind::IconWeight => {
            // One choice for family and weight: Material has no Bold, its
            // second weight is the outline.
            let (style, weight) = cycle(&ICON_CHOICES, (config.theme.icon_style, config.theme.icon_weight), delta);
            config.theme.icon_style = style;
            config.theme.icon_weight = weight;
        }
        RowKind::Gamepad => config.theme.gamepad = !config.theme.gamepad,
        RowKind::PadSpeed => {
            config.theme.pad_speed = (config.theme.pad_speed + delta as f32 * 0.1).clamp(0.0, 1.0);
        }
        RowKind::BrowserLayout => {
            let n = leafy_browser::LAYOUTS.len();
            let i = leafy_browser::layout(&config.browser) + if delta < 0 { n - 1 } else { 1 };
            leafy_browser::set_layout(&mut config.browser, i);
        }
        RowKind::Browser(i) => leafy_browser::toggle(&mut config.browser, leafy_browser::OPTIONS[i as usize].0),
        RowKind::PadMenu => config.theme.pad_menu = !config.theme.pad_menu,
        RowKind::PadPause => config.theme.pad_pause = !config.theme.pad_pause,
        RowKind::PadLayout => config.theme.pad_layout = turn(&crate::console::LAYOUTS, &config.theme.pad_layout, delta),
        RowKind::AutoRotate => config.output.auto_rotate = !config.output.auto_rotate,
        RowKind::OutputScale => {
            config.output.scale = (config.output.scale + delta as f32 * 0.05).clamp(0.5, 3.0);
            config.output.scale_chosen = true;
        }
        RowKind::AdaptiveSync => config.output.adaptive_sync = !config.output.adaptive_sync,
        RowKind::Brightness => {
            crate::display::queue_brightness(crate::display::brightness() + delta as f32 * 0.05);
        }
        RowKind::NightLight => config.output.night_light = !config.output.night_light,
        RowKind::NightWarmth => config.output.night_warmth = (config.output.night_warmth + delta as f32 * 0.1).clamp(0.0, 1.0),
        RowKind::NightSchedule => {
            config.output.night_schedule = cycle(&leafy_core::output::NIGHT_SCHEDULES, config.output.night_schedule, delta);
        }
        RowKind::ScreenTimeout => {
            config.output.screen_off_s = cycle(&leafy_core::output::SCREEN_OFF_CHOICES, config.output.screen_off_s, delta);
        }
        RowKind::Resolution => {
            let mut options: Vec<Option<String>> = vec![None];
            options.extend(crate::display::modes().into_iter().map(Some));
            let index = options.iter().position(|o| *o == config.output.mode).unwrap_or(0) as i32;
            let next = (index + delta).rem_euclid(options.len() as i32) as usize;
            config.output.mode = options[next].clone();
        }
        RowKind::RecentsStyle => {
            config.theme.recents_style = cycle(&leafy_core::config::RecentsStyle::ALL, config.theme.recents_style, delta);
        }
        RowKind::GestureHandle => config.theme.gesture_handle = !config.theme.gesture_handle,
        RowKind::WidgetBg => {
            let list: Vec<&str> = leafy_core::config::WIDGET_BGS.iter().map(|w| w.0).collect();
            config.theme.widget_bg = cycle(&list, config.theme.widget_bg.as_str(), delta).to_string();
        }
        RowKind::DesktopPack => config.theme.desktop_pack = !config.theme.desktop_pack,
        RowKind::DesktopEndings => config.theme.desktop_endings = !config.theme.desktop_endings,
        RowKind::DesktopIcons => config.theme.desktop_icons = !config.theme.desktop_icons,
        RowKind::HomeIcon => config.theme.home_icon = (config.theme.home_icon + 0.05 * delta as f32).clamp(0.6, 1.6),
        RowKind::HomeCols => config.theme.home_cols = cycle(&[0, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12], config.theme.home_cols, delta),
        RowKind::HomeRows => config.theme.home_rows = cycle(&[0, 2, 3, 4, 5, 6, 7, 8, 9, 10], config.theme.home_rows, delta),
        RowKind::HomeLocked => config.theme.home_locked = !config.theme.home_locked,
        RowKind::DrawerIcon => config.theme.drawer_icon = (config.theme.drawer_icon + 0.05 * delta as f32).clamp(0.6, 1.6),
        RowKind::DrawerCols => config.theme.drawer_cols = cycle(&[0, 3, 4, 5, 6, 7, 8, 9, 10], config.theme.drawer_cols, delta),
        RowKind::DrawerLabels => config.theme.drawer_labels = !config.theme.drawer_labels,
        RowKind::DrawerFill => config.theme.drawer_fill = (config.theme.drawer_fill + 0.05 * delta as f32).clamp(0.2, 1.0),
        RowKind::DrawerSearch => config.theme.drawer_search = cycle(&leafy_core::config::DrawerSearch::ALL, config.theme.drawer_search, delta),
        RowKind::TapSleep => config.theme.tap_sleep = !config.theme.tap_sleep,
        RowKind::SplitShade => config.theme.split_shade = !config.theme.split_shade,
        RowKind::HomeLabels => config.theme.home_labels = !config.theme.home_labels,
        RowKind::Emoji => return false,
        RowKind::IconPack => {
            // The system theme, then every pack found.
            let mut options = vec![String::new()];
            options.extend(crate::iconcache::packs());
            let i = options.iter().position(|p| *p == config.theme.icon_pack).unwrap_or(0) as i32;
            let n = options.len() as i32;
            config.theme.icon_pack = options[(i + delta.signum()).rem_euclid(n) as usize].clone();
        }
        RowKind::IconColor(i) => {
            let list: Vec<&str> = leafy_core::config::ICON_COLORS.iter().map(|c| c.0).filter(|c| i == 1 || !c.is_empty()).collect();
            let at = if i == 0 { &mut config.theme.icon_color } else { &mut config.theme.plate_color };
            *at = cycle(&list, at.as_str(), delta).to_string();
        }
        RowKind::NavColor(i) => {
            let list: Vec<&str> = leafy_core::config::ICON_COLORS.iter().map(|c| c.0).collect();
            let at = if i == 0 { &mut config.theme.handle_color } else { &mut config.theme.nav_color };
            *at = cycle(&list, at.as_str(), delta).to_string();
        }
        RowKind::NavSize(i) => {
            let (v, lo, hi, step) = nav_size(&config.theme, i);
            *nav_size_mut(&mut config.theme, i) = (v + step * delta as f32).clamp(lo, hi);
        }
        RowKind::HomeDock => config.theme.home_dock = (config.theme.home_dock + 0.1 * delta as f32).clamp(0.6, 1.6),
        RowKind::DesktopSize => config.theme.desktop_size = (config.theme.desktop_size + 0.1 * delta as f32).clamp(0.5, 2.5),
        RowKind::IconFill => config.theme.icon_fill = (config.theme.icon_fill + 0.05 * delta as f32).clamp(0.4, 1.0),
        RowKind::IconPlate => {
            config.theme.icon_plate = cycle(&leafy_core::config::IconPlate::ALL, config.theme.icon_plate, delta);
        }
        RowKind::IconTint => {
            config.theme.icon_tint = cycle(&leafy_core::config::IconTint::ALL, config.theme.icon_tint, delta);
        }
        RowKind::BatteryStyle => {
            config.theme.battery_style = cycle(&leafy_core::config::BatteryStyle::ALL, config.theme.battery_style, delta);
        }
        RowKind::DrawerStyle => {
            config.theme.drawer_style = cycle(&leafy_core::config::DrawerStyle::ALL, config.theme.drawer_style, delta);
        }
        RowKind::StartTiles => config.theme.start_tiles = !config.theme.start_tiles,
        RowKind::StartStyle => {
            config.theme.start_style = cycle(&leafy_core::config::StartStyle::ALL, config.theme.start_style, delta);
        }
        RowKind::Language => {
            let options = leafy_core::i18n::Lang::SETTINGS;
            let index = options.iter().position(|o| *o == config.theme.language).unwrap_or(0) as i32;
            let next = (index + delta).rem_euclid(options.len() as i32) as usize;
            config.theme.language = options[next].to_string();
        }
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
        RowKind::Volume => {
            let v = crate::sysstate::get().volume.map_or(0.5, |v| v.0);
            crate::sysstate::set_volume(((v + delta as f32 * 0.05) * 20.0).round() / 20.0);
            return false;
        }
        RowKind::AppVolume(i) => {
            let v = crate::sysstate::get().playing.get(i as usize).map_or(0.5, |p| p.2);
            crate::sysstate::set_app_volume(i as usize, ((v + delta as f32 * 0.05) * 20.0).round() / 20.0);
            return false;
        }
        RowKind::LowBattery => config.output.low_battery = (config.output.low_battery as i32 + delta * 5).clamp(0, 50) as u32,
        RowKind::LoginDim => config.login.dim = (config.login.dim + delta as f32 * 0.04).clamp(0.0, 0.8),
        RowKind::LoginHide => config.login.hide_s = (config.login.hide_s as i32 + delta * 2).clamp(0, 60) as u32,
        RowKind::LoginIdle => config.login.idle_min = (config.login.idle_min as i32 + delta).clamp(0, 60) as u32,
        RowKind::Awake => config.output.awake = !config.output.awake,
        RowKind::MicVolume => {
            let v = crate::sysstate::get().mic.map_or(0.5, |v| v.0);
            crate::sysstate::set_mic(((v + delta as f32 * 0.05) * 20.0).round() / 20.0);
            return false;
        }
        RowKind::MicMute => {
            crate::sysstate::set_mic_muted(!crate::sysstate::get().mic.is_some_and(|m| m.1));
            return false;
        }
        RowKind::OutputDevice(i) | RowKind::InputDevice(i) => {
            let sys = crate::sysstate::get();
            let list = if matches!(kind, RowKind::OutputDevice(_)) { &sys.sinks } else { &sys.sources };
            if let Some(d) = list.get(i as usize).filter(|d| !d.default) {
                crate::sysstate::set_default(d.id);
            }
            return false;
        }
        RowKind::SoundsOn => config.sounds.enabled = !config.sounds.enabled,
        RowKind::SoundTheme => {
            let themes = leafy_core::sounds::themes();
            let now = leafy_core::sounds::resolve(&config.sounds.theme);
            let at = themes.iter().position(|(t, _)| *t == now).unwrap_or(0) as i32;
            let next = (at + delta).rem_euclid(themes.len().max(1) as i32) as usize;
            config.sounds.theme = themes.get(next).map_or_else(|| "leafy".into(), |(t, _)| t.clone());
            // Heard at once, like a ringtone picker.
            if !cfg!(test) {
                leafy_core::sounds::preview(&config.sounds.theme, "notify", config.sounds.volume);
            }
        }
        RowKind::SoundsVolume => config.sounds.volume = ((config.sounds.volume + delta as f32 * 0.05) * 20.0).round().clamp(0.0, 20.0) / 20.0,
        RowKind::SoundEvent(i) => {
            let Some((id, _)) = leafy_core::sounds::CATALOG.get(i as usize) else { return false };
            if let Some(at) = config.sounds.off.iter().position(|o| o == id) {
                config.sounds.off.remove(at);
                // Turned on: let it be heard once.
                if !cfg!(test) {
                    leafy_core::sounds::preview(&config.sounds.theme, id, config.sounds.volume);
                }
            } else {
                config.sounds.off.push(id.to_string());
            }
        }
        RowKind::AppsHint | RowKind::AddonsHint | RowKind::AddonsFolder | RowKind::AddonNew => return false,
        RowKind::Addon(i) => {
            let Some(id) = leafy_core::addons::list().get(i as usize).map(|a| a.id.clone()) else { return false };
            let on = !config.addons.contains_key(&id);
            return leafy_core::addons::set(config, &id, on);
        }
        RowKind::ChangedApp(i) => {
            let (t, i) = (&mut config.theme, i as usize);
            if i < t.apps_hidden.len() {
                t.apps_hidden.remove(i);
            } else if i - t.apps_hidden.len() < t.app_names.len() {
                t.app_names.remove(i - t.apps_hidden.len());
            } else {
                return false;
            }
        }
        RowKind::NotifApp(i) => {
            let apps = notif_app_names(config, &crate::sysstate::get());
            let Some(app) = apps.get(i as usize) else { return false };
            if let Some(at) = config.theme.notif_blocked.iter().position(|b| b.eq_ignore_ascii_case(app)) {
                config.theme.notif_blocked.remove(at);
            } else {
                config.theme.notif_blocked.push(app.clone());
            }
        }
        RowKind::PowerProfile => {
            let sys = crate::sysstate::get();
            if sys.profiles.is_empty() {
                return false;
            }
            let at = sys.profile.as_ref().and_then(|p| sys.profiles.iter().position(|x| x == p)).unwrap_or(0) as i32;
            let n = sys.profiles.len() as i32;
            let next = (at + delta).rem_euclid(n) as usize;
            crate::sysstate::set_profile(&sys.profiles[next]);
            return false;
        }
        RowKind::Ntp => {
            crate::sysstate::set_ntp(!crate::sysstate::get().ntp.unwrap_or(false));
            return false;
        }
        RowKind::Timezone => {
            let current = crate::sysstate::get().timezone.unwrap_or_else(|| "UTC".into());
            let zones = zones();
            let at = zones.iter().position(|(z, _)| *z == current).unwrap_or(0) as i32;
            crate::sysstate::set_timezone(&zones[(at + delta).rem_euclid(zones.len() as i32) as usize].0);
            return false;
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
        | RowKind::LoginEdit
        | RowKind::LoginPreview
        | RowKind::LoginMessage
        | RowKind::ActionClearNotifications
        | RowKind::ActionResetPage
        | RowKind::WallpaperImage
        | RowKind::CursorImage
        | RowKind::Credit => return false,
        RowKind::Info => return five_clicks(config),
        RowKind::UpdateCheck => config.update_check = !config.update_check,
        RowKind::FetchLogo | RowKind::FetchStyle | RowKind::FetchAuto => {
            let f = &mut config.fetch;
            match kind {
                RowKind::FetchLogo => f.logo = turn(&leafy_core::fetch::LOGOS, &f.logo, delta),
                RowKind::FetchStyle => f.style = turn(&leafy_core::fetch::STYLES, &f.style, delta),
                _ => f.auto = !f.auto,
            }
        }
        RowKind::PrideOff => {
            leafy_core::pride::off(&mut config.theme);
            pride_walls("");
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

/// The version was clicked: the fifth time in a row changes the leaf.
fn five_clicks(config: &mut Config) -> bool {
    static CLICKS: std::sync::Mutex<Option<(std::time::Instant, u32)>> = std::sync::Mutex::new(None);
    let Ok(mut c) = CLICKS.lock() else { return false };
    let n = c.filter(|c| c.0.elapsed().as_millis() < 2500).map_or(1, |c| c.1 + 1);
    *c = (n < 5).then(|| (std::time::Instant::now(), n));
    if n < 5 {
        return false;
    }
    let chance = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64 / 1000);
    leafy_core::pride::next(&mut config.theme, chance);
    pride_walls(&config.theme.pride);
    true
}

/// Three wallpapers in the flag's colours beside the user's own (soft bands,
/// the flag, a slanted blend); no flag: they go.
fn pride_walls(flag: &str) {
    if cfg!(test) {
        return;
    }
    let dir = leafy_core::paths::data_dir().join("wallpapers/pride");
    let cols = leafy_core::pride::stripes(flag);
    let flag = flag.to_string();
    std::thread::spawn(move || {
        let _ = std::fs::remove_dir_all(&dir);
        if cols.is_empty() || std::fs::create_dir_all(&dir).is_err() {
            return;
        }
        const W: u32 = 1920;
        const H: u32 = 1080;
        let base = Color::rgb(22, 18, 28);
        let blend = |t: f32| {
            let x = t.clamp(0.0, 0.9999) * (cols.len() - 1) as f32;
            let f = x.fract();
            cols[x as usize].mix(cols[x as usize + 1], f * f * (3.0 - 2.0 * f))
        };
        let soft = |_: u32, y: u32| base.mix(blend(y as f32 / H as f32), 0.55);
        let bands = |_: u32, y: u32| if (H / 4..H / 4 * 3).contains(&y) { base.mix(cols[(((y - H / 4) as usize) * cols.len() / (H / 2) as usize).min(cols.len() - 1)], 0.85) } else { base };
        let slant = |x: u32, y: u32| base.mix(blend((x as f32 + y as f32 * 0.9) / (W as f32 + H as f32 * 0.9)), 0.5);
        let all: [(&str, &dyn Fn(u32, u32) -> Color); 3] = [("soft", &soft), ("flag", &bands), ("slant", &slant)];
        for (name, at) in all {
            let px: Vec<u8> = (0..H).flat_map(|y| (0..W).map(move |x| (x, y))).flat_map(|(x, y)| { let c = at(x, y); [c.r, c.g, c.b, 255] }).collect();
            let _ = leafy_core::fsio::save(&dir.join(format!("{flag}-{name}.png")), &leafy_render::png::encode_png(W, H, &px));
        }
    });
}

/// Undo the changes of one page. Only the config groups that page owns are
/// touched, so "Reset" never silently throws away another page's work.
pub fn reset_section(config: &mut Config, section: Section) {
    let defaults = Config::default();
    match section {
        Section::Appearance => {
            reset_section(config, Section::Icons);
            reset_section(config, Section::Wallpaper);
            reset_section(config, Section::Glass);
            config.ultra = None;
            config.theme.mode = defaults.theme.mode;
            config.theme.palette = String::new();
            config.theme.palette_day = String::new();
            config.theme.palette_accent = 0;
            config.theme.radius = defaults.theme.radius;
            config.theme.smoothing = defaults.theme.smoothing;
            config.theme.animations = defaults.theme.animations;
            config.theme.dynamic = defaults.theme.dynamic;
            config.theme.vividness = defaults.theme.vividness;
            config.theme.accent_index = defaults.theme.accent_index;
            config.theme.seed = defaults.theme.seed;
            config.theme.scheme = defaults.theme.scheme;
            config.theme.bg_saturation = defaults.theme.bg_saturation;
            config.theme.bg_lightness = defaults.theme.bg_lightness;
            config.theme.amoled = defaults.theme.amoled;
            config.theme.music_wave = defaults.theme.music_wave;
            config.theme.motion = defaults.theme.motion;
            config.theme.motion_curve = defaults.theme.motion_curve;
            config.theme.motion_speed = defaults.theme.motion_speed;
            config.motion_blur = defaults.motion_blur;
        }
        Section::Icons => {
            config.theme.icon_weight = defaults.theme.icon_weight;
            config.theme.icon_style = defaults.theme.icon_style;
            config.theme.icon_pack = defaults.theme.icon_pack.clone();
            config.theme.icon_tint = defaults.theme.icon_tint;
            config.theme.icon_color = defaults.theme.icon_color.clone();
            config.theme.plate_color = defaults.theme.plate_color.clone();
            config.theme.icon_fill = defaults.theme.icon_fill;
            config.theme.icon_plate = defaults.theme.icon_plate;
        }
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
            config.decor = defaults.decor.clone();
            config.window_jelly = defaults.window_jelly;
            config.window_glide = defaults.window_glide;
            config.minimize_effect = defaults.minimize_effect;
            config.xwayland = defaults.xwayland;
        }
        Section::Wallpaper => {
            config.wallpaper = defaults.wallpaper;
            config.wallpaper_image = defaults.wallpaper_image;
            config.wall = leafy_core::config::WallConfig { themed: std::mem::take(&mut config.wall.themed), ..Default::default() };
            config.theme.dynamic = defaults.theme.dynamic;
        }
        Section::Bar => {
            config.theme.float_gap = defaults.theme.float_gap;
            config.theme.battery_style = defaults.theme.battery_style;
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
            config.output.night_light = defaults.output.night_light;
            config.output.night_warmth = defaults.output.night_warmth;
            config.output.night_schedule = defaults.output.night_schedule;
            config.output.screen_off_s = defaults.output.screen_off_s;
            config.output.awake = defaults.output.awake;
            config.output.mode = defaults.output.mode.clone();
        }
        Section::Tablet => {
            config.theme.tablet_mode = defaults.theme.tablet_mode;
            config.theme.drawer_style = defaults.theme.drawer_style;
            config.theme.gesture_handle = defaults.theme.gesture_handle;
            for i in 0..3 {
                *nav_size_mut(&mut config.theme, i) = nav_size(&defaults.theme, i).0;
            }
            config.theme.handle_color = defaults.theme.handle_color.clone();
            config.theme.nav_color = defaults.theme.nav_color.clone();
            config.theme.home_icon = defaults.theme.home_icon;
            config.theme.home_cols = defaults.theme.home_cols;
            config.theme.home_rows = defaults.theme.home_rows;
            config.theme.home_dock = defaults.theme.home_dock;
            config.theme.home_locked = defaults.theme.home_locked;
            config.theme.drawer_icon = defaults.theme.drawer_icon;
            config.theme.drawer_cols = defaults.theme.drawer_cols;
            config.theme.drawer_labels = defaults.theme.drawer_labels;
            config.theme.drawer_fill = defaults.theme.drawer_fill;
            config.theme.drawer_search = defaults.theme.drawer_search;
            config.theme.tap_sleep = defaults.theme.tap_sleep;
            config.theme.split_shade = defaults.theme.split_shade;
            config.theme.home_labels = defaults.theme.home_labels;
            config.theme.desktop_endings = defaults.theme.desktop_endings;
            config.theme.desktop_icons = defaults.theme.desktop_icons;
            config.theme.recents_style = defaults.theme.recents_style;
        }
        Section::Sound => {
            config.theme.osd_percent = defaults.theme.osd_percent;
            config.sounds = defaults.sounds.clone();
        }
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
            config.access = defaults.access;
        }
        Section::Login => (config.lock, config.login) = (defaults.lock, defaults.login),
        Section::Game => {
            config.theme.gamepad = defaults.theme.gamepad;
            config.theme.pad_speed = defaults.theme.pad_speed;
            config.theme.pad_menu = defaults.theme.pad_menu;
            config.theme.pad_pause = defaults.theme.pad_pause;
            config.theme.pad_layout = defaults.theme.pad_layout;
        }
        Section::Input => {
            config.cursor_system = defaults.cursor_system;
            config.cursor_cutout = defaults.cursor_cutout;
            config.cursor_stem = defaults.cursor_stem;
            config.cursor_size = defaults.cursor_size;
            config.cursor_image = defaults.cursor_image.clone();
            config.cursor_shake = defaults.cursor_shake;
            config.cursor_shake_size = defaults.cursor_shake_size;
            config.cursor_shake_flips = defaults.cursor_shake_flips;
            config.cursor_tail = defaults.cursor_tail;
            config.cursor_blur = defaults.cursor_blur;
            config.cursor_light = defaults.cursor_light;
            config.input = defaults.input.clone();
            reset_section(config, Section::Game);
        }
        Section::Notifications => {
            config.theme.notif_max = defaults.theme.notif_max;
            config.theme.notif_mark = defaults.theme.notif_mark;
            config.theme.notif_icons = defaults.theme.notif_icons;
            config.theme.notif_lines = defaults.theme.notif_lines;
            config.theme.notif_blocked.clear();
        }
        Section::Apps => config.auto.rules.clear(),
        Section::AppSettings => config.apps.clear(),
        Section::Addons => {
            for id in config.addons.keys().cloned().collect::<Vec<_>>() {
                leafy_core::addons::set(config, &id, false);
            }
        }
        Section::Network
        | Section::Power
        | Section::Privacy
        | Section::About => {}
    }
}

/// Geometry shared by painting and hit testing.
pub struct Layout {
    pub panel: Rect,
    pub header: Rect,
    pub sidebar: Vec<Rect>,
    /// Where the sidebar list shows (it scrolls inside), and how far it
    /// can scroll.
    pub side_area: Rect,
    pub side_max: f32,
    pub rows: Vec<(RowKind, Rect)>,
    /// Height of the page (title and rows, unscrolled), for scrolling.
    pub content_h: f32,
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

/// `screen` is where the panel may go; in tablet mode that is the app area
/// (under the status bar, above the gesture handle) and the panel fills it
/// like an Android app, with no window controls (back closes it).
/// The search field of the window, over the list of pages.
const SEARCH_H: f32 = 44.0;

pub fn search_field(l: &Layout, scale: f32) -> Rect {
    Rect::new(l.side_area.x + 16.0 * scale, l.side_area.y - (SEARCH_H + 10.0) * scale, l.side_area.w - 16.0 * scale, SEARCH_H * scale)
}

pub fn layout_for(screen: Rect, config: &Config, panel: &SettingsPanel, scale: f32) -> Layout {
    let tablet = config.theme.tablet_mode;
    let rect = if tablet || panel.windowed {
        screen
    } else {
        let width = (980.0 * scale).min(screen.w * 0.92);
        let height = (800.0 * scale).min(screen.h * 0.94);
        Rect::new(screen.x + (screen.w - width) * 0.5, screen.y + (screen.h - height) * 0.5, width, height)
    };
    let pad = 24.0 * scale;
    let header = Rect::new(rect.x, rect.y, rect.w, 40.0 * scale);
    let footer = Rect::new(rect.x, rect.bottom() - 18.0 * scale, rect.w, 18.0 * scale);
    let sidebar_w = (280.0 * scale).min(rect.w * 0.3);
    // Sidebar: grouped cards of a fixed size; a short window scrolls the
    // list instead of squeezing it.
    let groups = Section::ALL.last().map_or(0, |s| s.group()) as f32;
    let group_gap = 12.0 * scale;
    let item_gap = 2.0 * scale;
    // Under the fake title bar of the shell panel; at the top in a window.
    let top_pad = if panel.windowed { 12.0 * scale } else { 48.0 * scale };
    let n = Section::ALL.len() as f32;
    let item_h = 46.0 * scale;
    // A window has its search field over the list.
    let list_top = if panel.windowed { top_pad + (SEARCH_H + 10.0) * scale } else { top_pad };
    let side_area = Rect::new(rect.x, rect.y + list_top, sidebar_w, (footer.y - rect.y - list_top).max(0.0));
    let list_h = n * (item_h + item_gap) + groups * group_gap;
    let side_max = (list_h - side_area.h + 8.0 * scale).max(0.0);
    let mut sy = rect.y + list_top - panel.anim.side_scroll.clamp(0.0, side_max);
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
        rect.y + top_pad - 4.0 * scale,
        rect.w - sidebar_w - pad * 2.0,
        footer.y - rect.y - top_pad,
    );
    // Rows sit under a large title; they are touching cards (3 px apart).
    let top = content.y + 56.0 * scale;
    let shown = visible_rows(config, panel.section);
    let count_rows = shown.len().max(1) as f32;
    // Rows shrink (down to 20 px) before a long page would run into the
    // footer; the settings window has no scrolling.
    // A window scrolls long pages instead (rows keep a comfortable 54 px).
    let row_h = if panel.windowed {
        54.0 * scale
    } else {
        ((footer.y - top - 10.0 * scale) / count_rows - 3.0 * scale).clamp(20.0 * scale, 58.0 * scale)
    };
    let top = if panel.windowed { top - panel.anim.scroll } else { top };
    // In a narrow window a slider goes under its label, in a taller row.
    let stacked = slider_stacked(content, scale);
    let mut y = top;
    let mut before: Option<(Control, bool)> = None;
    let rows: Vec<(RowKind, Rect)> = shown
        .into_iter()
        .map(|row| {
            let h = match row.control {
                Control::Slider if panel.windowed && stacked => 72.0 * scale,
                Control::Swatches if panel.windowed && stacked => 86.0 * scale,
                Control::Curve => 236.0 * scale,
                Control::Head => row_h * 0.6,
                _ => row_h,
            };
            if breaks(before, &row) {
                y += row_h * 0.2;
            }
            before = Some((row.control, row.inset));
            let r = Rect::new(content.x, y, content.w, h);
            y += h + 3.0 * scale;
            (row.kind, r)
        })
        .collect();
    let content_h = y - top + 56.0 * scale + 24.0 * scale;
    let close = if tablet || panel.windowed {
        Rect::new(rect.x, rect.y, 0.0, 0.0)
    } else {
        Rect::new(rect.x + 18.0 * scale, rect.y + 14.0 * scale, 14.0 * scale, 14.0 * scale)
    };
    Layout {
        panel: rect,
        header,
        close,
        sidebar,
        side_area,
        side_max,
        rows,
        content_h,
        footer,
        content,
    }
}

/// A new card starts at `row`, away from the one above.
fn breaks(before: Option<(Control, bool)>, row: &Row) -> bool {
    let Some((control, inset)) = before else { return false };
    let folds = control == Control::Fold || inset;
    row.control == Control::Head || row.kind == RowKind::ActionResetPage || row.control == Control::Fold && !folds
}

pub fn hit(layout: &Layout, x: f32, y: f32) -> Hit {
    if !layout.panel.contains(x, y) {
        return Hit::Outside;
    }
    for (index, rect) in layout.sidebar.iter().enumerate() {
        if rect.contains(x, y) && layout.side_area.contains(x, y) {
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
    let tablet = config.theme.tablet_mode;
    // Tablet: an app filling its area, square like every full-screen app.
    let corner = if tablet { 0.0 } else { (config.theme.radius * 1.6 * scale).max(12.0) };

    let windowed = panel.windowed;
    if !tablet && !windowed {
        scene.push_shadow_off(rect, 12.0 * scale,
            corner,
            Color::BLACK.with_alpha(0.35),
            34.0 * scale,
        );
    }
    if !windowed {
        scene.push_glass(rect, corner, theme.panel_glass(theme.roles.container, 0.96));
    }

    if !windowed {
        // Title bar: window controls in the accent colour and a centred title,
        // the same language as every other LeafyUI window (none on a tablet).
        let dot = layout.close.w;
        for (i, c) in [theme.roles.primary, theme.roles.primary.with_alpha(0.6), theme.roles.primary.with_alpha(0.35)].into_iter().enumerate() {
            scene.push_solid(
                Rect::new(layout.close.x + i as f32 * (dot + 8.0 * scale), layout.close.y, dot, dot),
                dot * 0.5,
                c,
            );
        }
        quads.clear();
        let title = leafy_core::i18n::t("Settings");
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
    }

    // Sidebar: grouped cards like Android settings. Items of one group touch
    // (small inner corners); the first/last of a group keep big outer ones.
    // Each page has a pastel icon circle, a title and a one-line subtitle.
    let icon_w = config.theme.icon_weight;
    let hover = panel.anim.hover;
    let over = |r: Rect| hover.is_some_and(|(x, y)| r.contains(x, y));
    let sel_index = Section::ALL.iter().position(|s| *s == panel.section).unwrap_or(0);
    // The highlight glides from the page being left (window only).
    let glide = panel.anim.from.and_then(|(from, t)| Section::ALL.iter().position(|s| *s == from).map(|i| (i, t))).filter(|(i, t)| *i != sel_index && *t < 1.0);
    let item_corners = |index: usize, item: Rect| {
        let section = Section::ALL[index];
        let first = index == 0 || Section::ALL[index - 1].group() != section.group();
        let last = index + 1 == Section::ALL.len() || Section::ALL[index + 1].group() != section.group();
        let big = (item.h * 0.36).min(18.0 * scale);
        let small = 5.0 * scale;
        Corners {
            tl: if first { big } else { small },
            tr: if first { big } else { small },
            bl: if last { big } else { small },
            br: if last { big } else { small },
        }
    };
    let side_start = scene.cmds.len();
    // How much of a sidebar item is inside the scrolled list (it fades
    // out at the list's edges; fully outside it is not drawn).
    let sa = layout.side_area;
    let vis = |r: Rect| -> f32 { ((r.bottom().min(sa.bottom()) - r.y.max(sa.y)) / r.h.max(1.0)).clamp(0.0, 1.0) };
    for (index, section) in Section::ALL.iter().enumerate() {
        let item = layout.sidebar[index];
        let v = vis(item);
        if v <= 0.0 {
            continue;
        }
        let st = scene.cmds.len();
        let selected = *section == panel.section && glide.is_none();
        let rest = theme.roles.container_low.with_alpha(0.55);
        let bg = if selected {
            theme.roles.secondary_container
        } else if over(item) {
            theme.roles.container_high.with_alpha(0.8)
        } else {
            rest
        };
        scene.push_solid_corners(item, item_corners(index, item), bg);
        crate::rim(scene, theme, item, item_corners(index, item), 1.0);
        if v < 0.999 {
            scene.fade_from(st, v * v);
        }
    }
    if let Some((from, t)) = glide.filter(|(from, _)| vis(layout.sidebar[*from]) > 0.0 || vis(layout.sidebar[sel_index]) > 0.0) {
        // Ease out with a little overshoot, stretching along the way.
        let e = 1.0 - (1.0 - t).powi(3);
        let a = layout.sidebar[from];
        let b = layout.sidebar[sel_index];
        let stretch = (t * std::f32::consts::PI).sin() * 0.12;
        let h = a.h + (b.h - a.h) * e;
        let r = Rect::new(a.x, a.y + (b.y - a.y) * e - h * stretch * 0.5, a.w, h * (1.0 + stretch));
        scene.push_solid(r, (r.h * 0.42).min(20.0 * scale), theme.roles.secondary_container);
    }
    for (index, section) in Section::ALL.iter().enumerate() {
        let item = layout.sidebar[index];
        let v = vis(item);
        if v <= 0.0 {
            continue;
        }
        let st = scene.cmds.len();
        let selected = *section == panel.section && glide.is_none_or(|(_, t)| t > 0.5);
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
        // Cut with an ellipsis at the card's edge, never past it.
        let room = item.right() - tx - 10.0 * scale;
        let name = crate::widgets::fit_text(text, section.name(), 1, 13.5 * scale, room);
        text.layout(&name, 1, 13.5 * scale, tx, title_base, fg, quads);
        if two_lines {
            let sub = crate::widgets::fit_text(text, section.sub(), 0, 11.0 * scale, room);
            text.layout(&sub, 0, 11.0 * scale, tx, item.y + item.h * 0.72, sub_fg, quads);
        }
        scene.push_text(quads, Some(sa));
        if v < 0.999 {
            scene.fade_from(st, v * v);
        }
    }

    if windowed {
        scene.clip_from(side_start, Rect::new(rect.x, sa.y, layout.side_area.w + 8.0 * scale, sa.h));
    }
    if panel.searching {
        return;
    }
    let page_start = scene.cmds.len();
    let title_dy = if windowed { -panel.anim.scroll } else { 0.0 };
    // Large page title, like Settings on Android 16.
    quads.clear();
    let head_room = layout.content.w - 8.0 * scale;
    let title = crate::widgets::fit_text(text, panel.section.name(), 1, 28.0 * scale, head_room);
    text.layout(
        &title,
        1,
        28.0 * scale,
        layout.content.x + 4.0 * scale,
        layout.content.y + 34.0 * scale + title_dy,
        theme.roles.on_surface,
        quads,
    );
    scene.push_text(quads, Some(rect));

    // Rows are segmented cards: big outer corners, small inner ones.
    let visible = visible_rows(config, panel.section);
    for (index, (row, (_, row_rect))) in visible.iter().zip(layout.rows.iter()).enumerate() {
        let selected = index == panel.selected;
        let big = (row_rect.h * 0.5).min(27.0 * scale);
        let small = 6.0 * scale;
        if row.control == Control::Head {
            quads.clear();
            let label = crate::widgets::fit_text(text, &row.label, 1, 13.5 * scale, row_rect.w - 40.0 * scale);
            text.layout(&label, 1, 13.5 * scale, row_rect.x + 20.0 * scale, row_rect.bottom() - 9.0 * scale, theme.roles.primary, quads);
            scene.push_text(quads, Some(rect));
            continue;
        }
        let above = index.checked_sub(1).map(|i| &visible[i]);
        let first = above.is_none_or(|a| a.control == Control::Head || breaks(Some((a.control, a.inset)), row));
        let last = visible.get(index + 1).is_none_or(|n| breaks(Some((row.control, row.inset)), n));
        let (up, down) = (if first { big } else { small }, if last { big } else { small });
        let corners = Corners { tl: up, tr: up, bl: down, br: down };
        let row_bg = if selected && !windowed {
            theme.roles.secondary_container.with_alpha(0.55)
        } else if over(*row_rect) {
            theme.roles.container_high.with_alpha(0.75)
        } else {
            theme.roles.container_low.with_alpha(0.6)
        };
        scene.push_solid_corners(*row_rect, corners, row_bg);
        crate::rim(scene, theme, *row_rect, corners, 1.0);
        quads.clear();
        let stacked = matches!(row.control, Control::Slider | Control::Swatches) && slider_stacked(*row_rect, scale) && row_rect.h > 60.0 * scale;
        let label_y = if stacked || row.control == Control::Curve { row_rect.y + 26.0 * scale } else { row_rect.y + row_rect.h * 0.5 + 5.0 * scale };
        // The label stops (with an ellipsis) before the control.
        let value_w = text.measure(&row.value, 1, 11.5 * scale);
        let control_w = match row.control {
            Control::Switch => 52.0 * scale,
            Control::Choice => choice_pill(&row.value, *row_rect, text, scale).w,
            Control::Slider if stacked => value_w,
            Control::Slider => 260.0 * scale + value_w + 12.0 * scale - 16.0 * scale,
            Control::Action | Control::Info => value_w,
            Control::Swatches if stacked => 0.0,
            Control::Fold => value_w + 30.0 * scale,
            Control::Head | Control::Curve => 0.0,
            Control::Swatches => crate::accent::swatches(config).0.len() as f32 * SWATCH * scale,
        };
        // What came out of a folded group stands a step in.
        let step = if row.inset { 34.0 * scale } else { 20.0 * scale };
        let label_max = row_rect.w - step - 16.0 * scale - control_w - 14.0 * scale;
        let label = crate::widgets::fit_text(text, &row.label, 1, 14.5 * scale, label_max);
        text.layout(&label, 1, 14.5 * scale, row_rect.x + step, label_y, theme.roles.on_surface, quads);
        scene.push_text(quads, Some(rect));
        let knob = panel.anim.knobs.get(&row.kind).copied().unwrap_or(if row.on { 1.0 } else { 0.0 });
        paint_control(row, *row_rect, config, theme, text, quads, scene, rect, scale, knob);
    }
    // A new page rises in (M3 shared axis).
    if panel.anim.page < 1.0 {
        let e = 1.0 - (1.0 - panel.anim.page.clamp(0.0, 1.0)).powi(3);
        scene.transform_from(page_start, (layout.content.x, layout.content.y), 1.0, 0.0, (1.0 - e) * 24.0 * scale);
        scene.fade_from(page_start, e);
    }

}

/// A slider goes under its label when the row is too narrow for both on
/// one line (as on Android).
pub fn slider_stacked(rect: Rect, scale: f32) -> bool {
    rect.w < 620.0 * scale
}

/// Slider track of a settings row (also used to turn a click into a value).
pub fn slider_track(rect: Rect, scale: f32) -> Rect {
    if slider_stacked(rect, scale) {
        let thick = 20.0 * scale;
        return Rect::new(rect.x + 18.0 * scale, rect.bottom() - thick - 13.0 * scale, rect.w - 36.0 * scale, thick);
    }
    let thick = 22.0 * scale;
    let w = 240.0 * scale;
    Rect::new(rect.right() - 20.0 * scale - w, rect.y + (rect.h - thick) * 0.5, w, thick)
}

/// Where the curve is drawn in its row.
fn curve_box(row: Rect, scale: f32) -> Rect {
    Rect::new(row.x + 26.0 * scale, row.y + 50.0 * scale, row.w - 52.0 * scale, row.h - 68.0 * scale)
}

fn band_x(b: Rect, i: usize) -> f32 {
    b.x + b.w * (i + 1) as f32 / (leafy_core::spring::BANDS + 1) as f32
}

/// A press or a drag over the curve: the nearest band goes to the pointer.
pub fn set_curve(config: &mut Config, row: Rect, scale: f32, x: f32, y: f32) -> bool {
    use leafy_core::spring::{BANDS, BAND_HIGH, BAND_LOW};
    let b = curve_box(row, scale);
    let Some(i) = (0..BANDS).min_by(|i, j| (band_x(b, *i) - x).abs().total_cmp(&(band_x(b, *j) - x).abs())) else { return false };
    let v = BAND_LOW + (b.bottom() - y) / b.h * (BAND_HIGH - BAND_LOW);
    // Two decimals, and the two ends hold on a little.
    let v = [0.0f32, 1.0].into_iter().find(|e| (v - e).abs() < 0.03).unwrap_or((v * 100.0).round() / 100.0).clamp(BAND_LOW, BAND_HIGH);
    let was = std::mem::replace(&mut config.theme.motion_curve[i], v);
    was != v
}

/// M3 switch: an outlined track that fills with primary; `k`: 0 off, 1 on.
pub fn paint_switch(scene: &mut Scene, theme: &Theme, track: Rect, k: f32, scale: f32) {
    let k = k.clamp(0.0, 1.1);
    let kc = k.min(1.0);
    scene.push_solid(track, track.h * 0.5, theme.roles.outline.mix(theme.roles.primary, kc));
    if kc < 1.0 {
        let inner = Rect::new(track.x + 2.0 * scale, track.y + 2.0 * scale, track.w - 4.0 * scale, track.h - 4.0 * scale);
        scene.push_solid(inner, inner.h * 0.5, theme.roles.surface_variant.with_alpha(1.0 - kc));
    }
    let knob = (16.0 + 8.0 * kc) * scale;
    let (x0, x1) = (track.x + 8.0 * scale, track.right() - 28.0 * scale);
    scene.push_solid(Rect::new(x0 + (x1 - x0) * k, track.y + (track.h - knob) * 0.5, knob, knob), knob * 0.5, theme.roles.outline.mix(theme.roles.on_primary, kc));
}

/// An equaliser: a band for every moment, the curve through their knobs.
fn paint_curve(scene: &mut Scene, row: Rect, theme: &Theme, points: &[f32; leafy_core::spring::BANDS], scale: f32) {
    use leafy_core::spring::{curve, BAND_HIGH, BAND_LOW};
    let (s, r) = (scale, &theme.roles);
    let b = curve_box(row, s);
    let y = |v: f32| b.bottom() - (v - BAND_LOW) / (BAND_HIGH - BAND_LOW) * b.h;
    // Where it starts and where it ends.
    for v in [0.0, 1.0] {
        scene.push_solid(Rect::new(b.x, y(v) - 0.5 * s, b.w, 1.0 * s), 0.0, r.outline_variant.with_alpha(0.8));
    }
    let wide = 14.0 * s;
    for (i, v) in points.iter().enumerate() {
        let x = band_x(b, i) - wide * 0.5;
        let track = Rect::new(x, b.y, wide, b.h);
        crate::pane(scene, theme, track, Corners::uniform(wide * 0.5), r.container_highest.with_alpha(0.7));
        let (top, bottom) = (y(v.max(0.0)), y(v.min(0.0)));
        scene.push_solid(Rect::new(x, top, wide, (bottom - top).max(1.0)), wide * 0.3, r.primary.with_alpha(0.45));
    }
    // The line, in dots close enough to be one.
    let n = (b.w / (1.5 * s)).max(2.0) as usize;
    let d = 3.0 * s;
    for i in 0..=n {
        let at = |i: usize| y(curve(points, i as f32 / n as f32)).clamp(b.y, b.bottom());
        // (Where it is steep they reach for the next one.)
        let (from, to) = (at(i), at((i + 1).min(n)));
        scene.push_solid(Rect::new(b.x + b.w * i as f32 / n as f32 - d * 0.5, from.min(to) - d * 0.5, d, d + (from - to).abs()), d * 0.5, r.primary);
    }
    for (i, v) in points.iter().enumerate() {
        let (w, h) = (26.0 * s, 12.0 * s);
        let knob = Rect::new(band_x(b, i) - w * 0.5, y(*v) - h * 0.5, w, h);
        crate::pane(scene, theme, knob, Corners::uniform(h * 0.5), r.primary);
    }
}

/// Room of one accent swatch, px.
const SWATCH: f32 = 34.0;

/// Where the accent swatches of a row are: at its end, or under the label
/// in a narrow window.
pub fn swatch_rects(rect: Rect, n: usize, scale: f32) -> Vec<Rect> {
    let stacked = slider_stacked(rect, scale) && rect.h > 60.0 * scale;
    let n_f = n.max(1) as f32;
    let step = if stacked { ((rect.w - 32.0 * scale) / n_f).min(44.0 * scale) } else { SWATCH * scale };
    let d = (step - 6.0 * scale).min(30.0 * scale);
    let x = if stacked { rect.x + 16.0 * scale } else { rect.right() - 14.0 * scale - step * n_f };
    let mid = if stacked { rect.bottom() - 28.0 * scale } else { rect.y + rect.h * 0.5 };
    (0..n).map(|i| Rect::new(x + step * i as f32 + (step - d) * 0.5, mid - d * 0.5, d, d)).collect()
}

/// Take the accent clicked at `x`; `false` beside them all.
pub fn click_swatch(config: &mut Config, rect: Rect, scale: f32, x: f32) -> bool {
    let n = crate::accent::swatches(config).0.len();
    let Some(i) = swatch_rects(rect, n, scale).iter().position(|r| x >= r.x - 3.0 * scale && x <= r.right() + 3.0 * scale) else { return false };
    crate::accent::pick(config, i);
    true
}

pub fn section_glyph(section: Section) -> char {
    use crate::iconfont::glyph as g;
    match section {
        Section::Appearance => g::PALETTE,
        Section::Icons => g::SQUARES,
        Section::Wallpaper => g::IMAGE,
        Section::Bar => g::SLIDERS,
        Section::Windows => g::DESKTOP,
        Section::Glass => g::EYEDROPPER,
        Section::Display => g::DESKTOP,
        Section::Tablet => g::DEVICE_ROTATE,
        Section::Sound => g::SPEAKER_HIGH,
        Section::Input => g::SLIDERS,
        Section::Network => g::WIFI_HIGH,
        Section::Power => g::POWER,
        Section::Apps => g::SQUARES,
        Section::AppSettings => g::TERMINAL,
        Section::Addons => g::SPARKLE,
        Section::Notifications => g::BELL,
        Section::Language => g::GLOBE,
        Section::Accessibility => g::SUN,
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
    knob_t: f32,
) {
    let right = rect.right() - 16.0 * scale;
    let mid = rect.y + rect.h * 0.5;
    match row.control {
        Control::Switch => {
            // `knob_t` slides 0 (off) → 1 (on); the shell panel passes the
            // state itself, the window a spring.
            paint_switch(scene, theme, Rect::new(right - 52.0 * scale, mid - 16.0 * scale, 52.0 * scale, 32.0 * scale), knob_t, scale);
        }
        Control::Slider => {
            // The shared Slide.qml control: 6px feat track, 5px gap, handle
            // protruding past the track. One slider everywhere, always.
            let track = slider_track(rect, scale);
            let fraction = fraction(config, row.kind);
            if row.kind == RowKind::AccentHue {
                // The track shows the colours it picks from.
                let n = 24;
                for i in 0..n {
                    let w = track.w / n as f32;
                    let r = track.h * 0.5;
                    let corners = Corners { tl: if i == 0 { r } else { 0.0 }, bl: if i == 0 { r } else { 0.0 }, tr: if i + 1 == n { r } else { 0.0 }, br: if i + 1 == n { r } else { 0.0 } };
                    let cell = Rect::new((track.x + w * i as f32).round(), track.y, (track.x + w * (i + 1) as f32).round() - (track.x + w * i as f32).round(), track.h);
                    scene.push_solid_corners(cell, corners, crate::accent::of_hue((i as f32 + 0.5) / n as f32));
                }
                let d = track.h + 6.0 * scale;
                let knob = Rect::new((track.x + track.w * fraction - d * 0.5).clamp(track.x - 3.0 * scale, track.right() + 3.0 * scale - d), mid_of(track) - d * 0.5, d, d);
                scene.push_solid(knob, d * 0.5, theme.roles.on_surface);
                let i = 3.0 * scale;
                scene.push_solid(Rect::new(knob.x + i, knob.y + i, d - 2.0 * i, d - 2.0 * i), d * 0.5, crate::accent::of_hue(fraction));
            } else {
                crate::widgets::slider_dotted(scene, track, fraction, theme, scale);
            }
            quads.clear();
            let width = text.measure(&row.value, 1, 11.5 * scale);
            // Stacked: the value at the end of the label line.
            let (vx, vy) = if slider_stacked(rect, scale) {
                (right - width, rect.y + 25.0 * scale)
            } else {
                (track.x - 12.0 * scale - width, mid + 4.0 * scale)
            };
            text.layout(&row.value, 1, 11.5 * scale, vx, vy, theme.roles.on_surface_variant, quads);
            scene.push_text(quads, Some(clip));
        }
        Control::Choice => {
            let pill = choice_pill(&row.value, rect, text, scale);
            crate::pane(scene, theme, pill, Corners::uniform(pill.h * 0.5), theme.control());
            quads.clear();
            text.layout(&row.value, 1, 12.5 * scale, pill.x + 14.0 * scale, mid + 4.4 * scale, theme.roles.on_surface, quads);
            scene.push_text(quads, Some(clip));
            let d = 13.0 * scale;
            let arrow = Rect::new(pill.right() - 11.0 * scale - d, mid - d * 0.5, d, d);
            crate::iconfont::draw(scene, text, arrow, crate::iconfont::glyph::CARET_DOWN, leafy_core::config::IconWeight::Bold, theme.roles.on_surface_variant);
        }
        Control::Swatches => {
            let (list, on) = crate::accent::swatches(config);
            for (i, (c, r)) in list.iter().zip(swatch_rects(rect, list.len(), scale)).enumerate() {
                if on == Some(i) {
                    // Picked: a ring, and the less round shape of active things.
                    let o = 3.0 * scale;
                    let ring = Rect::new(r.x - o, r.y - o, r.w + 2.0 * o, r.h + 2.0 * o);
                    scene.push_solid(ring, ring.h * 0.3 + o, theme.roles.on_surface);
                    let gap = Rect::new(r.x - o * 0.4, r.y - o * 0.4, r.w + o * 0.8, r.h + o * 0.8);
                    scene.push_solid(gap, gap.h * 0.3 + o * 0.4, theme.roles.container);
                }
                crate::pane(scene, theme, r, leafy_render::Corners::uniform(r.h * if on == Some(i) { 0.3 } else { 0.5 }), *c);
            }
        }
        Control::Curve => paint_curve(scene, rect, theme, &config.theme.motion_curve, scale),
        Control::Head => {}
        Control::Fold => {
            // How many are inside, and the arrow (down when they are shown).
            let d = 16.0 * scale;
            let arrow = Rect::new(right - d, mid - d * 0.5, d, d);
            let glyph = if row.on { crate::iconfont::glyph::CARET_DOWN } else { crate::iconfont::glyph::CARET_RIGHT };
            crate::iconfont::draw(scene, text, arrow, glyph, leafy_core::config::IconWeight::Bold, theme.roles.on_surface_variant);
            if !row.on {
                quads.clear();
                let width = text.measure(&row.value, 1, 12.5 * scale);
                text.layout(&row.value, 1, 12.5 * scale, arrow.x - 10.0 * scale - width, mid + 4.4 * scale, theme.roles.on_surface_variant, quads);
                scene.push_text(quads, Some(clip));
            }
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


/// The value of a `Choice` row: its list opens from here.
pub fn choice_pill(value: &str, row: Rect, text: &TextEngine, scale: f32) -> Rect {
    let w = (text.measure(value, 1, 12.5 * scale) + (14.0 + 8.0 + 13.0 + 11.0) * scale).max(64.0 * scale);
    let h = (34.0 * scale).min(row.h - 6.0 * scale);
    Rect::new(row.right() - 16.0 * scale - w, row.y + (row.h - h) * 0.5, w, h)
}

fn mid_of(r: Rect) -> f32 {
    r.y + r.h * 0.5
}

/// "System icons" or the pack's name.
fn icon_pack_label(pack: &str) -> String {
    if pack == leafy_core::config::DEFAULT_ICON_PACK {
        return "Filled".into();
    }
    match pack.strip_prefix("custom:").or_else(|| pack.strip_prefix("theme:")) {
        Some(name) if !name.is_empty() => name.to_string(),
        _ => "System icons".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_cover_every_config_group() {
        let config = Config::default();
        let rows = rows(&config);
        // Every plain entry once; a list entry (devices, sound events, apps)
        // as many rows as it has items (with no system state: the events).
        let lists = ROWS.iter().filter(|(k, ..)| matches!(k, RowKind::AppVolume(LIST) | RowKind::OutputDevice(LIST) | RowKind::InputDevice(LIST) | RowKind::SoundEvent(LIST) | RowKind::NotifApp(LIST) | RowKind::ChangedApp(LIST) | RowKind::App(LIST) | RowKind::Addon(LIST) | RowKind::Sys(_, LIST))).count();
        assert_eq!(rows.len(), ROWS.len() - lists + leafy_core::addons::list().len() + leafy_core::appset::PREFS.len() + leafy_core::sounds::CATALOG.len());
        assert!(rows.iter().any(|r| r.kind == RowKind::Radius));
        assert!(rows.iter().any(|r| r.kind == RowKind::OutputRotation));
    }

    #[test]
    fn every_row_adjusts_and_stays_in_range() {
        let mut config = Config::default();
        for (kind, _, _, control) in ROWS {
            // System rows queue a command (tested in `sysstate`); list
            // entries become their items' rows.
            let list = matches!(kind, RowKind::SoundEvent(LIST) | RowKind::NotifApp(LIST) | RowKind::Addon(LIST));
            if matches!(control, Control::Info | Control::Action) || is_system(*kind) || list || *kind == RowKind::Emoji {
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
    fn five_quick_clicks_on_the_version_change_the_leaf() {
        let mut config = Config::default();
        assert!((0..4).all(|_| !adjust(&mut config, RowKind::Info, 1)));
        assert!(adjust(&mut config, RowKind::Info, 1));
        assert_eq!(config.theme.pride, "trans");
        assert!(visible_rows(&config, Section::About).iter().any(|r| r.kind == RowKind::PrideOff));
        assert!(adjust(&mut config, RowKind::PrideOff, 1));
        assert!(!visible_rows(&config, Section::About).iter().any(|r| r.kind == RowKind::PrideOff));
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
    fn every_option_has_its_place_in_one_group() {
        for (kind, label, section, _) in ROWS.iter().filter(|r| r.2 != Section::AppSettings) {
            assert!(Section::ALL.contains(section), "{label} is on a page that is gone");
            let n = GROUPS.iter().filter(|g| g.0 == *section).flat_map(|g| g.3).filter(|k| *k == kind).count();
            assert_eq!(n, 1, "{kind:?} {label}");
        }
        let c = Config::default();
        // Found by its name, a folded one is unfolded.
        let i = reveal(&c, Section::Appearance, "Refraction").unwrap();
        assert_eq!(visible_rows(&c, Section::Appearance)[i].kind, RowKind::Refraction);
        assert_eq!(Section::by_name("glass"), Some(Section::Appearance));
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
        // (The appearance page is long: only the window, which scrolls, has it.)
        let panel = SettingsPanel { section: Section::Tablet, ..Default::default() };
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
    fn on_a_tablet_settings_fill_the_app_area_without_window_controls() {
        let mut config = Config::default();
        config.theme.tablet_mode = true;
        let panel = SettingsPanel { section: Section::Tablet, ..Default::default() };
        let area = Rect::new(0.0, 32.0, 1280.0, 760.0);
        let layout = layout_for(area, &config, &panel, 1.0);
        assert_eq!(layout.panel, area);
        assert!(layout.close.is_empty());
        assert!(layout.rows.iter().all(|(_, r)| r.bottom() <= area.bottom() && r.y >= area.y));
        // The old dot corner is just chrome now.
        assert_eq!(hit(&layout, area.x + 20.0, area.y + 16.0), Hit::Chrome);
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

    /// Every section's rows must stay inside the panel on common laptop
    /// screens — there is no scrolling in the settings window, so a page that
    /// overflows would silently lose its last rows.
    #[test]
    fn system_lists_become_one_row_each() {
        let mut config = Config::default();
        config.sounds.off = vec!["volume".into()];
        config.theme.notif_blocked = vec!["Steam".into()];
        let sys = crate::sysstate::SysState {
            loaded: true,
            sinks: vec![
                crate::sysstate::Device { id: 51, name: "Speakers".into(), default: true },
                crate::sysstate::Device { id: 60, name: "HDMI".into(), default: false },
            ],
            notif_apps: vec!["discord".into(), "steam".into()],
            ..Default::default()
        };
        let outs = list_rows(&config, &sys, RowKind::OutputDevice(LIST), Section::Sound, Control::Action).unwrap();
        assert_eq!(outs.iter().map(|r| (r.kind, r.label.as_ref(), r.on)).collect::<Vec<_>>(), vec![
            (RowKind::OutputDevice(0), "Speakers", true),
            (RowKind::OutputDevice(1), "HDMI", false),
        ]);
        assert_eq!(outs[0].value, "Active");
        assert!(list_rows(&config, &sys, RowKind::InputDevice(LIST), Section::Sound, Control::Action).unwrap().is_empty());
        let events = list_rows(&config, &sys, RowKind::SoundEvent(LIST), Section::Sound, Control::Switch).unwrap();
        assert_eq!(events.len(), leafy_core::sounds::CATALOG.len());
        assert!(!events[0].on, "the volume tick was switched off");
        assert!(events[1].on);
        // Seen and blocked apps, each once whatever the case.
        let apps = list_rows(&config, &sys, RowKind::NotifApp(LIST), Section::Notifications, Control::Switch).unwrap();
        assert_eq!(apps.iter().map(|r| (r.label.as_ref(), r.on)).collect::<Vec<_>>(), vec![("discord", true), ("steam", false)]);
        // A plain entry is not a list.
        assert!(list_rows(&config, &sys, RowKind::Volume, Section::Sound, Control::Slider).is_none());
        // Switching an app off blocks it by name.
        let mut c = config.clone();
        assert!(!c.theme.notif_blocked.iter().any(|b| b == "discord"));
        assert_eq!(zone_name("America/Argentina/Buenos_Aires"), "Buenos Aires (America)");
        assert_eq!(zone_name("UTC"), "UTC");
        assert_eq!(zones()[0].0, "UTC");
        c.sounds.enabled = false;
        assert!(!c.sounds.plays("notify"));
    }

    #[test]
    fn every_choice_lists_its_values_and_takes_them() {
        for (kind, label, _, control) in ROWS.iter().filter(|r| r.3 == Control::Choice) {
            // The system's own: nothing to change in a config.
            if matches!(kind, RowKind::Timezone | RowKind::PowerProfile | RowKind::Emoji) {
                continue;
            }
            let mut config = Config::default();
            let all = choices(&config, *kind);
            assert_eq!(*control, Control::Choice);
            if value_of(&config, *kind).is_none() {
                continue;
            }
            assert_eq!(all.iter().filter(|c| c.on).count(), 1, "{label}: {all:?}");
            for c in &all {
                assert!(choose(&mut config, *kind, c), "{label}: {c:?}");
                let now = choices(&config, *kind);
                assert_eq!(now.iter().map(|c| &c.label).collect::<Vec<_>>(), all.iter().map(|c| &c.label).collect::<Vec<_>>(), "{label} keeps its order");
                assert!(now.iter().any(|n| n.on && n.label == c.label), "{label}: {c:?} was not taken");
            }
        }
    }

    #[test]
    fn every_section_and_the_sidebar_scroll_instead_of_shrinking() {
        // The settings window keeps rows and categories at one size on any
        // window; what does not fit scrolls, and scrolling reaches the end.
        let config = Config::default();
        let mut report = Vec::new();
        for (w, h, scale) in [(720.0, 480.0, 1.0), (1000.0, 720.0, 1.0), (1366.0, 768.0, 1.25), (1600.0, 900.0, 1.5)] {
            let area = Rect::new(0.0, 0.0, w, h);
            for section in Section::ALL {
                let mut panel = SettingsPanel { windowed: true, ..Default::default() };
                panel.section = section;
                let rest = layout_for(area, &config, &panel, scale);
                for (_, r) in &rest.rows {
                    if ![54.0, 72.0, 86.0, 54.0 * 0.6].iter().any(|h| (r.h - h * scale).abs() <= 0.5) {
                        report.push(format!("{section:?} @{w}x{h}: a row is {:.0} px", r.h));
                    }
                }
                for r in &rest.sidebar {
                    if (r.h - 46.0 * scale).abs() > 0.5 {
                        report.push(format!("sidebar @{w}x{h}: an item is {:.0} px", r.h));
                    }
                }
                // As far as the window scrolls (its content height).
                panel.anim.scroll = (rest.content_h - (area.bottom() - rest.content.y)).max(0.0);
                panel.anim.side_scroll = rest.side_max;
                let end = layout_for(area, &config, &panel, scale);
                if let Some((_, last)) = end.rows.last() {
                    if last.bottom() > area.bottom() + 0.5 {
                        report.push(format!("{section:?} @{w}x{h}: last row ends {:.0} > {h}", last.bottom()));
                    }
                }
                if let Some(last) = end.sidebar.last() {
                    if last.bottom() > end.side_area.bottom() + 0.5 {
                        report.push(format!("sidebar @{w}x{h}: last item ends {:.0} > {:.0}", last.bottom(), end.side_area.bottom()));
                    }
                }
            }
        }
        assert!(report.is_empty(), "settings do not scroll to the end:\n{}", report.join("\n"));
    }
}
