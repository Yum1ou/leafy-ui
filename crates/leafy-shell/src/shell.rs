//! The shell: layout, painting, input and control handling.
//!
//! One `Shell` owns every piece of desktop state. The compositor calls
//! `tick`, `layout` per output, `draw` per frame and forwards pointer events.
//! All painting goes into a reused `Scene`; all live data comes from the lazy
//! module registry.

use crate::bared;
use crate::apps::{self, AppIndex};
use crate::calendar::{self, CalendarPanel};
use crate::datetime::DateTime;
use crate::cc;
use crate::fonts;
use crate::iconcache::IconCache;
use crate::search::{self, SearchHit};
use crate::icons;
use crate::music;
use crate::power;
use crate::settings;
use crate::sources;
use crate::widgets::{self, Env};
use leafy_core::color::{Color, Mode, Variant};
use leafy_core::config::Config;
use leafy_core::glass::Glass;
use leafy_core::ipc::{Reply, Request};
use leafy_core::json::J;
use leafy_core::layout::{self, Align, BarSpec, Edge, Length, Rect, ResolvedBar, Role, Size, WidgetSpec};
use leafy_core::modules::Registry;
use leafy_core::spring::{tokens, Spring, SpringState};
use leafy_core::state::{Arrange, WindowId, WindowMode, Wm};
use leafy_core::theme::{Density, Theme};
use leafy_render::{Corners, Scene, TextEngine, TextQuad};
use std::time::{Duration, Instant};

/// What the compositor should do after a click or an IPC request. The shell
/// never executes anything itself; keeping side effects in the backend makes
/// the shell testable.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// Files dragged off the desktop, for the window under the pointer.
    DragFiles(Vec<std::path::PathBuf>),
    /// Files that came out of the Sandbox, to be let go where the mouse was.
    Dropped(Vec<std::path::PathBuf>),
    Spawn(String),
    Quit,
    Reload,
    Workspace(u8),
    ToggleLauncher,
    CloseLauncher,
    PowerMenu,
    /// Send xdg_toplevel.close to the focused client (Super+Q).
    CloseFocused,
    /// Ask one window to close (its title-bar button, a recents card). The
    /// compositor turns this into `xdg_toplevel.close` for client windows —
    /// the app decides, so unsaved work can still be kept — and closes
    /// windows that have no client itself.
    CloseWindow(leafy_core::state::WindowId),
    /// Pointer press consumed by a shell surface (window Decor bar). The
    /// compositor must not forward this press to the client underneath.
    Handled,
    /// Android back (edge swipe in tablet mode): the compositor presses
    /// XF86Back (`KEY_BACK`) in the focused app.
    Back,
    /// On-screen keyboard: text for the focused field (text-input).
    OskText(String),
    /// On-screen keyboard: a key event (evdev code) for the focused app.
    OskKey(u32),
    /// Text for the focused app, by the clipboard where it takes no other.
    Insert(String),
    /// Paste what the clipboard has just got.
    Paste,
    /// A notification left the list (`notify::CLOSED_*` reason); the daemon
    /// emits `NotificationClosed` so the app can drop its state.
    NotificationClosed { id: u32, reason: u32 },
    /// The user picked one of a notification's actions (`ActionInvoked`).
    NotificationAction { id: u32, key: String },
    /// Take a screenshot: the screen the pointer is on, or `region` (desktop
    /// coordinates), after `delay_ms` (a panel that was just closed is gone
    /// from the picture by then).
    Screenshot { region: Option<Rect>, delay_ms: u32 },
    /// The colour of the pixel at a point of the desktop, for the picker.
    PickColor { x: f32, y: f32 },
    /// The auto clicker and macros (`macro …` of the control socket).
    Macro(String),
    /// Stop the game of this window while the console screen is over it.
    Freeze(leafy_core::state::WindowId),
    /// Let every stopped game go on.
    Thaw,
}

/// What the auto clicker and macros are doing (the compositor's part writes
/// it, `macro status` reads it).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MacroState {
    pub clicking: bool,
    pub recording: bool,
    pub playing: bool,
    pub events: usize,
}

/// Result of a keystroke. `Unhandled` means the focused client should get it.
#[derive(Clone, Debug, PartialEq)]
pub enum Key {
    Unhandled,
    Handled,
    Run(Action),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HitAction {
    Launcher,
    Power,
    /// The bar's song: its popup.
    Media,
    /// The clipboard's history.
    Clips,
    /// The Clock app, from what counts on the bar.
    Clock,
    Recorder,
    /// The mini chat.
    Ai,
    /// An element of an addon.
    Addon(&'static str),
    ControlCenter,
    Calendar,
    Search,
    App(usize),
    Workspace(u8),
    ShowDesktop,
    Notification(usize),
    AltTab(leafy_core::state::WindowId),
    /// Open one start-menu category as a folder (card, title or mini grid).
    StartFolder(usize),
    /// Leave the open folder and return to the 2×2 category grid.
    StartBack,
    StartPage(usize),
    /// The tray chip: toggles the tray flyout.
    Tray,
    /// A tray icon (index into `tray.items`).
    TrayIcon(usize),
    /// A tray menu entry (dbusmenu id).
    TrayMenu(i32),
    /// Leave a tray submenu.
    TrayBack,
    /// A maximized or snapped window's button on the bar (Glitter's
    /// `ctlWindows`): 0 close, 1 maximize/restore, 2 minimize.
    WinCtl(leafy_core::state::WindowId, u8),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    pub id: String,
    pub rect: Rect,
    pub action: HitAction,
}

pub use crate::notify::Notification;

/// What of the lyrics a bar shows at `at`: the line and how far the voice is,
/// in steps of `1 / pace` s. It is drawn again when this changes.
fn lyric_mark(lyrics: &crate::lyrics::Lyrics, at: f64, pace: f64) -> (usize, u32) {
    let Some(i) = lyrics.active(at) else { return (0, 0) };
    let l = &lyrics.lines[i];
    // Quiet once the last word is over; words without times have the line's.
    let end = l.words.last().map_or(l.end, |w| w.end).max(l.start) - l.start + 0.6;
    (i + 1, ((at - l.start).min(if l.is_gap() { 0.6 } else { end }) * pace) as u32)
}

/// The bar's four strokes in steps too small to see.
fn strokes(l: &[f32; 8]) -> [u8; 4] {
    std::array::from_fn(|i| (l[i * 2].max(l[i * 2 + 1]) * 24.0).round() as u8)
}

/// Minimum time between frames drawn only for ambient motion (see
/// `Shell::is_ambient`): 30 ms ≈ 30 fps on the compositor's ~8 ms tick.
pub const AMBIENT_INTERVAL: Duration = Duration::from_millis(30);

pub use crate::osd::{Osd, OsdKind};

/// One title giving way to the next on the bar.
const SONG_SWAP: Duration = Duration::from_millis(260);

#[derive(Clone, Debug)]
pub struct BarView {
    pub monitor: String,
    pub spec: BarSpec,
    pub resolved: ResolvedBar,
    pub hidden: bool,
    /// Spring-driven hide progress, 0 = visible, 1 = fully off-screen.
    pub hide: SpringState,
    pub hide_offset: f32,
    /// Pointer is inside the bar (or at its reveal edge).
    pub hover: bool,
    /// When the pointer last left, for timeout autohide.
    pub left_at: Option<Instant>,
    /// Its modules appearing, stretching and going.
    pub fx: crate::barfx::BarFx,
}

impl BarView {
    pub fn drawn_rect(&self) -> Rect {
        let mut rect = self.resolved.rect;
        match self.spec.edge {
            Edge::Top => rect.y -= self.hide_offset,
            Edge::Bottom => rect.y += self.hide_offset,
            Edge::Left => rect.x -= self.hide_offset,
            Edge::Right => rect.x += self.hide_offset,
        }
        rect
    }
}

struct BarData {
    clock: String,
    date: String,
    workspaces: Vec<(u8, usize, bool)>,
    signs: Vec<Vec<char>>,
    battery: Option<f32>,
    charging: bool,
    online: bool,
    /// Wi-Fi bars 0..=4 while connected over Wi-Fi.
    signal: Option<u8>,
    volume: f32,
    media: Option<String>,
    artist: String,
    progress: f32,
    playing: bool,
    /// Maximized and snapped windows on the active workspace, left to
    /// right (at most two), with their app: their buttons go on the bar.
    ctl: Vec<(leafy_core::state::WindowId, Option<usize>, String)>,
}

#[derive(Clone, Debug)]
pub struct Launcher {
    pub open: bool,
    pub query: String,
    pub results: Vec<usize>,
    pub open_spring: SpringState,
    pub closed_at: Option<Instant>,
    /// When the launcher was opened — drives the Glitter `Rise` cascade
    /// (`Pause(min(index,8)*36)` + fade 240 easeDecel + scale 0.94→1 360
    /// OutBack) over the result rows.
    pub opened_at: Option<Instant>,
    /// The category card growing out of its tile, or shrinking back.
    pub folder_morph: Option<crate::morph::Morph>,
    /// The category whose card is shrinking back into its tile.
    pub folder_closing: Option<usize>,
    /// Open category folder (`AppCategory::ALL` index), `None` = 2×2 grid.
    pub folder: Option<usize>,
    /// Folder page (the category grid itself is always one screen).
    pub page: usize,
}

impl Default for Launcher {
    fn default() -> Self {
        Self {
            open: false,
            query: String::new(),
            results: Vec::new(),
            open_spring: SpringState::at(0.0),
            closed_at: None,
            opened_at: None,
            folder_morph: None,
            folder_closing: None,
            // Fullscreen iOS/Nothing-style category grid, never a search box.
            folder: None,
            page: 0,
        }
    }
}

struct FileSearchDone {
    generation: u64,
    query: String,
    hits: Vec<(bool, String)>,
}

/// `playerctl` has no `seek` command; `position N` jumps to N seconds from the
/// start of the track. Whole seconds: the decimal separator would otherwise
/// depend on the locale playerctl runs in, and a second is finer than a
/// pixel of the progress bar anyway.
pub fn seek_command(seconds: f64) -> String {
    format!("playerctl position {}", seconds.max(0.0).floor() as u64)
}

/// Opening the launcher or search re-reads the application directories in
/// the background when the index is older than this.
const APP_INDEX_MAX_AGE: Duration = Duration::from_secs(30);

/// The character a keysym types, if it types one. ASCII and Latin-1 keysyms
/// equal their code points; the compositor hands every other printable
/// character (ą, ł, ż…) over as a Unicode keysym, `0x0100_0000 + code point`.
pub fn keysym_char(keysym: u32) -> Option<char> {
    let c = match keysym {
        0x20..=0x7e | 0xa0..=0xff => char::from_u32(keysym)?,
        0x0100_00a0..=0x0110_ffff => char::from_u32(keysym - 0x0100_0000)?,
        _ => return None,
    };
    (!c.is_control()).then_some(c)
}

/// Three or more fingers on the touchpad, and how far they went.
#[derive(Clone, Copy, Debug, Default)]
struct Swipe {
    x: f32,
    y: f32,
    /// Sideways; `None` until they made up their mind.
    along: Option<bool>,
    speed: f32,
    at: Option<Instant>,
}

pub struct Shell {
    pub config: Config,
    pub theme: Theme,
    pub text: TextEngine,
    pub quads: Vec<TextQuad>,
    pub modules: Registry,
    pub apps: AppIndex,
    pub wm: Wm,
    pub bars: Vec<BarView>,
    /// The bars have to be laid out again; until then the old ones are drawn
    /// (taken away, they and the dock blinked at every change of a setting).
    pub relayout: bool,
    pub hits: Vec<Hit>,
    pub launcher: Launcher,
    /// Tablet mode's Start: the all-apps bottom sheet.
    pub drawer: crate::drawer::Drawer,
    /// The start menus other than the cards and the tablet's two drawers.
    pub start_menu: crate::startmenu::StartMenu,
    /// Tablet home screen: icons on the wallpaper.
    pub home: crate::home::Home,
    /// The window that had the focus when the desktop was clicked.
    desk_window: Option<WindowId>,
    /// Icons on the desktop.
    pub desk: crate::desk::Desk,
    pub deskw: crate::deskw::DeskWidgets,
    toys: crate::toys::Toys,
    /// The last move of the finger on the spinner.
    toy_at: Instant,
    /// It has not moved it yet.
    toy_tap: bool,
    /// Processor and memory for their widget, the counters before, when read.
    system: ((f32, f32), (u64, u64), Option<Instant>),
    /// Every media player, and the one asked for (the watcher takes it).
    pub players: Vec<leafy_core::media::Media>,
    pub choose_player: Option<String>,
    /// What is being dragged between windows, shown by the pointer.
    pub drag_label: Option<String>,
    /// Counts icons that finished loading (the desktop's picture has them).
    pub icons_rev: u64,
    /// The taskbar is up because home shows (it goes when an app does).
    home_dock: bool,
    /// Accelerometer: auto-rotate and the rotate suggestion.
    pub split: crate::split::Split,
    pub bubbles: crate::bubble::Bubbles,
    split_moving: bool,
    bubbles_moving: bool,
    pub autorotate: crate::display::AutoRotate,
    /// The compositor turned the screen off: the last frame is black.
    pub screen_off: bool,
    /// The screen should go off now (a double tap); the compositor does it.
    pub sleep_asked: bool,
    /// Sleep for real once nothing plays any more.
    pub sleep_after: bool,
    /// The mini chat's window, and when it was asked for.
    ai_mini: Option<WindowId>,
    ai_asked: Option<Instant>,
    home_tap: Option<Instant>,
    /// kitty's colours and translucency follow the theme (Glitter ThemeSync).
    pub themesync: crate::themesync::ThemeSync,
    /// The sound effects of `[fx]`.
    fx: leafy_core::fx::Engine,
    /// On-screen keyboard (shown for touch, pen and pad on a text field).
    pub osk: crate::osk::Osk,
    /// Windows tablet mode maximized (restored when it ends).
    pub tablet_maxed: Vec<WindowId>,
    /// Tablet recents: cards, scrolling, dismissing (`recents.rs`).
    pub recents: crate::recents::Recents,
    /// Window pictures the compositor draws over the recents cards.
    pub recent_thumbs: Vec<crate::recents::Thumb>,
    recents_moving: bool,
    pub settings: settings::SettingsPanel,
    pub music: music::MusicPanel,
    /// The small cover beside the clock.
    song_art: crate::songart::SongArt,
    pub wall_motion: crate::walls::WallMotion,
    wall_moving: bool,
    /// Told by the backend: a new wallpaper is being read.
    pub wall_pending: bool,
    pub cc: cc::ControlCenter,
    pub bared: bared::BarEditor,
    pub calendar: CalendarPanel,
    pub search_panel: search::SearchPanel,
    /// Clipboard and emoji (Super+V, Super+.).
    pub clip_panel: crate::clipboard::ClipPanel,
    /// Where on a bar each popup was last opened from.
    bar_taps: [Option<(f32, f32)>; crate::pop::Pop::COUNT],
    /// Background file search: debounced, off the render thread.
    file_rx: Option<std::sync::mpsc::Receiver<FileSearchDone>>,
    file_due: Option<Instant>,
    file_generation: u64,
    file_busy: bool,
    /// The answer on screen waits for the exchange rates.
    rates_wait: bool,
    /// The search's handle is pulled out of its edge.
    search_out: bool,
    search_slide: SpringState,
    pub power: power::PowerPanel,
    /// The gamepad's screen (`console.rs`).
    pub console: crate::console::Console,
    /// Games of other launchers and emulators (`library.rs`).
    pub library: crate::library::Library,
    media_press: crate::mediapop::Press,
    pub media_pop: crate::mediapop::MediaPop,
    /// Right click on an app's icon (dock, Start).
    pub icon_menu: Option<crate::drawer::Menu>,
    /// Tray flyout (running apps) under the tray chip.
    pub tray_open: bool,
    pub tray_rect: Rect,
    /// StatusNotifierItems and their menus (`tray.rs`).
    pub tray: crate::tray::Tray,
    /// The button of the press being handled (evdev code: 0x110 left,
    /// 0x111 right, 0x112 middle). The compositor sets it before `click`.
    pub pointer_btn: u32,
    pub files: leafy_apps::FilesPanel,
    pub notes: leafy_apps::NotesPanel,
    pub tasks: leafy_apps::TasksPanel,
    pub gallery: leafy_apps::GalleryPanel,
    pub calc: leafy_apps::CalcPanel,
    pub game: leafy_apps::GamePanel,
    pub lock: crate::lock::LockPanel,
    login_seen: (Option<Instant>, String),
    /// The administrator's password dialog.
    pub auth: crate::auth::AuthPanel,
    pub alt_tab: crate::alttab::AltTab,
    /// Screenshot picker, flash and preview (`shot.rs`).
    pub shot: crate::shot::ShotUi,
    pub macro_state: MacroState,
    /// Glitter103 Decor (window frames/title bars). Owns its press/drag
    /// state; `Shell` forwards pointer edges to it in `click`/
    /// `pointer_move`/`pointer_button` and paints it in `draw_on`.
    pub decor: crate::decor::Decor,
    /// Glitter103 Tablet gestures/recents (active only when theme.tablet_mode).
    pub tablet: crate::tablet::Tablet,
    alt_down: bool,
    /// Super held down; released without another key toggles the launcher.
    meta_down: bool,
    /// No key, pointer or finger for a minute (set by the compositor).
    pub unattended: bool,
    /// Battery saver: switched off by hand (not on by itself before the next
    /// charge), whether the battery drained last time, the processor's and
    /// the screen's part as they stand, and the brightness before and set.
    saver_refused: bool,
    saver_drained: Option<bool>,
    saver_now: (bool, u32),
    saver_bright: Option<(f32, f32)>,
    /// Fingers moving together over the touchpad.
    swipe: Option<Swipe>,
    /// A Super shortcut fired after the Super press; suppress the launcher.
    meta_chord: bool,
    /// Control held down; Files uses it for clipboard shortcuts.
    ctrl_down: bool,
    shift_held: bool,
    alttab_last_release: Option<Instant>,
    /// Latest MPRIS state, refreshed by the compositor.
    pub media: leafy_core::media::Media,
    pub notifications: Vec<Notification>,
    /// Heads-up card of the newest notification (Glitter `UI.toast`).
    pub toast: Option<crate::notify::Toast>,
    /// The pointer is in the hot corner (it acts once on the way in).
    /// The corner the pointer is in (upper left first).
    in_corner: Option<usize>,
    /// Caps Lock is on (the compositor says so).
    pub caps: bool,
    /// Copied texts, newest first; never written to disk.
    pub clips: Vec<String>,
    /// The recorder: 0 off, 1 paused, 2 on.
    pub rec: u8,
    /// Timers, pomodoro, stopwatch and alarms; when the file was written,
    /// when it was looked at, and the minute alarms were asked about.
    clock: leafy_core::clock::Clock,
    clock_seen: (Option<std::time::SystemTime>, Option<Instant>, Option<u32>),
    timer: Option<leafy_core::clock::Shown>,
    /// The notification that rings, since when, and the last ring.
    ringing: Option<(u32, Instant, Instant)>,
    /// The battery level already warned about.
    warned: Option<u32>,
    automation: crate::auto::Auto,
    btn_held: bool,
    /// Windows `show_desktop` put away.
    put_away: Vec<WindowId>,
    next_internal_id: u32,
    /// A real session asks GitHub for a newer LeafyUI: when next (ms), and
    /// the answer on its way.
    pub update_at: Option<i64>,
    update_rx: Option<std::sync::mpsc::Receiver<leafy_core::update::Version>>,
    /// Apps that sent a notification this session, for the per-app switches.
    pub notif_apps: Vec<String>,
    /// The signs of the workspaces' apps and what they were made from.
    signs: (u64, Vec<Vec<char>>),
    chord_alt: bool,
    base_key: Option<u32>,
    raw_until: Option<Instant>,
    /// When each system sound last played (`sfx` spacing).
    sfx_last: Vec<(&'static str, Instant)>,
    /// Mains power as last seen, for the charger sounds.
    on_battery_was: Option<bool>,
    /// Monotonic and boot clock at the last check (resume detection).
    wake_check: Option<(Instant, Duration)>,
    pub osd: Option<Osd>,
    /// A held volume or brightness key goes on by itself from then.
    media_hold: Option<(u32, Instant)>,
    /// What the mute key just did, until the system says it too.
    mute_hint: Option<(bool, Instant)>,
    /// Actions produced by pointer release (drag-scrub seek); drained by tick callers.
    pub pending_actions: Vec<Action>,
    /// Cached local time, refreshed at most once per second.
    pub dt: DateTime,
    pub fonts: fonts::Loaded,
    pub pointer: Option<(f32, f32)>,
    /// Last output rect passed to `draw`, used by overlay hit testing.
    pub screen: Rect,
    /// Monitor whose work area windows are placed in (the first one laid
    /// out that has bars), with that work area and its full screen rect.
    primary_monitor: String,
    /// The screen the pointer was last on while no panel was open: panels,
    /// the launcher and the overview open there (multi-monitor).
    focus_monitor: String,
    /// Every screen's work area (minus its bars) and whole rect, so a window
    /// maximises or goes full screen on the screen it is on.
    works: Vec<(String, Rect, Rect)>,
    work: Rect,
    work_screen: Rect,
    /// Resolved solar-clock light/dark decision for `mode = auto`.
    pub auto_light: bool,
    /// Glitter `Seg` feedback state: which widget id is under the pointer and
    /// whether the button is down. `press` springs 0→1 (Qt 6/0.3) for the
    /// scale 1-0.045/1-0.08 squash; tint is instant (hover 0.07 / press 0.18).
    pub seg_hover: Option<String>,
    pub seg_pressed: Option<String>,
    /// Spring state behind the hover/press feedback of each segment.
    seg_fx: crate::segfx::SegFxMap,
    /// Interactive segments from the last paint (id, rect). Hover and press
    /// are decided by geometry against this list, so a segment reacts
    /// wherever it is touched — hit ids alone missed the workspace dots and
    /// two thirds of the status pill.
    seg_rects: Vec<(String, Rect)>,
    /// Per-output hit/segment lists: with several monitors each `draw_on`
    /// used to wipe the others', leaving only the last painted screen
    /// clickable.
    hit_stash: std::collections::HashMap<String, (Vec<Hit>, Vec<(String, Rect)>)>,
    /// How "active" each workspace pill is, 0..1, sprung so the indicator
    /// glides between workspaces instead of jumping.
    ws_fx: Vec<SpringState>,
    /// Decoded PNG icons by theme name/path, bounded and cleared with apps.
    pub icon_cache: IconCache,
    /// Dock tiles (app indices), recomputed only when pins, running apps or
    /// the app index change.
    dock_cache: Option<DockCache>,
    /// Spring scale of every dock tile (hover grows, press squashes).
    dock_fx: crate::segfx::TileFxMap,
    /// Dock tile under the pointer / held down (hit id, e.g. `app:3`).
    dock_hover: Option<String>,
    dock_pressed: Option<String>,
    /// The dock icon being held or moved.
    dock_drag: crate::dockdrag::DockDrag,
    /// The tiles the dock was measured with at the last layout.
    dock_laid_out: Vec<usize>,
    /// How many windows had buttons on the bar at the last layout.
    ctl_laid_out: usize,
    /// The song and the clock's dot the bars were measured with.
    /// Where the song's strokes stood in the last frame.
    strokes_shown: std::cell::Cell<[u8; 4]>,
    /// What of the lyrics was last drawn on a bar ([`lyric_mark`]).
    lyric_shown: std::cell::Cell<(usize, u32)>,
    song_laid_out: (String, usize, bool, bool, bool, Option<usize>, bool),
    /// The title shown before this one (also of a song that just ended) and
    /// since when it is not any more.
    song_was: Option<(String, String, Instant)>,
    song_title: (String, String),
    /// Every output laid out so far, so the bars can be laid out again on
    /// their own (the dock grows when an app that is not pinned opens).
    screens: Vec<(String, Rect)>,
    /// Wheel/touchpad accumulator and media-skip cooldown.
    scroll_state: crate::scroll::ScrollState,
    /// Volume just set by scrolling the bar: shown (icon, OSD) at once while
    /// the audio poll — which runs about once a second — catches up.
    volume_hint: Option<(f32, Instant)>,
    started: Instant,
    /// Eased battery level for the animated fill (`None` before the first poll).
    battery_shown: Option<f32>,
    last_clock_tick: Instant,
    subscribed: Vec<&'static str>,
}

/// Resolve the theme for the current light/dark decision. `auto_light` is the
/// solar-clock answer used only when the config says `mode = auto`.
/// Light by the clock, as `mode = auto` picks it.
pub fn auto_light_now() -> bool {
    (7..19).contains(&DateTime::now().hour)
}

/// The theme the shell uses for `config` (LeafyUI's own app windows take
/// theirs from here so they always match).
pub fn theme_for(config: &Config, auto_light: bool) -> Theme {
    let mode = match config.theme.mode {
        leafy_core::config::ModeSetting::Light => Mode::Light,
        leafy_core::config::ModeSetting::Dark => Mode::Dark,
        leafy_core::config::ModeSetting::Auto => {
            if auto_light {
                Mode::Light
            } else {
                Mode::Dark
            }
        }
    };
    // A named theme decides everything, light or dark included.
    let named = leafy_core::palettes::current(&config.theme, auto_light);
    let mode = named.as_ref().map_or(mode, leafy_core::palettes::mode);
    let seed = named.as_ref().map_or_else(|| crate::accent::seed(config), |p| p.accent(config.theme.palette_accent));
    let mut theme = Theme::with_tweaks(seed, mode, config.theme.variant(), config.theme.tweaks());
    if let Some(p) = named {
        theme.roles = p.roles(config.theme.palette_accent, config.theme.amoled);
    }
    theme.density = Density::new(config.theme.ui_scale);
    theme.glass_alpha = config.glass.opacity;
    theme.fx = leafy_core::glass::GlassFx {
        blur_radius: config.glass.blur_radius,
        passes: config.glass.blur_passes,
        refraction: config.glass.refraction,
        dispersion: config.glass.dispersion,
        thickness: config.glass.thickness,
        opacity_mul: (config.glass.opacity / 0.55).clamp(0.4, 1.8),
        border: config.glass.border,
        squircle: 2.0 + config.theme.smoothing.clamp(0.0, 1.0) * 3.0,
        noise: config.glass.noise,
        brightness: config.glass.brightness,
        contrast: config.glass.contrast,
        saturation: config.glass.saturation,
    };
    if config.ultra.is_some() {
        // Flat: cards have no glass or rim to stand out by, only their tone.
        theme.roles.container_low = theme.roles.container_high;
        theme.roles.container_high = theme.roles.container_highest;
    }
    theme.float_gap = config.theme.float_gap;
    theme.sharp = config.theme.sharp;
    theme.frame_shadow = config.decor.frame_shadow;
    theme
}

fn scale_edges(e: leafy_core::layout::Edges, scale: f32) -> leafy_core::layout::Edges {
    leafy_core::layout::Edges::new(
        e.top * scale,
        e.right * scale,
        e.bottom * scale,
        e.left * scale,
    )
}

/// Bars are authored in logical pixels; the compositor works in physical ones.
/// The glass behind the tablet's status bar and gesture handle over an app:
/// the window's own material (blur and tint) without the panel's lens
/// effects, whose refraction and rim showed as smears along the edges.
/// (Without the compositor's window glass: the panel glass and the app's
/// fill over it, the closest the shell gets on its own.)
fn paint_system_bar_bg(scene: &mut Scene, theme: &Theme, rect: Rect, fill: f32) {
    // The compositor draws it itself (`system_bar_panes`), with the windows'
    // glass: exactly the app's background.
    if theme.window_backdrops {
        return;
    }
    let mut g = theme.panel_glass(theme.roles.container, 0.96);
    g.fade *= fill;
    g.refraction = 0.0;
    g.dispersion = 0.0;
    g.thickness = 0.0;
    g.border = 0.0;
    g.edge_softness = 0.0;
    scene.push_glass(rect, 0.0, g);
    scene.push_solid(rect, 0.0, theme.roles.container.with_alpha(theme.glass_coverage() * fill));
}

/// How far a bar slides to be gone from the screen.
fn hide_travel(spec: &BarSpec) -> f32 {
    let m = spec.margin;
    spec.thickness + if spec.edge.is_vertical() { m.left + m.right } else { m.top + m.bottom }
}

/// Side of a dock's app tiles on a bar: Glitter's 46 px, less on a thinner
/// taskbar.
fn dock_tile(spec: &BarSpec, scale: f32) -> f32 {
    let p = spec.padding;
    let size = spec.widgets().find(|w| w.kind == "dock").and_then(|w| w.get("tile")).and_then(|t| t.parse::<f32>().ok()).unwrap_or(46.0);
    let room = spec.thickness - if spec.edge.is_vertical() { p.left + p.right } else { p.top + p.bottom };
    (size * scale).min(room).max(16.0 * scale).round()
}

/// Between a dock's tiles.
fn dock_space(spec: &BarSpec, tile: f32, scale: f32) -> f32 {
    let own = spec.widgets().find(|w| w.kind == "dock").and_then(|w| w.get("space")).and_then(|t| t.parse::<f32>().ok());
    own.map_or(tile * 8.0 / 46.0, |s| s.clamp(0.0, 40.0) * scale).round()
}

/// How long each of a dock's tiles is: a name beside the icon (`labels`)
/// needs room. Bars down a side have none.
fn dock_lens(spec: &BarSpec, apps: &AppIndex, indices: &[usize], running: &[String], tile: f32, scale: f32) -> Vec<f32> {
    let labels = spec.widgets().find(|w| w.kind == "dock").and_then(|w| w.get("labels")).unwrap_or("");
    let named = |i: usize| match labels {
        _ if spec.edge.is_vertical() => false,
        "all" => true,
        "open" => apps.entries.get(i).is_some_and(|e| running.iter().any(|r| entry_matches(e, r))),
        _ => false,
    };
    indices.iter().map(|i| if named(*i) { tile + (116.0 * scale).round() } else { tile }).collect()
}

/// The dock draws the start leaf unless its bar has one of its own.
fn dock_has_leaf(spec: &BarSpec) -> bool {
    !spec.widgets().any(|w| w.kind == "launcher" && w.visible)
}

/// The bars on screen `monitor` as the bar editor takes hold of them.
fn live_bars(bars: &[BarView], config: &Config, monitor: &str) -> Vec<bared::Live> {
    let own = |b: &&BarView| monitor.is_empty() || b.monitor == monitor;
    bars.iter()
        .filter(own)
        .filter_map(|b| {
            let bar = config.bars.iter().position(|c| c.id == b.spec.id)?;
            let spec = &config.bars[bar];
            let items = b
                .resolved
                .placements
                .iter()
                .filter(|p| p.rect.w > 1.0 && p.rect.h > 1.0)
                .filter_map(|p| Some((p.align, spec.zone(p.align).widgets.iter().position(|w| w.id == p.id)?, p.kind.clone(), p.rect)))
                .collect();
            Some(bared::Live { bar, edge: b.spec.edge, rect: b.resolved.rect, items })
        })
        .collect()
}

fn scaled_spec(spec: &BarSpec, scale: f32) -> BarSpec {
    let mut s = spec.clone();
    s.thickness = (s.thickness * scale).round().max(8.0);
    s.gap = (s.gap * scale).round();
    s.offset = (s.offset * scale).round();
    s.margin = scale_edges(s.margin, scale);
    s.padding = scale_edges(s.padding, scale);
    s.radius = s.radius.map(|r| r * scale);
    for zone in [&mut s.start, &mut s.center, &mut s.end] {
        for w in &mut zone.widgets {
            if let Some(icon) = w.icon_size.as_mut() {
                *icon *= scale;
            }
            if let Size::Fixed(v) = &mut w.size {
                *v *= scale;
            }
        }
    }
    s
}

/// How app icons look with these settings.
pub fn app_icon_look(t: &leafy_core::config::ThemeConfig, theme: &Theme) -> crate::iconcache::Look {
    let rgb = |c: Color| [c.r, c.g, c.b];
    let r = &theme.roles;
    crate::iconcache::Look { pack: t.icon_pack.clone(), tint: t.icon_tint, accent: rgb(icon_color(theme)), base: rgb(r.surface), text: rgb(r.on_surface) }
}

/// The popup an element of a bar opens.
fn pop_of(action: &HitAction) -> Option<crate::pop::Pop> {
    use crate::pop::Pop;
    Some(match action {
        HitAction::Launcher => Pop::Start,
        HitAction::Clips => Pop::Clips,
        HitAction::Media => Pop::Media,
        HitAction::Power => Pop::Power,
        HitAction::ControlCenter => Pop::ControlCenter,
        HitAction::Calendar => Pop::Calendar,
        HitAction::Search => Pop::Search,
        HitAction::Tray => Pop::Tray,
        _ => return None,
    })
}

impl Shell {
    pub fn new(config: Config) -> Self {
        let mut config = config;
        config.apply_widget_props();
        let saver = config.saver.clone();
        leafy_core::i18n::set(leafy_core::i18n::resolve(&config.theme.language));
        crate::iconfont::set_style(config.theme.icon_style);
        crate::iconfont::set_saver(config.saver.on);
        crate::iconfont::set_filled(config.theme.icon_weight);
        crate::icons::set_pride(&config.theme.pride);
        // Corner smoothing is continuous: 0 = rounded rectangle, 1 = squircle.
        config.glass.squircle = 2.0 + config.theme.smoothing.clamp(0.0, 1.0) * 3.0;
        let dt = DateTime::now();
        let auto_light = (7..19).contains(&dt.hour);
        let theme = theme_for(&config, auto_light);
        let mut text = TextEngine::new(1024);
        let fonts = fonts::load_defaults(&mut text);
        crate::iconfont::load(&mut text);
        crate::addons::refresh(&config, true);
        let mut modules = Registry::new(16 * 1024 * 1024);
        for module in &config.modules {
            if module.enabled {
                sources::register(&mut modules, module, &module.kind);
            }
        }
        let mut wm = Wm::new(config.workspaces);
        wm.animations = config.theme.animations;
        let decor_cfg = config.decor.clone();
        let mut shell = Self {
            config,
            theme,
            text,
            quads: Vec::new(),
            modules,
            apps: AppIndex::new(apps::default_dirs()).with_builtins(),
            wm,
            bars: Vec::new(),
            relayout: false,
            hits: Vec::new(),
            launcher: Launcher::default(),
            drawer: crate::drawer::Drawer::default(),
            start_menu: Default::default(),
            home: crate::home::Home::default(),
            desk_window: None,
            desk: Default::default(),
            deskw: crate::deskw::DeskWidgets::load(),
            toys: Default::default(),
            toy_at: Instant::now(),
            toy_tap: false,
            system: Default::default(),
            icons_rev: 0,
            drag_label: None,
            players: Vec::new(),
            choose_player: None,
            home_dock: false,
            split: Default::default(),
            bubbles: Default::default(),
            split_moving: false,
            bubbles_moving: false,
            autorotate: crate::display::AutoRotate::default(),
            screen_off: false,
            sleep_asked: false,
            sleep_after: false,
            ai_mini: None,
            ai_asked: None,
            home_tap: None,
            themesync: Default::default(),
            fx: Default::default(),
            osk: Default::default(),
            tablet_maxed: Vec::new(),
            recents: Default::default(),
            recent_thumbs: Vec::new(),
            recents_moving: false,
            settings: settings::SettingsPanel::default(),
            music: music::MusicPanel::default(),
            song_art: Default::default(),
            wall_motion: Default::default(),
            wall_moving: false,
            wall_pending: false,
            media: leafy_core::media::Media::default(),
            notifications: Vec::new(),
            toast: None,
            in_corner: None,
            caps: false,
            clips: Vec::new(),
            rec: 0,
            clock: Default::default(),
            clock_seen: (None, None, None),
            timer: None,
            ringing: None,
            warned: None,
            automation: Default::default(),
            btn_held: false,
            put_away: Vec::new(),
            next_internal_id: crate::notify::INTERNAL_ID_BASE,
            // (`LEAFY_UPDATE_SOON=1`: try it out in a window.)
            update_at: std::env::var_os("LEAFY_UPDATE_SOON").map(|_| 0),
            update_rx: None,
            notif_apps: crate::sysstate::load_notification_apps(),
            signs: Default::default(),
            chord_alt: false,
            base_key: None,
            raw_until: None,
            sfx_last: Vec::new(),
            on_battery_was: None,
            wake_check: None,
            osd: None,
            media_hold: None,
            mute_hint: None,
            pending_actions: Vec::new(),
            dt,
            fonts,
            pointer: None,
            screen: Rect::new(0.0, 0.0, 1920.0, 1080.0),
            primary_monitor: String::new(),
            focus_monitor: String::new(),
            works: Vec::new(),
            work: Rect::default(),
            work_screen: Rect::default(),
            auto_light,
            seg_hover: None,
            seg_pressed: None,
            seg_fx: crate::segfx::SegFxMap::default(),
            seg_rects: Vec::new(),
            hit_stash: std::collections::HashMap::new(),
            ws_fx: Vec::new(),
            icon_cache: IconCache::default(),
            dock_cache: None,
            dock_fx: crate::segfx::TileFxMap::default(),
            dock_hover: None,
            dock_pressed: None,
            dock_drag: Default::default(),
            dock_laid_out: Vec::new(),
            ctl_laid_out: 0,
            strokes_shown: Default::default(),
            lyric_shown: Default::default(),
            song_laid_out: Default::default(),
            song_was: None,
            song_title: Default::default(),
            screens: Vec::new(),
            scroll_state: crate::scroll::ScrollState::default(),
            volume_hint: None,
            cc: cc::ControlCenter::load(),
            bared: bared::BarEditor::default(),
            calendar: CalendarPanel::default(),
            search_panel: search::SearchPanel::default(),
            clip_panel: Default::default(),
            bar_taps: [None; crate::pop::Pop::COUNT],
            file_rx: None,
            file_due: None,
            file_generation: 0,
            file_busy: false,
            rates_wait: false,
            search_out: false,
            search_slide: SpringState::at(0.0),
            power: power::PowerPanel::default(),
            console: Default::default(),
            library: Default::default(),
            media_press: Default::default(),
            media_pop: Default::default(),
            icon_menu: None,
            tray_open: false,
            tray_rect: Rect::default(),
            tray: crate::tray::Tray::default(),
            pointer_btn: 0x110,
            files: leafy_apps::FilesPanel::default(),
            notes: leafy_apps::NotesPanel::default(),
            tasks: leafy_apps::TasksPanel::default(),
            gallery: leafy_apps::GalleryPanel::default(),
            calc: leafy_apps::CalcPanel::default(),
            game: leafy_apps::GamePanel::default(),
            lock: crate::lock::LockPanel::default(),
            login_seen: (None, String::new()),
            auth: crate::auth::AuthPanel::default(),
            alt_tab: crate::alttab::AltTab::default(),
            shot: crate::shot::ShotUi::default(),
            macro_state: MacroState::default(),
            decor: crate::decor::Decor::new(decor_cfg),
            tablet: crate::tablet::Tablet::default(),
            meta_down: false,
            unattended: false,
            saver_refused: false,
            saver_drained: None,
            saver_now: (saver.on && saver.cpu, if saver.on { saver.dim } else { 0 }),
            saver_bright: None,
            swipe: None,
            ctrl_down: false,
            shift_held: false,
            meta_chord: false,
            alt_down: false,
            alttab_last_release: None,
            started: Instant::now(),
            battery_shown: None,
            last_clock_tick: Instant::now() - Duration::from_secs(2),
            subscribed: Vec::new(),
        };
        // Scan the .desktop files while the desktop comes up, not at the
        // moment the start menu first animates.
        shell.apps.warm();
        shell
    }

    pub fn reload(&mut self) {
        self.config.apply_widget_props();
        // Everything `settings_changed` derives, so an edit saved by the
        // settings window lands exactly like one made in the shell.
        self.config.glass.squircle = 2.0 + self.config.theme.smoothing.clamp(0.0, 1.0) * 3.0;
        self.wm.set_mode(self.config.window_mode);
        self.wm.set_count(self.config.workspaces);
        self.wm.animations = self.config.theme.animations;
        self.theme = theme_for(&self.config, self.auto_light);
        self.decor.sync_cfg(self.config.decor.clone());
        self.theme.frame_shadow = self.config.decor.frame_shadow;
        // Re-register with fresh intervals/enabled flags. Live instances are
        // preserved by the registry, so widgets do not flicker.
        for module in &self.config.modules {
            if module.enabled {
                sources::register(&mut self.modules, module, &module.kind);
            }
        }
        let fresh = crate::addons::refresh(&self.config, true);
        self.cc.add_tiles(fresh);
        // Layout is rebuilt for every monitor on the next frame.
        self.relayout = true;
    }

    pub fn set_theme_seed(&mut self, seed: Color) {
        self.config.theme.seed = seed;
        self.config.theme.dynamic = false;
        self.config.theme.palette.clear();
        self.theme = theme_for(&self.config, self.auto_light);
    }

    /// Volume as the audio module last reported it, 0..1.
    fn audio_volume(&self) -> f32 {
        self.modules
            .snapshot(sources::AUDIO)
            .and_then(|s| s.get("volume"))
            .and_then(|v| v.parse::<f32>().ok())
            .map(|v| v / 100.0)
            .unwrap_or(0.0)
    }

    fn audio_muted(&self) -> bool {
        self.modules
            .snapshot(sources::AUDIO)
            .is_some_and(|s| s.get("muted") == Some("1"))
    }

    /// Volume to display: what a scroll just set while it is still fresh,
    /// otherwise the polled value.
    fn shown_volume(&self) -> f32 {
        match self.volume_hint {
            Some((v, until)) if Instant::now() < until => v,
            _ => self.audio_volume(),
        }
    }

    fn bar_data(&self) -> BarData {
        let (battery, charging) = self
            .modules
            .snapshot(sources::BATTERY)
            .map(|s| {
                (
                    s.get("capacity")
                        .and_then(|c| c.parse::<f32>().ok())
                        .map(|c| c / 100.0),
                    s.get("status")
                        .map_or(false, |st| st == "Charging" || st == "Full"),
                )
            })
            .unwrap_or((None, false));
        let online = self
            .modules
            .snapshot(sources::NETWORK)
            .map_or(false, |s| s.get("online") == Some("1"));
        let signal = self
            .modules
            .snapshot(sources::NETWORK)
            .and_then(|s| s.get("signal").and_then(|v| v.parse::<u8>().ok()));
        let volume = self.shown_volume();
        let clock_format = self
            .config
            .bars
            .iter()
            .flat_map(|b| b.widgets())
            .find(|w| w.kind == "clock")
            .and_then(|w| w.get("format"))
            .unwrap_or("%H:%M");
        let date_format = self
            .config
            .bars
            .iter()
            .flat_map(|b| b.widgets())
            .find(|w| w.kind == "clock")
            .and_then(|w| w.get("date"))
            .unwrap_or("%a, %d %b");
        BarData {
            clock: self.dt.format(clock_format),
            date: self.dt.format(date_format),
            workspaces: self.wm.workspace_occupancy().collect(),
            signs: self.signs.1.clone(),
            battery: self.battery_shown.or(battery),
            charging,
            online,
            signal,
            volume,
            media: if self.media.is_empty() {
                None
            } else {
                Some(if self.media.title.is_empty() { self.media.summary() } else { self.media.title.clone() })
            },
            artist: self.media.artist.clone(),
            progress: self.media.progress,
            playing: self.media.playing,
            ctl: self.ctl_windows(),
        }
    }

    /// What each workspace is for: a sign for every kind of app open there
    /// (three at most). Empty while no bar shows them.
    fn sync_signs(&mut self) {
        use std::hash::{Hash, Hasher};
        let mut key = std::collections::hash_map::DefaultHasher::new();
        let shown = self.config.bars.iter().flat_map(|b| b.widgets()).any(|w| w.kind == "workspaces" && w.get("style") == Some("icons"));
        if shown {
            (self.apps.entries.len(), self.wm.workspace_count()).hash(&mut key);
            for w in self.wm.windows() {
                (w.workspace, w.closing, &w.app_id).hash(&mut key);
            }
        }
        let key = key.finish();
        if key == self.signs.0 {
            return;
        }
        self.signs = (key, if shown { self.workspace_signs() } else { Vec::new() });
        self.relayout_all();
    }

    fn workspace_signs(&self) -> Vec<Vec<char>> {
        let mut out = vec![Vec::new(); self.wm.workspace_count() as usize];
        for w in self.wm.windows().iter().filter(|w| !w.closing && !w.transient) {
            let sign = match self.apps.entries.iter().find(|e| entry_matches(e, &w.app_id)) {
                Some(e) => crate::startmenu::category_icon(crate::startmenu::group_of(e)),
                None => crate::iconfont::glyph::SQUARES,
            };
            if let Some(list) = out.get_mut((w.workspace as usize).wrapping_sub(1)).filter(|l: &&mut Vec<char>| l.len() < 3 && !l.contains(&sign)) {
                list.push(sign);
            }
        }
        out
    }

    /// Windows whose title bar is gone (maximized) or tucked away
    /// (snapped): their close / restore / minimize buttons go on the bar.
    fn ctl_windows(&self) -> Vec<(leafy_core::state::WindowId, Option<usize>, String)> {
        if self.config.theme.tablet_mode {
            return Vec::new();
        }
        let active = self.wm.active_workspace();
        let work = self.work_area();
        let mut out: Vec<(f32, leafy_core::state::WindowId, Option<usize>, String)> = self
            .wm
            .windows()
            .iter()
            .filter(|w| w.workspace == active && !w.minimized && !w.closing && !w.transient && !w.fullscreen && !w.rect.is_empty())
            .filter(|w| w.maximized || crate::decor::is_maxed(w, work) || (self.config.decor.autohide && self.decor.snapped.contains(&w.id)))
            .map(|w| {
                let app = self.apps.entries.iter().position(|e| entry_matches(e, &w.app_id));
                (w.rect.x, w.id, app, w.app_id.clone())
            })
            .collect();
        out.sort_by(|a, b| a.0.total_cmp(&b.0));
        out.into_iter().take(2).map(|(_, id, app, app_id)| (id, app, app_id)).collect()
    }

    fn measure_widgets(&mut self, spec: &BarSpec, data: &BarData) -> Vec<(String, f32)> {
        let scale = self.theme.density.scale;
        let icon_weight = self.config.theme.icon_weight;
        let notif_apps = notification_apps(&self.notifications);
        let dnd = self.config.theme.dnd;
        let dt = self.dt;
        let Shell {
            theme, text, quads, ..
        } = self;
        let mut env = Env {
            theme,
            scale,
            text,
            quads,
            clock: &data.clock,
            date: &data.date,
            workspaces: &data.workspaces,
            signs: &data.signs,
            workspace_fx: &[],
            battery: data.battery,
            charging: data.charging,
            online: data.online,
            caps: self.caps,
            clips: self.clips.len(),
            rec: self.rec,
            timer: self.timer,
            signal: data.signal,
            volume: data.volume,
            media: data.media.as_deref(),
            media_progress: data.progress,
            media_playing: data.playing,
            time: self.started.elapsed().as_secs_f32(),
            notifications: self.notifications.len(),
            icon_weight,
            status: spec.role == Role::Status,
            notif_apps: &notif_apps,
            notif_mark: (self.config.theme.notif_mark, self.config.theme.notif_icons as usize),
            dnd,
            battery_style: self.config.theme.battery_style,
            cover: None,
            levels: None,
            lyric: self.song_art.sings().then_some((self.song_art.lyrics(), 0.0)),
            vertical: spec.edge.is_vertical(),
            artist: &data.artist,
            mine: Default::default(),
            song: Default::default(),
        };
        let dock_width = if let Some(dock_widget) = spec.widgets().find(|w| w.kind == "dock") {
            // Only pinned apps (+ running ones) — never the whole index.
            // Width = tiles + start (at the END) + gaps; the bar's own
            // padding (8px on every side) is added by layout, so the dock
            // is equally padded left/right/top/bottom.
            // Same rounding as `paint_dock`, so the body and the tiles agree
            // to the pixel.
            let tile = dock_tile(spec, scale);
            let gap = dock_space(spec, tile, scale);
            let running = running_apps(&self.wm);
            let indices = dock_indices_cached(&mut self.dock_cache, &self.apps, &running, dock_widget);
            let count = indices.len() as f32;
            let lens: f32 = dock_lens(spec, &self.apps, &indices, &running, tile, scale).iter().sum();
            self.dock_laid_out = indices;
            let apps_w = lens + (count - 1.0).max(0.0) * gap;
            // Alone, the leaf gets a tile-sized slot so the dock is a square.
            let start = match (dock_has_leaf(spec), count > 0.0) {
                (false, _) => 0.0,
                (true, true) => (36.0 * scale).round() + (10.0 * scale).round(),
                (true, false) => tile,
            };
            apps_w + start
        } else {
            0.0
        };
        let mut measured: Vec<(String, f32)> = spec
            .widgets()
            .map(|w| {
                let width = if w.kind == "dock" {
                    dock_width
                } else if w.kind == "winctl" {
                    self.ctl_laid_out = data.ctl.len();
                    if spec.edge.is_vertical() { 0.0 } else { winctl_width(data.ctl.len(), scale) }
                } else {
                    env.own(w, &dt, scale);
                    widgets::width(&w.kind, w, &mut env)
                };
                // Nothing to show takes no padding either.
                let width = if width > 0.0 { width + widgets::own_pad(w) * 2.0 * scale } else { width };
                (w.id.clone(), width)
            })
            .collect();
        // Status glyphs are spaced by one gap, and the pill's ends get the
        // same padding (see `widgets::space_status_pill`).
        let items: Vec<(&str, f32)> = spec
            .widgets()
            .zip(measured.iter())
            .map(|(w, (_, width))| (w.kind.as_str(), *width))
            .collect();
        // The Android status bar has no pill: its icons keep AOSP spacing.
        if spec.role != Role::Status {
            let spaced = widgets::space_status_pill(&items, spec.gap, scale);
            for (entry, width) in measured.iter_mut().zip(spaced) {
                entry.1 = width;
            }
        }
        measured
    }

    /// Recompute bar geometry for one output.
    /// Forget the screens that are gone (a monitor was unplugged): their
    /// bars, their hit areas, and the primary role if one of them had it.
    pub fn retain_outputs(&mut self, monitors: &[String]) {
        let gone = |m: &String| !m.is_empty() && !monitors.contains(m);
        if !self.screens.iter().any(|(m, _)| gone(m)) {
            return;
        }
        self.screens.retain(|(m, _)| !gone(m));
        self.works.retain(|(m, _, _)| !gone(m));
        self.bars.retain(|b| !gone(&b.monitor));
        self.hit_stash.retain(|m, _| !gone(m));
        if gone(&self.primary_monitor) {
            self.primary_monitor.clear();
        }
        if gone(&self.focus_monitor) {
            self.focus_monitor.clear();
        }
    }

    /// Should every output be laid out now? Asked once a tick.
    pub fn take_relayout(&mut self) -> bool {
        std::mem::take(&mut self.relayout) || self.bars.is_empty()
    }

    pub fn layout(&mut self, monitor: &str, screen: Rect) {
        match self.screens.iter_mut().find(|(m, _)| m == monitor) {
            Some(entry) => entry.1 = screen,
            None => self.screens.push((monitor.to_string(), screen)),
        }
        // Bars laid out again keep where their hide animation was: a hidden
        // dock must not pop up and slide away again because it got wider.
        let previous: Vec<BarView> = {
            let (old, keep): (Vec<BarView>, Vec<BarView>) =
                std::mem::take(&mut self.bars).into_iter().partition(|b| b.monitor == monitor);
            self.bars = keep;
            old
        };
        let scale = self.theme.density.scale;
        // Tablet mode shows the status bar and nothing else (no dock: the
        // gesture handle replaces it); the desktop shows every other bar.
        let tablet = self.config.theme.tablet_mode;
        if tablet {
            // Old configs and presets have none; saved with the next change.
            self.config.ensure_status_bar();
        }
        let specs: Vec<BarSpec> = self
            .config
            .bars_for(monitor)
            .filter(|s| (s.role == Role::Status) == tablet)
            .map(|s| scaled_spec(s, scale))
            .collect();
        let data = self.bar_data();
        // No bar holds the window buttons: maximized windows keep theirs.
        self.decor.bare = self.bare_tiles();
        self.decor.max_bars = !tablet && !self.decor.bare && !specs.iter().filter(|b| !b.edge.is_vertical()).any(|b| b.widgets().any(|w| w.kind == "winctl"));
        // A bar down a side stands between the ones along the top and bottom.
        let beside = {
            let flat: Vec<&BarSpec> = specs.iter().filter(|b| !b.edge.is_vertical()).collect();
            layout::work_area(screen, &flat)
        };
        for spec in specs {
            if spec.widgets().any(|w| w.kind == "dock") {
                self.apps.ensure_scanned();
            }
            let widths = self.measure_widgets(&spec, &data);
            let resolved = layout::resolve(&spec, if spec.edge.is_vertical() { beside } else { screen }, |w| {
                widths
                    .iter()
                    .find(|(id, _)| id == &w.id)
                    .map(|(_, width)| *width)
                    .unwrap_or(0.0)
            });
            // Lazy module subscription: only widgets that are actually on
            // screen keep their data source alive.
            for widget in spec.widgets() {
                if let Some(kind) = widgets::module_for(&widget.kind) {
                    if !self.subscribed.contains(&kind) && self.modules.subscribe(kind) {
                        self.subscribed.push(kind);
                    }
                }
            }
            let mut view = BarView {
                monitor: monitor.to_string(),
                spec,
                resolved,
                hidden: false,
                hide: SpringState::at(0.0),
                hide_offset: 0.0,
                hover: false,
                left_at: None,
                fx: Default::default(),
            };
            if let Some(old) = previous.iter().find(|b| b.spec.id == view.spec.id) {
                view.hidden = old.hidden;
                view.hide = old.hide.clone();
                view.hover = old.hover;
                view.left_at = old.left_at;
                view.fx = old.fx.clone();
                view.hide_offset = view.hide.position
                    * hide_travel(&view.spec);
            }
            self.bars.push(view);
        }

        // Window geometry follows the layout: tiling/scrolling need the work
        // area after bar struts are known.
        let work = {
            let refs: Vec<&BarSpec> = self
                .bars
                .iter()
                .filter(|b| b.monitor == monitor)
                .map(|b| &b.spec)
                .collect();
            let mut work = layout::work_area(screen, &refs);
            if tablet {
                // The gesture handle's strip (Launcher3
                // `transient_taskbar_stashed_height`) stays the shell's.
                let nav = crate::tablet::nav_height(scale);
                // Android's adjustResize: windows end above the keyboard.
                let osk = self.osk.reserve(screen, scale);
                work.h = (work.h - nav - osk).max(0.0);
            }
            work
        };
        match self.works.iter_mut().find(|(m, _, _)| m == monitor) {
            Some(entry) => *entry = (monitor.to_string(), work, screen),
            None => self.works.push((monitor.to_string(), work, screen)),
        }
        self.wm.set_mode(self.config.window_mode);
        // Windows live on the primary monitor's work area. Every output goes
        // through `layout`, so only the primary one may arrange them —
        // otherwise the last output laid out would win.
        let primary_gone = !self.bars.iter().any(|b| b.monitor == self.primary_monitor);
        if self.primary_monitor.is_empty() || self.primary_monitor == monitor || primary_gone {
            self.primary_monitor = monitor.to_string();
            self.work = work;
            self.work_screen = screen;
            self.arrange_windows();
        }
    }

    /// The dock would show other tiles than it was measured with.
    fn dock_changed(&mut self) -> bool {
        let running = running_apps(&self.wm);
        let Some(widget) = self.bars.iter().flat_map(|b| b.spec.widgets()).find(|w| w.kind == "dock") else {
            return false;
        };
        let indices = dock_indices_cached(&mut self.dock_cache, &self.apps, &running, widget);
        indices != self.dock_laid_out
    }

    /// A window got maximized, snapped or restored: the bar's window
    /// buttons need another width.
    fn ctl_changed(&self) -> bool {
        self.bars.iter().flat_map(|b| b.spec.widgets()).any(|w| w.kind == "winctl")
            && self.ctl_windows().len() != self.ctl_laid_out
    }

    /// Workspaces lie one under another: their element is on a standing bar.
    pub fn workspaces_stand(&self) -> bool {
        let mut bars = self.config.bars.iter().filter(|b| b.widgets().any(|w| w.kind == "workspaces")).peekable();
        match bars.peek() {
            Some(_) => bars.all(|b| b.edge.is_vertical()),
            None => self.config.bars.first().is_some_and(|b| b.edge.is_vertical()),
        }
    }

    /// What a bar's length depends on besides its settings: the song's
    /// title (a short one takes a short pill) and the clock's dot.
    fn song_measure(&self) -> (String, usize, bool, bool, bool, Option<usize>, bool) {
        let shown = if self.media.is_empty() { String::new() } else { format!("{}\n{}", self.media.title, self.media.artist) };
        let shown = if self.config.addons.is_empty() { shown } else { shown + &crate::addons::texts() };
        // A battery with a bolt or a plus is wider.
        let power = self.modules.snapshot(sources::BATTERY).and_then(|s| s.get("status").map(|s| s.trim().to_string())).unwrap_or_default();
        let shown = format!("{shown}\n{power}{}", self.config.saver.on);
        (shown, notification_apps(&self.notifications).len(), self.caps, self.clips.len() > 1, self.rec > 0, self.timer.map(|t| leafy_core::clock::digits(t.secs).len()), self.song_art.sings())
    }

    fn addon_tap(&mut self, id: &str) -> Option<Action> {
        let item = crate::addons::item(id).filter(|i| !i.tap.is_empty())?;
        self.run_addon(&item)
    }

    fn run_addon(&mut self, item: &leafy_core::addons::Item) -> Option<Action> {
        // Our apps are found beside the compositor, installed or not.
        if let Some((name, arg)) = item.tap.strip_prefix("leafy-app ").map(|r| r.split_once(' ').map_or((r, None), |(n, a)| (n, Some(a)))) {
            if name.chars().all(|c| c.is_ascii_alphanumeric()) && !arg.unwrap_or("").contains([';', '|', '&', '$', '`']) {
                self.launch_app(name, arg);
                return None;
            }
        }
        Some(Action::Spawn(crate::addons::command(item)))
    }

    /// Asks the addons' commands whose answers are on the screen.
    fn tick_addons(&mut self, now: Instant) -> bool {
        let fresh = crate::addons::refresh(&self.config, false);
        if !fresh.is_empty() {
            self.cc.add_tiles(fresh);
        }
        if self.config.addons.is_empty() || self.lock.open {
            return false;
        }
        let tablet = self.config.theme.tablet_mode;
        let mut used: Vec<&str> = self.bars.iter().flat_map(|b| b.spec.widgets()).map(|w| w.kind.as_str()).filter(|k| k.starts_with("addon/")).collect();
        if tablet {
            used.extend(self.home.items.iter().map(|i| i.id.as_str()).filter(|k| k.starts_with("addon/")));
        } else {
            used.extend(self.deskw.items.iter().map(|i| i.kind.id()));
        }
        // Those that draw themselves, in pixels of density one.
        let drawn: Vec<(&str, (f32, f32))> = if tablet {
            self.home.items.iter().filter(|i| i.id.starts_with("addon/")).map(|i| (i.id.as_str(), self.home.widget_size(i))).collect()
        } else {
            self.deskw.items.iter().map(|i| (i.kind.id(), (i.w, i.h))).collect()
        };
        let seen = !self.wallpaper_covered() && !self.fullscreen_active();
        let new = crate::addons::poll_widgets(now, &drawn, seen);
        crate::addons::poll(now, &used, self.cc.open) || new
    }

    /// Lay every known output out again with its last screen rect.
    fn relayout_all(&mut self) {
        let screens = self.screens.clone();
        for (monitor, screen) in screens {
            self.layout(&monitor, screen);
        }
    }

    /// Frame the shell draws around a window, in logical pixels: the border
    /// (left, right, bottom) and the tallest title bar. A window's `rect` is
    /// its client area, so the frame has to be added around it when placing.
    pub fn frame_metrics(&self) -> (f32, f32) {
        let scale = self.theme.density.scale;
        let border = (self.decor.cfg.border * scale).round().max(0.0);
        let bar = (self.decor.cfg.bar_h() * scale).round().max(border);
        (border, bar)
    }

    /// Arranged windows have no title bars.
    fn bare_tiles(&self) -> bool {
        self.config.window_mode != WindowMode::Floating && !self.config.decor.tiled_bars && !self.config.theme.tablet_mode
    }

    /// Windows that share the screen take their places again. True: some
    /// window got another one.
    fn arrange_tiles(&mut self) -> bool {
        if self.wm.mode() == WindowMode::Floating || self.config.theme.tablet_mode || self.work.is_empty() {
            self.decor.tops.clear();
            return false;
        }
        if !self.decor.is_dragging() {
            self.wm.drop_lifted();
            if self.swipe.is_none() {
                self.wm.let_go();
            }
        }
        self.decor.snapped.clear();
        self.wm.pointer = self.pointer;
        let (work, opts) = (self.work, self.arrange_options());
        // Each gives its title bar the room it takes: a compact one little.
        let (screen, scale) = (if self.screen.is_empty() { self.full_screen() } else { self.screen }, self.theme.density.scale);
        self.decor.tops = self.wm.windows().iter().filter(|w| self.wm.is_tiled(w.id)).map(|w| (w.id, self.decor.tile_top(w, screen, scale).0)).collect();
        self.wm.tops.clone_from(&self.decor.tops);
        self.wm.arrange(work, opts)
    }

    /// The Super key is down: buttons and the wheel are the shell's.
    pub fn takes_pointer(&self) -> bool {
        self.meta_down && !self.config.theme.tablet_mode && !self.lock.open && !self.console.open
    }

    /// A window is held with Super: it moves, or (`resize`) its nearest
    /// corner does.
    pub fn super_drag(&mut self, id: WindowId, resize: bool, x: f32, y: f32) {
        self.meta_chord = true;
        let near = self.wm.window(id).filter(|_| resize).map(|w| (x < w.rect.x + w.rect.w * 0.5, y < w.rect.y + w.rect.h * 0.5));
        let tiled = self.wm.is_tiled(id);
        let edge = near.map(|(mut left, mut up)| {
            use crate::decor::Zone;
            use leafy_core::state::Direction as To;
            if tiled {
                // At the edge of the screen the other line is meant.
                left = if left { self.wm.has_line(id, To::Left) } else { !self.wm.has_line(id, To::Right) };
                up = if up { self.wm.has_line(id, To::Up) } else { !self.wm.has_line(id, To::Down) };
            }
            match (left, up) {
                (true, true) => Zone::Tl,
                (false, true) => Zone::Tr,
                (true, false) => Zone::Bl,
                (false, false) => Zone::Br,
            }
        });
        self.begin_client_drag(id, edge, x, y);
    }

    /// The wheel with Super: along the columns, else over the workspaces.
    pub fn super_wheel(&mut self, notches: f32) {
        self.meta_chord = true;
        let steps = self.scroll_state.accum.feed(notches, Instant::now());
        if steps == 0 {
            return;
        }
        if self.wm.mode() == WindowMode::Scrolling && !self.shift_held {
            self.wm.focus_direction(if steps > 0 { leafy_core::state::Direction::Right } else { leafy_core::state::Direction::Left });
        } else {
            self.step_workspace(steps.signum());
        }
    }

    fn step_workspace(&mut self, by: i32) {
        let next = crate::scroll::next_workspace(self.wm.active_workspace(), self.wm.workspace_count(), by);
        self.wm.switch_workspace(next);
    }

    /// Three or more fingers on the touchpad: along the strip, or to another
    /// workspace.
    pub fn swipe_begin(&mut self) {
        if !self.lock.open && !self.console.open && !self.overlay_open() {
            self.swipe = Some(Swipe::default());
        }
    }

    pub fn swipe_move(&mut self, dx: f32, dy: f32) {
        let Some(mut s) = self.swipe else { return };
        s.x += dx;
        s.y += dy;
        if s.along.is_none() && s.x.hypot(s.y) > 12.0 {
            s.along = Some(s.x.abs() >= s.y.abs());
        }
        let strip = self.wm.mode() == WindowMode::Scrolling;
        const STEP: f32 = 160.0;
        match s.along {
            Some(true) if strip => {
                // A swipe over the whole touchpad is about a screen.
                let by = -dx * self.work.w / 700.0;
                let now = Instant::now();
                let dt = s.at.map_or(0.01, |t| now.duration_since(t).as_secs_f32()).max(0.002);
                s.at = Some(now);
                s.speed += (by / dt - s.speed) * 0.4;
                self.wm.scroll_strip(by);
            }
            Some(along) if along != strip => {
                let way = if along { &mut s.x } else { &mut s.y };
                if way.abs() >= STEP {
                    let by = if *way < 0.0 { 1 } else { -1 };
                    *way = 0.0;
                    self.step_workspace(by);
                }
            }
            _ => {}
        }
        self.swipe = Some(s);
    }

    pub fn swipe_end(&mut self) {
        let Some(s) = self.swipe.take() else { return };
        if s.along == Some(true) && self.wm.mode() == WindowMode::Scrolling {
            // Fingers that stopped first throw nothing.
            let fresh = s.at.is_some_and(|t| t.elapsed() < Duration::from_millis(60));
            self.wm.settle_strip(if fresh { s.speed * 0.2 } else { 0.0 });
        }
    }

    /// The size window `w` is to draw itself in. While its title bar grows or
    /// shrinks that is the larger of the two, asked for once: the picture
    /// slides, and the app does not lay itself out at every step.
    pub fn asked_size(&self, w: &leafy_core::state::Window) -> (f32, f32) {
        let more = if self.decor.tops.iter().any(|t| t.0 == w.id) && !w.maximized && !w.fullscreen {
            let screen = if self.screen.is_empty() { self.full_screen() } else { self.screen };
            let (now, least) = self.decor.tile_top(w, screen, self.theme.density.scale);
            (now - least).max(0.0)
        } else {
            0.0
        };
        (w.rect.w, w.rect.h + more)
    }

    /// Placement options with the decor frame accounted for.
    pub fn arrange_options(&self) -> Arrange {
        let (border, mut bar) = self.frame_metrics();
        if self.bare_tiles() {
            bar = border;
        }
        let gap = self.config.window_gap;
        Arrange { gap, outer: gap, ..Arrange::default() }.with_frame(border, bar)
    }

    /// Where a built-in app panel goes on `screen`: the whole screen on the
    /// desktop (the panel centres itself), the app area on a tablet (the
    /// work area: under the status bar, above the handle and the keyboard).
    fn app_area(&self, screen: Rect) -> Rect {
        let work = self.work;
        let inside = !work.is_empty()
            && work.x >= screen.x - 0.5
            && work.y >= screen.y - 0.5
            && work.right() <= screen.right() + 0.5
            && work.bottom() <= screen.bottom() + 0.5;
        if self.config.theme.tablet_mode && inside { work } else { screen }
    }

    /// The screen window `id` is on (by its middle): its work area and its
    /// whole rect. The primary screen when it is on none.
    fn areas_of(&self, id: WindowId) -> (Rect, Rect) {
        // (A maximised window's rect is its screen's work area, so its
        // middle is on the same screen.)
        let primary = (self.work_area(), self.full_screen());
        if self.works.len() <= 1 {
            return primary;
        }
        let Some(w) = self.wm.window(id) else { return primary };
        let r = w.rect;
        let (cx, cy) = (r.x + r.w * 0.5, r.y + r.h * 0.5);
        self.works
            .iter()
            .find(|(_, _, screen)| screen.contains(cx, cy))
            .map(|(_, work, screen)| (*work, *screen))
            .unwrap_or(primary)
    }

    /// Work area of the screen window `id` is on (bars excluded).
    pub fn work_area_of(&self, id: WindowId) -> Rect {
        self.areas_of(id).0
    }

    /// What a maximized window `id` fills: its work area less the gap the
    /// top bar's elements keep from the screen edge, so the window lines up
    /// with them (and is drawn rounded, `Decor::max_gap`). A side a bar
    /// reserves already has the bar's margin as its gap.
    pub fn max_area_of(&self, id: WindowId) -> Rect {
        if self.config.theme.tablet_mode {
            if self.bubbles.has(id) {
                return self.bubbles.area(self.work_area(), self.theme.density.scale);
            }
            if let Some(half) = self.split.area(id, self.work_area(), self.theme.density.scale) {
                return half;
            }
        }
        let (work, screen) = self.areas_of(id);
        let mut area = with_gap(work, screen, self.window_gap_on(screen));
        let framed = self.wm.window(id).is_some_and(|w| !w.csd);
        if self.decor.max_bars && framed && self.decor.cfg.live() {
            let (_, bar) = self.frame_metrics();
            area.y += bar;
            area.h = (area.h - bar).max(1.0);
        }
        area
    }

    /// The inset of the elements of a floating top (or bottom) bar on
    /// `screen` from its edge; 0 in tablet mode (apps fill the screen) and
    /// with an attached bar.
    pub fn window_gap_on(&self, screen: Rect) -> f32 {
        window_gap(&self.bars, self.config.theme.tablet_mode, screen)
    }


    /// The whole screen window `id` is on (what full screen covers).
    pub fn screen_of(&self, id: WindowId) -> Rect {
        self.areas_of(id).1
    }

    /// A window's frame and title bar alone, for a picture of it the
    /// compositor deforms (jelly, genie), and where that frame sits.
    pub fn window_frame_scene(&mut self, id: WindowId, backdrops: bool) -> Option<(Scene, Rect)> {
        let screen = self.screen_of(id);
        let mut scene = Scene::new();
        scene.clear(screen.w.max(1.0), screen.h.max(1.0));
        let scale = self.theme.density.scale;
        crate::decor::paint_one(&self.decor, &self.wm, id, screen, &self.theme, &mut self.text, &mut self.quads, &mut scene, scale, backdrops)?;
        // The picture's rect: the frame and the room its shadow needs.
        Some((scene, self.window_picture_rect(id)?))
    }

    /// Tablet: the glass behind the status bar and the gesture handle while
    /// an app fills the screen, for the compositor to draw with the window
    /// glass (same blur and tint as the app's background). Rect, glass, alpha.
    pub fn system_bar_panes(&self) -> Vec<(Rect, leafy_core::glass::Glass, f32)> {
        let fill = self.tablet.status_fill();
        if !self.config.theme.tablet_mode || fill <= 0.002 || self.lock.open {
            return Vec::new();
        }
        let mut g = self.theme.panel_glass(self.theme.roles.container, 0.96);
        // Edge to edge, as the shell's own bar background: no rim.
        g.border = 0.0;
        let mut out = Vec::with_capacity(2);
        for bar in self.bars.iter().filter(|b| b.spec.role == Role::Status) {
            let r = bar.drawn_rect();
            if !r.is_empty() {
                out.push((r, g, fill));
            }
        }
        let screen = self.screen;
        let h = crate::tablet::nav_height(self.theme.density.scale);
        // The app's background goes on under the whole keyboard, so its round
        // corners show it and not the wallpaper.
        let keys = if self.osk.open || self.osk.t() > 0.005 { self.osk.t().clamp(0.0, 1.0) } else { 0.0 };
        if keys > 0.0 {
            let p = self.osk.panel;
            out.push((p, g, fill * keys));
        }
        let fill = fill * (1.0 - keys);
        if let Some(c) = crate::tablet::nav_color(&self.config.theme, &self.theme) {
            (g.tint, g.tint_strength, g.opacity) = ([c.r, c.g, c.b], 1.0, 1.0);
        }
        if h > 0.0 && fill > 0.002 {
            out.push((Rect::new(screen.x, screen.bottom() - h, screen.w, h), g, fill));
        }
        out
    }

    /// Window `id`'s frame shadow, for the compositor (None: none).
    pub fn window_shadow(&self, id: WindowId) -> Option<crate::decor::WindowShadow> {
        let w = self.wm.window(id)?;
        crate::decor::window_shadow(&self.decor, w, self.screen_of(id), &self.theme, self.wm.focused() == Some(id), self.theme.density.scale)
    }

    /// What a window drawn as one picture covers: its frame plus its shadow.
    pub fn window_picture_rect(&self, id: WindowId) -> Option<Rect> {
        let r = self.window_frame_rect(id)?;
        let w = self.wm.window(id)?;
        let pad = crate::decor::shadow_pad(&self.decor, w, self.screen_of(id), self.theme.density.scale);
        Some(Rect::new(r.x - pad, r.y - pad, r.w + pad * 2.0, r.h + pad * 2.0))
    }

    /// Where a window's frame (title bar and border) reaches.
    pub fn window_frame_rect(&self, id: WindowId) -> Option<Rect> {
        let w = self.wm.window(id)?;
        if !crate::decor::decoratable(w) {
            return Some(w.rect);
        }
        let f = self.decor.frame_of(w, self.screen_of(id), self.theme.density.scale);
        Some(Rect::new(f.ox, f.oy, f.ow, f.oh))
    }

    /// Where a minimized window goes: its app's dock icon, else the bottom
    /// middle of its screen.
    pub fn minimize_target(&self, id: WindowId) -> Rect {
        if let Some(w) = self.wm.window(id) {
            for h in &self.hits {
                let HitAction::App(i) = h.action else { continue };
                if h.id.starts_with("app-start:") {
                    continue;
                }
                if let Some(e) = self.apps.entries.get(i) {
                    if entry_matches(e, &w.app_id) {
                        return h.rect;
                    }
                }
            }
        }
        let screen = self.screen_of(id);
        let d = 48.0 * self.theme.density.scale;
        Rect::new(screen.x + (screen.w - d) * 0.5, screen.bottom() - d - 8.0 * self.theme.density.scale, d, d)
    }

    /// Work area of the screen the pointer is on: where a new window opens.
    fn focus_work_area(&self) -> Rect {
        self.works
            .iter()
            .find(|(m, _, _)| *m == self.focus_monitor)
            .map(|(_, work, _)| *work)
            .unwrap_or_else(|| self.work_area())
    }

    /// The area windows may use: the primary monitor minus its bars. Before
    /// the first layout it is the whole (default) screen.
    pub fn work_area(&self) -> Rect {
        if self.work.is_empty() {
            self.screen
        } else {
            self.work
        }
    }

    /// Glass the compositor draws under window `id` (frame and client area),
    /// or `None` when windows draw no backdrop.
    /// Window `id`'s client area and its corner radii (logical), for the
    /// compositor to cut its surfaces round (`decor::content_radii`).
    pub fn window_content_clip(&self, id: WindowId) -> Option<(Rect, [f32; 4])> {
        let w = self.wm.window(id)?;
        let screen = if self.screen.is_empty() { self.full_screen() } else { self.screen };
        let scale = self.theme.density.scale;
        if let Some(cut) = crate::decor::sheet_clip(&self.decor, w, screen, scale) {
            return Some(cut);
        }
        Some((w.rect, crate::decor::content_radii(&self.decor, w, screen, scale)))
    }

    pub fn window_backdrop(&self, id: WindowId) -> Option<crate::decor::Backdrop> {
        let w = self.wm.window(id)?;
        let screen = if self.screen.is_empty() { self.full_screen() } else { self.screen };
        crate::decor::backdrop(&self.decor, w, screen, &self.theme, self.wm.focused() == Some(id), self.theme.density.scale)
    }

    /// The whole primary screen, bars included (what fullscreen covers).
    pub fn full_screen(&self) -> Rect {
        if self.work_screen.is_empty() {
            self.screen
        } else {
            self.work_screen
        }
    }

    /// Re-run the window arrangement for the current work area. Maximized and
    /// fullscreen windows follow it too, so a scale or resolution change does
    /// not leave them at the old size.
    pub fn arrange_windows(&mut self) {
        let work = self.work_area();
        let ids: Vec<(leafy_core::state::WindowId, bool, bool)> = self
            .wm
            .windows()
            .iter()
            .map(|w| (w.id, w.maximized, w.fullscreen))
            .collect();
        let tablet = self.config.theme.tablet_mode;
        for (id, maximized, fullscreen) in ids {
            // Each on the screen it is on.
            let (work, screen) = self.areas_of(id);
            if fullscreen {
                self.wm.set_fullscreen(id, true, screen);
            } else if maximized {
                let area = self.max_area_of(id);
                self.wm.set_maximized(id, true, area);
            } else if tablet && self.wm.window(id).is_some_and(|w| !w.transient) {
                // Android: apps fill the screen in tablet mode (dialogs float);
                // the title bars go with an animation (`Decor::tick_frames`).
                self.wm.set_maximized(id, true, work);
                self.tablet_maxed.push(id);
            }
        }
        if !tablet {
            // Back to the desktop: the windows tablet mode filled get their size back.
            for id in std::mem::take(&mut self.tablet_maxed) {
                let work = self.work_area_of(id);
                self.wm.set_maximized(id, false, work);
            }
        }
        let opts = self.arrange_options();
        self.wm.arrange(work, opts);
    }

    /// Place a window that has just been mapped. `size` is what its client
    /// drew (logical pixels), if it drew anything.
    pub fn place_window(&mut self, id: leafy_core::state::WindowId, size: Option<(f32, f32)>) {
        // Floating windows open on the screen the pointer is on; tiled ones
        // join the primary screen's layout.
        let work = if self.config.window_mode == leafy_core::state::WindowMode::Floating {
            self.focus_work_area()
        } else {
            self.work_area()
        };
        let opts = self.arrange_options();
        self.wm.place(id, work, size, opts);
        self.place_ai(id);
        if self.config.theme.tablet_mode && self.wm.window(id).is_some_and(|w| !w.transient && !w.fullscreen && !w.maximized) {
            self.wm.set_maximized(id, true, work);
            self.tablet_maxed.push(id);
            // Asked for next to another app (its menu, or the split screen's
            // "All apps").
            let asked = self.tablet.pending_place.take_if(|p| p.0 == crate::tablet::Placement::Split);
            if asked.is_some_and(|p| p.1.elapsed() < crate::tablet::PLACE_TIMEOUT) {
                let active = self.wm.active_workspace();
                let fits = |w: &leafy_core::state::Window| w.id != id && w.workspace == active && !w.closing && !w.transient && !self.bubbles.has(w.id);
                let other = self.split.adding.take().filter(|o| self.wm.window(*o).is_some_and(fits)).or_else(|| self.wm.windows().iter().rev().find(|w| fits(w)).map(|w| w.id));
                if let Some(other) = other {
                    self.start_split(other, id);
                }
            }
            if self.tablet.pending_place.take_if(|p| p.0 == crate::tablet::Placement::Bubble).is_some_and(|p| p.1.elapsed() < crate::tablet::PLACE_TIMEOUT) {
                self.start_bubble(id);
            }
        }
    }

    /// The app in window `id` becomes a bubble, and opens.
    pub fn start_bubble(&mut self, id: WindowId) {
        if self.split.has(id) {
            let other = self.split.partner(id);
            self.end_split(other);
        }
        if let Some(old) = self.bubbles.add(id) {
            let _ = self.wm.set_minimized(old, true);
        }
        self.open_bubble(Some(id));
    }

    /// Open one bubble (or none), the others wait in their bar.
    fn open_bubble(&mut self, id: Option<WindowId>) {
        self.bubbles.open = id;
        for b in self.bubbles.list.clone() {
            if Some(b) != id {
                let _ = self.wm.set_minimized(b, true);
            }
        }
        if let Some(id) = id {
            let area = self.max_area_of(id);
            self.wm.set_maximized(id, true, area);
            let _ = self.wm.set_minimized(id, false);
            self.wm.focus(id);
        }
    }

    /// Out of the bubble: a whole-screen app again.
    fn end_bubble(&mut self, id: WindowId) {
        self.bubbles.remove(id);
        let area = self.max_area_of(id);
        self.wm.set_maximized(id, true, area);
        let _ = self.wm.set_minimized(id, false);
        self.wm.focus(id);
    }

    fn tick_bubbles(&mut self, dt: f32) -> bool {
        self.decor.round = None;
        if self.bubbles.list.is_empty() {
            return false;
        }
        if !self.config.theme.tablet_mode {
            self.bubbles = Default::default();
            return true;
        }
        let wm = &self.wm;
        let ended: Vec<WindowId> = self.bubbles.list.iter().copied().filter(|id| wm.window(*id).is_none_or(|w| w.closing)).collect();
        ended.into_iter().for_each(|id| self.bubbles.remove(id));
        // Brought up from elsewhere (its icon), or sent away with the rest.
        let up = self.bubbles.list.iter().copied().find(|id| Some(*id) == self.wm.focused() && self.wm.window(*id).is_some_and(|w| !w.minimized));
        if up.is_some() && up != self.bubbles.open {
            self.open_bubble(up);
        }
        if self.bubbles.open.is_some_and(|id| self.wm.window(id).is_none_or(|w| w.minimized)) {
            self.bubbles.open = None;
        }
        // Another app came to the front: the bubble goes back to its bar.
        if self.bubbles.open.is_some() && self.wm.focused().is_some_and(|f| Some(f) != self.bubbles.open && self.wm.window(f).is_some_and(|w| !w.transient && !w.minimized)) {
            self.open_bubble(None);
        }
        if let Some(id) = self.bubbles.open {
            self.decor.round = Some(id);
            let want = self.max_area_of(id);
            if self.wm.window(id).is_some_and(|w| w.maximized && w.rect != want) {
                self.wm.set_maximized(id, true, want);
            }
        }
        self.bubbles.tick(dt, self.config.theme.animations)
    }

    /// The shell itself moves this window along (the divider, a carried
    /// bubble): no springing after it.
    pub fn places_window(&self, id: WindowId) -> bool {
        (self.split.has(id) && (self.split_moving || self.split.is_pressed())) || (self.bubbles.open == Some(id) && self.bubbles.is_dragging())
    }

    fn bubble_hit(&self, x: f32, y: f32) -> Option<crate::bubble::Hit> {
        if !self.config.theme.tablet_mode || self.lock.open || self.overlay_open() || self.osk.contains(x, y) {
            return None;
        }
        if crate::tablet::gesture_zone(self.full_screen(), self.theme.density.scale).contains(x, y) || self.bars.iter().any(|b| b.drawn_rect().contains(x, y)) {
            return None;
        }
        self.bubbles.hit(x, y, self.work_area(), self.theme.density.scale)
    }

    fn bubble_press(&mut self, hit: crate::bubble::Hit, x: f32, y: f32) {
        use crate::bubble::Hit;
        let open = self.bubbles.open;
        match (hit, open) {
            (Hit::Icon(id), _) => self.open_bubble((open != Some(id)).then_some(id)),
            (Hit::Grip, _) => self.bubbles.grab(x, y),
            (Hit::Full, Some(id)) => self.end_bubble(id),
            (Hit::Close, Some(id)) => self.pending_actions.push(Action::CloseWindow(id)),
            _ => self.open_bubble(None),
        }
    }

    /// Two apps share the tablet's screen.
    pub fn start_split(&mut self, first: WindowId, second: WindowId) {
        if first == second || self.wm.window(first).is_none() || self.wm.window(second).is_none() {
            return;
        }
        self.split.start([first, second]);
        for id in [first, second] {
            let _ = self.wm.set_minimized(id, false);
            if self.wm.window(id).is_some_and(|w| !w.maximized) {
                self.tablet_maxed.push(id);
            }
            let area = self.max_area_of(id);
            self.wm.set_maximized(id, true, area);
            self.wm.focus(id);
        }
        self.split.last_focus = Some(second);
    }

    /// One of the two (or a third) app alone again.
    pub fn end_split(&mut self, keep: Option<WindowId>) {
        let Some(pair) = self.split.pair.take() else { return };
        for id in pair {
            let area = self.max_area_of(id);
            if self.wm.window(id).is_some_and(|w| w.maximized) {
                self.wm.set_maximized(id, true, area);
            }
            if keep.is_some_and(|k| k != id) {
                let _ = self.wm.set_minimized(id, true);
            }
        }
        if let Some(id) = keep {
            self.wm.focus(id);
        }
    }

    /// The pair keeps its halves, comes up together, and ends with either app.
    fn tick_split(&mut self, now: Instant, dt: f32) -> bool {
        let Some(pair) = self.split.pair else { return false };
        let gone = |s: &Shell, id: WindowId| s.wm.window(id).is_none_or(|w| w.closing || w.workspace != s.wm.active_workspace());
        if !self.config.theme.tablet_mode || pair.iter().any(|id| gone(self, *id)) {
            self.end_split(None);
            return true;
        }
        let moving = self.split.tick(now, dt, self.config.theme.animations);
        let focus = self.wm.focused();
        if let Some((id, other)) = focus.and_then(|id| Some((id, self.split.partner(id)?))) {
            let up = |s: &Shell, id: WindowId| s.wm.window(id).is_some_and(|w| !w.minimized);
            if up(self, id) && (!up(self, other) || self.split.last_focus.is_none_or(|l| !self.split.has(l))) {
                let _ = self.wm.set_minimized(other, false);
                self.wm.focus(other);
                self.wm.focus(id);
            }
        }
        self.split.last_focus = focus;
        for id in pair {
            let want = self.max_area_of(id);
            if self.wm.window(id).is_some_and(|w| w.maximized && !w.fullscreen && (w.rect.x - want.x).abs().max((w.rect.y - want.y).abs()).max((w.rect.w - want.w).abs()).max((w.rect.h - want.h).abs()) > 0.5) {
                self.wm.set_maximized(id, true, want);
            }
        }
        moving
    }

    /// Both apps of the split are what the screen shows.
    fn split_shown(&self) -> bool {
        let Some(pair) = self.split.pair else { return false };
        let active = self.wm.active_workspace();
        let mut top = self.wm.windows().iter().rev().filter(|w| w.workspace == active && !w.minimized && !w.closing && !w.transient && !self.bubbles.has(w.id));
        let two = [top.next(), top.next()];
        self.config.theme.tablet_mode && !self.lock.open && two.iter().all(|w| w.is_some_and(|w| pair.contains(&w.id) && !w.fullscreen))
    }

    fn split_hit(&self, x: f32, y: f32) -> Option<crate::split::Hit> {
        if !self.split_shown() || self.overlay_open() {
            return None;
        }
        self.split.hit(x, y, self.work_area(), self.theme.density.scale)
    }

    /// Advance all springs/polls. Returns `true` while anything is still
    /// moving (launcher, window appear/shrink, bar hide, playing media or a
    /// transient overlay present) — the compositor draws another frame only
    /// then (Claude `Wm::tick` contract: false means don't draw).
    /// Every screen together (where windows can be moved).
    pub fn desktop_bounds(&self) -> Rect {
        let mut it = self.works.iter().map(|(_, _, s)| *s).filter(|s| !s.is_empty());
        let Some(first) = it.next() else { return self.screen };
        it.fold(first, |a, b| {
            let (x0, y0) = (a.x.min(b.x), a.y.min(b.y));
            Rect::new(x0, y0, a.right().max(b.right()) - x0, a.bottom().max(b.bottom()) - y0)
        })
    }

    /// A client asked to be moved (`edge: None`) or resized from one of its
    /// edges, from its own frame: the pointer drags it like a title bar
    /// (snapping, sliding when let go) until the button comes up.
    pub fn begin_client_drag(&mut self, id: leafy_core::state::WindowId, edge: Option<crate::decor::Zone>, x: f32, y: f32) {
        if self.wm.window(id).is_none_or(|w| w.fullscreen) {
            return;
        }
        if self.wm.window(id).is_some_and(|w| w.maximized) {
            if edge.is_some() {
                return;
            }
            // Dragging a maximized window off its spot restores it under
            // the pointer, keeping the grab at the same share of its width.
            let work = self.work_area_of(id);
            let before = self.wm.window(id).map(|w| w.rect).unwrap_or_default();
            self.wm.toggle_maximize(id, work);
            if let Some(after) = self.wm.window(id).map(|w| w.rect) {
                let share = ((x - before.x) / before.w.max(1.0)).clamp(0.0, 1.0);
                let nx = x - after.w * share;
                self.wm.set_rect(id, Rect::new(nx, after.y.max(y - 16.0), after.w, after.h));
            }
        }
        self.wm.focus(id);
        self.decor.begin_drag(&mut self.wm, id, edge.unwrap_or(crate::decor::Zone::Drag), x, y);
    }

    /// The compositor took the picture: flash.
    pub fn screenshot_taken(&mut self) {
        self.shot.flash(Instant::now());
    }

    /// The picture is saved: the preview pops up in the corner.
    pub fn screenshot_saved(&mut self, path: std::path::PathBuf, preview: std::sync::Arc<leafy_render::png::Image>) {
        self.shot.show(path, preview, Instant::now());
        self.sfx("screenshot");
    }

    pub fn tick(&mut self, now: Instant, dt: f32) -> bool {
        self.shot.tick(now);
        // Settings (or `leafyctl`) may have switched the language.
        leafy_core::i18n::set(leafy_core::i18n::resolve(&self.config.theme.language));
        crate::iconfont::set_style(self.config.theme.icon_style);
        crate::iconfont::set_saver(self.config.saver.on);
        leafy_core::spring::set_motion(self.config.theme.motion, &self.config.theme.motion_curve, self.config.theme.motion_speed);
        crate::iconfont::set_filled(self.config.theme.icon_weight);
        crate::icons::set_pride(&self.config.theme.pride);
        set_icon_plate(&self.config.theme);
        crate::tablet::set_look(&self.config.theme);
        // App icons: Glitter's pack and colouring, in the theme's colours.
        {
            let look = app_icon_look(&self.config.theme, &self.theme);
            self.icon_cache.set_look(look);
        }
        if self.search_panel.open {
            self.poll_file_search(now);
            if self.rates_wait && leafy_apps::units::rates_done() {
                self.refresh_search();
            }
        }
        // Keep the progress bar moving between the one-second MPRIS polls.
        self.media.advance(dt);
        // UI springs advance by at most 1/30 s per frame: after a slow frame
        // an animation carries on from where it was instead of jumping ahead
        // by the length of the stall.
        let anim_dt = dt.min(1.0 / 30.0) / crate::barfx::slow_motion();
        let animate = self.config.theme.animations;
        let seg_moving = self
            .seg_fx
            .tick(self.seg_hover.as_deref(), self.seg_pressed.as_deref(), anim_dt, animate);
        self.tick_wall(dt);
        self.toys.tick(dt.min(0.1));
        self.song_art.poll(&self.media, &self.music);
        self.song_art.run(dt, self.media.playing, self.media.position);
        if self.media_pop.visible() {
            self.song_art.listen(&self.media, &self.config.sounds.music_device);
        }
        let ws_moving = self.tick_workspace_fx(anim_dt, animate);
        self.dock_drag.tick(anim_dt, animate);
        // A finger held still on a dock icon: its menu.
        if self.decor.coarse {
            if let Some(h) = self.dock_drag.held.take_if(|h| !h.moving && h.since.elapsed() > Duration::from_millis(500)) {
                self.dock_pressed = None;
                let (x, y) = self.pointer_at();
                self.open_icon_menu(h.app, x, y);
            }
        }
        let dock_moving = self.dock_fx.tick(
            self.dock_hover.as_deref(),
            self.dock_pressed.as_deref(),
            |id, h, p| crate::tray::fx_target(id, h, p).unwrap_or_else(|| crate::segfx::dock_tile_target(id, h, p)),
            anim_dt,
            animate,
        );
        if now.saturating_duration_since(self.last_clock_tick) >= Duration::from_secs(1) {
            self.dt = DateTime::now();
            self.last_clock_tick = now;
            self.tick_automation(now);
            self.read_system(now);
        }
        // `mode = auto`: switch at 07:00 and 19:00. The check runs once a
        // second at most, and only rebuilds the role table on change.
        if self.config.theme.mode == leafy_core::config::ModeSetting::Auto {
            let want_light = (7..19).contains(&self.dt.hour);
            if want_light != self.auto_light {
                self.auto_light = want_light;
                // The day's theme has a wallpaper of its own.
                let t = &self.config.theme;
                if self.config.wall.per_theme && !t.palette_day.is_empty() && !t.palette.is_empty() {
                    let (from, to) = if want_light { (t.palette.clone(), t.palette_day.clone()) } else { (t.palette_day.clone(), t.palette.clone()) };
                    let now = self.config.wallpaper_image.clone();
                    self.config.wall.remember(&from, &now);
                    if let Some(path) = self.config.wall.of_theme(&to).filter(|p| std::path::Path::new(p).is_file()) {
                        self.config.wallpaper_image = path.to_string();
                    }
                }
                self.theme = theme_for(&self.config, want_light);
            }
        }

        self.modules.poll(now);
        self.modules.collect(now);
        // Icons are resolved/decoded on a worker thread; pick up what has
        // finished so the next frame swaps the glyph tile for the real icon.
        let chosen = self.apps.choose(&self.config.theme.apps_hidden, &self.config.theme.app_names);
        let apps_changed = self.apps.poll() | chosen;
        let icons_arrived = self.icon_cache.poll() | apps_changed;
        self.icons_rev += icons_arrived as u64;
        if apps_changed {
            // Hits and grid cells hold entry indices: rebuild them against the
            // new index instead of launching whatever now sits at that slot.
            if self.launcher.open {
                self.refresh_launcher();
            }
            if self.search_panel.open {
                self.refresh_search();
            }
        }
        // Battery: the inside fill eases toward the exact level, so a 1%
        // step reads as a small movement instead of a jump.
        let battery_target = self
            .modules
            .snapshot(sources::BATTERY)
            .and_then(|s| s.get("capacity"))
            .and_then(|c| c.parse::<f32>().ok())
            .map(|c| (c / 100.0).clamp(0.0, 1.0));
        let mut battery_moving = false;
        if let Some(target) = battery_target {
            match self.battery_shown {
                Some(shown) if self.config.theme.animations => {
                    let next = shown + (target - shown) * (1.0 - (-dt * 8.0).exp());
                    if (target - next).abs() > 0.002 {
                        self.battery_shown = Some(next);
                        battery_moving = true;
                    } else {
                        self.battery_shown = Some(target);
                    }
                }
                _ => self.battery_shown = Some(target),
            }
        }
        self.music.tick(self.media.playing, dt);
        // Cover art and the track list are read on worker threads.
        let music_arrived = self.music.poll();
        let at = self.players.iter().position(|m| m.player == self.media.player).unwrap_or(0);
        self.cc.players = (self.players.len(), at);
        self.cc.no_media = self.media.is_empty();
        let links = self.cc.poll_links(now);
        let cc_moving = links | {
            let data = self.bar_data();
            let ctx = cc::Ctx { config: &self.config, online: data.online, volume: data.volume, media: &self.media, clock: None, time: 0.0, wavy: self.config.theme.music_wave, press: self.media_press };
            let moving = self.cc.tick(anim_dt, &ctx, self.config.theme.animations);
            let cells = if self.cc.visible() {
                let layout = cc::layout_for(self.screen, self.theme.density.scale, &self.cc, None);
                self.cc.animate_cells(&layout, anim_dt, self.config.theme.animations)
            } else {
                false
            };
            moving || cells
        };
        let covered = {
            let active = self.wm.active_workspace();
            self.wm
                .windows()
                .iter()
                .any(|w| w.workspace == active && !w.minimized && !w.closing && !self.bubbles.has(w.id) && (w.maximized || w.fullscreen))
                // Settings fill the screen like an app on a tablet.
                || (self.config.theme.tablet_mode && self.settings.open)
        };
        // Over the recents backdrop the status bar is see-through.
        self.tablet.covered = covered && !self.tablet.recents_open;
        self.tablet.tick_anim(anim_dt, self.config.theme.animations);
        self.split_moving = self.tick_split(now, anim_dt);
        self.bubbles_moving = self.tick_bubbles(anim_dt);
        // Swipe up and pause on the handle: recents (also while the finger
        // rests and sends no motion).
        if self.config.theme.tablet_mode
            && self.tablet.tick_gesture(now, self.theme.density.scale) == crate::tablet::GestureOutcome::OpenRecents
            && !self.cc.open
        {
            self.open_recents();
        }
        if self.config.theme.tablet_mode && (self.tablet.recents_open || self.tablet.recent_t() > 0.001) {
            let entries = self.recent_entries().0;
            let style = self.config.theme.recents_style;
            let scale = self.theme.density.scale;
            self.recents_moving = self.recents.tick(style, &entries, now, anim_dt, scale, self.config.theme.animations);
        } else {
            self.recents_moving = false;
            self.recent_thumbs.clear();
        }
        // The accelerometer runs while it can matter: auto-rotate, or the
        // rotate suggestion in tablet mode.
        self.autorotate.sync(self.config.output.auto_rotate || self.config.theme.tablet_mode);
        leafy_browser::set_bounce(self.config.input.bounce);
        self.fx.sync(&self.config.fx);
        if !leafy_core::login::on() && self.themesync.tick(&self.theme, &self.config.browser, self.config.theme.smoothing, now) {
            // Running kitties re-read their config.
            self.pending_actions.push(Action::Spawn("pkill -USR1 -x kitty".into()));
        }
        if let Some(o) = self.autorotate.poll() {
            let (auto, offer, current) = (self.config.output.auto_rotate, self.config.theme.tablet_mode, self.config.output.rotation);
            if let Some(rotation) = self.autorotate.on_orientation(o, auto, offer, current, now) {
                // The compositor sees the new rotation and lays out again.
                self.config.output.rotation = rotation;
            }
        }
        if let Some(cmd) = crate::display::take_command() {
            self.pending_actions.push(Action::Spawn(cmd));
        }
        for cmd in crate::sysstate::take_commands() {
            self.pending_actions.push(Action::Spawn(cmd));
        }
        // Tablet sheet: the notifications go with it; it turns back into
        // the popover once gone (or out of tablet mode).
        if self.cc.sheet {
            if !self.cc.open {
                self.calendar.open = false;
            }
            if !self.cc.visible() || !self.config.theme.tablet_mode {
                self.cc.sheet = false;
                self.cc.set_short(false);
                self.cc.pull = None;
                self.calendar.attached = None;
                self.calendar.open = false;
            }
        }
        let addons_said = self.tick_addons(now);
        let desk_moved = self.tick_desk(now) | addons_said;
        // Tablet home: the icons, and the dock (the taskbar) stays up.
        let home = self.tablet_home();
        if self.config.theme.tablet_mode {
            let scale = self.theme.density.scale;
            self.home.locked = self.config.theme.home_locked;
            self.home.tick(now, anim_dt, home, self.config.theme.animations, scale);
        }
        if home && (self.home.picker.is_some() || self.home.editing) {
            // The widget picker, or the bar of editing: the dock steps aside.
            if self.tablet.taskbar_open {
                self.tablet.hide_taskbar();
            }
            self.home_dock = true;
        } else if home {
            if !self.tablet.taskbar_open {
                self.apps.warm();
            }
            self.tablet.show_taskbar(now);
            self.home_dock = true;
        } else if std::mem::take(&mut self.home_dock) && self.tablet.gesture.is_none() {
            self.tablet.hide_taskbar();
        }
        if self.tablet.taskbar_open && (crate::taskbar::should_stash(self.tablet.taskbar_at, now) || !self.config.theme.tablet_mode) {
            self.tablet.hide_taskbar();
        }
        if self.config.theme.tablet_mode && self.launcher.open {
            if self.start_look().is_none() {
                self.drawer.tick(now, anim_dt, self.theme.density.scale);
            }
            // The long-press menu offers to pin or to unpin.
            if let Some(app) = self.drawer.menu.as_ref().map(|m| m.app) {
                let docked = self.dock_pinned(app);
                if let Some(m) = self.drawer.menu.as_mut() {
                    m.docked = docked;
                }
            }
        }
        if self.launcher.open && self.start_look().is_some() {
            let out = self.start_menu.tick(now, anim_dt, self.config.theme.animations, self.theme.density.scale, &self.apps);
            if let crate::startmenu::Out::Menu(app, x, y) = out {
                self.open_icon_menu(app, x, y);
            }
        }
        self.osk.tick(now, anim_dt, self.config.theme.animations);
        for out in self.osk.take_out() {
            // Locked: the keyboard types the password, never into an app.
            if self.lock.open {
                match out {
                    crate::osk::Out::Text(s) => s.chars().for_each(|c| self.lock.push_char(c)),
                    crate::osk::Out::Key(crate::osk::KEY_BACKSPACE) => self.lock.backspace(),
                    crate::osk::Out::Key(crate::osk::KEY_ENTER) => self.lock.submit(),
                    crate::osk::Out::Key(_) => {}
                    crate::osk::Out::Hide => self.osk_hide(),
                }
                continue;
            }
            if self.auth.open {
                match out {
                    crate::osk::Out::Text(s) => s.chars().for_each(|c| self.auth.push_char(c)),
                    crate::osk::Out::Key(crate::osk::KEY_BACKSPACE) => self.auth.backspace(),
                    crate::osk::Out::Key(crate::osk::KEY_ENTER) => self.auth.submit(),
                    crate::osk::Out::Key(_) => {}
                    crate::osk::Out::Hide => self.osk_hide(),
                }
                continue;
            }
            if self.launcher.open {
                match out {
                    crate::osk::Out::Text(s) => s.chars().for_each(|c| self.start_key(Some(c), false, false)),
                    crate::osk::Out::Key(crate::osk::KEY_BACKSPACE) => self.start_key(None, true, false),
                    crate::osk::Out::Key(crate::osk::KEY_ENTER) => {
                        if self.start_menu.is_naming() {
                            self.start_key(None, false, true);
                        } else if let Some(app) = self.start_choice() {
                            self.start_out(crate::startmenu::Out::Launch(app));
                        }
                    }
                    crate::osk::Out::Key(_) => {}
                    crate::osk::Out::Hide => self.osk_hide(),
                }
                continue;
            }
            if self.home.naming.is_some() {
                match out {
                    crate::osk::Out::Text(s) => s.chars().for_each(|c| {
                        self.home.key(0, Some(c));
                    }),
                    crate::osk::Out::Key(crate::osk::KEY_BACKSPACE) => drop(self.home.key(0xff08, None)),
                    crate::osk::Out::Key(_) => {
                        self.home.key(0xff0d, None);
                        self.osk_hide();
                    }
                    crate::osk::Out::Hide => self.osk_hide(),
                }
                continue;
            }
            match out {
                crate::osk::Out::Text(s) => self.pending_actions.push(Action::OskText(s)),
                crate::osk::Out::Key(k) => self.pending_actions.push(Action::OskKey(k)),
                crate::osk::Out::Hide => self.osk_hide(),
            }
        }
        // Decor press/drag watchdog (QML 20 s press) + compact collapse.
        self.decor.tick(now);
        self.decor.px = self.config.output.scale.max(0.5);
        let decor_screen = if self.screen.is_empty() { self.full_screen() } else { self.screen };
        self.decor.tick_frames(&self.wm, decor_screen, self.theme.density.scale, anim_dt, self.config.theme.animations);
        self.decor.glide = if self.config.theme.animations { self.config.window_glide } else { 0.0 };
        let bounds = self.desktop_bounds();
        self.decor.tick_glides(&mut self.wm, bounds, anim_dt);
        // PAM's verdict on a submitted lock-screen password (worker thread).
        let was_locked = self.lock.open;
        let attempts = self.lock.attempts;
        let lock_changed = self.lock.poll();
        if self.lock.open {
            let clock = format!("{:02}:{:02}", self.dt.hour, self.dt.minute);
            if self.lock.tick(&clock, &self.config.login, self.osk.open) {
                self.pending_actions.push(Action::Spawn(power::PowerAction::Suspend.command().into()));
            }
            // greetd starts the session when we are gone.
            if self.lock.login.as_ref().and_then(|l| l.leaving).is_some_and(|t| t.elapsed() > Duration::from_millis(550)) {
                self.pending_actions.push(Action::Quit);
            }
        }
        if self.lock.attempts > attempts {
            self.sfx("error");
        }
        // Charger: only once the battery has reported (not at start).
        let status = self.modules.snapshot(sources::BATTERY).and_then(|s| s.get("status").map(|st| st.trim().eq_ignore_ascii_case("discharging")));
        if let Some(on_battery) = status {
            if let Some(was) = self.on_battery_was.replace(on_battery) {
                if was != on_battery {
                    self.sfx(if on_battery { "charger_unplug" } else { "charger_plug" });
                }
            }
        }
        let timer_moved = self.tick_timer(now);
        self.warn_battery(status.unwrap_or(false));
        self.tick_saver(status);
        self.wm.keep(&self.config.on_top, &self.config.everywhere);
        let tiles_moved = self.arrange_tiles();
        // Woke from sleep: the boot clock ran ahead of the monotonic one
        // (which stands still while suspended). The wall clock would also
        // jump when NTP sets it. Asked once a second at most.
        if self.wake_check.is_none_or(|(mono, _)| now.duration_since(mono) >= Duration::from_secs(1)) {
            let boot = boottime();
            if let Some((mono, was)) = self.wake_check.replace((now, boot)) {
                let slept = boot.saturating_sub(was).saturating_sub(now.duration_since(mono));
                if slept > Duration::from_secs(3) {
                    self.sfx("wake");
                }
            }
        }
        if was_locked && !self.lock.open {
            // Another picture may be chosen until the next time.
            self.icon_cache.forget_plain();
        }
        if was_locked && !self.lock.open && self.osk.open {
            // Unlocked: the keyboard that typed the password goes away.
            self.osk_hide();
        }

        // Decoded icons (a few MB) are released ten minutes after the launcher
        // closes and reload in the background. The app index itself stays: it
        // is well under a megabyte, and dropping it forced a synchronous
        // rescan of every .desktop file on the next dock paint — a hitch
        // about a minute after each use of the launcher.
        if !self.launcher.open {
            if let Some(closed) = self.launcher.closed_at {
                if now.saturating_duration_since(closed) >= Duration::from_secs(600) {
                    self.icon_cache.clear();
                    self.launcher.results.clear();
                    self.launcher.closed_at = None;
                }
            }
        }
        let target = if self.launcher.open { 1.0 } else { 0.0 };
        // Large sheet: the slow spatial token reads calm on the way in; the
        // way out is the quicker default token (exits should not linger).
        // `anim_dt` is clamped, so one long frame (first icons, a cold cache)
        // pauses the motion instead of jumping it ahead.
        if animate {
            self.launcher.open_spring.set_target(target);
            let token = if self.launcher.open { tokens::SPATIAL_SLOW } else { tokens::SPATIAL_DEFAULT };
            self.launcher.open_spring.update(Spring::token(token), anim_dt);
        } else {
            self.launcher.open_spring.reset_to(target);
        }
        self.search_out &= !self.overlay_open();
        if animate {
            self.search_slide.set_target(self.search_out as u8 as f32);
            self.search_slide.update(Spring::token(tokens::SPATIAL_DEFAULT), anim_dt);
        } else {
            self.search_slide.reset_to(self.search_out as u8 as f32);
        }
        let search_target = if self.search_panel.open { 1.0 } else { 0.0 };
        if animate {
            self.search_panel.spring.set_target(search_target);
            self.search_panel
                .spring
                .update(Spring::token(tokens::SPATIAL_DEFAULT), anim_dt);
        } else {
            self.search_panel.spring.reset_to(search_target);
        }
        // Window open/close/minimize springs. The compositor reads the result
        // through `Window::transform`; no per-window timers exist.
        self.wm.animations = self.config.theme.animations;
        // The row cascades outlive the panel spring, so keep repainting until
        // the last row has landed. This is what removes the visible hitch at
        // the end of the open animation.
        let row_cascade = |opened: Option<Instant>| {
            opened.is_some_and(|t| now.saturating_duration_since(t) < Duration::from_millis(1200))
        };
        let mut moving = desk_moved | self.launcher.open_spring.is_moving()
            || self.search_panel.spring.is_moving()
            || row_cascade(self.launcher.opened_at)
            || self.launcher.folder_morph.is_some_and(|m| m.moving(now))
            || self.tray.morph.is_some_and(|m| m.moving(now))
            || self.tray.menu_moving()
            || self.tray_open != self.tray.was_open
            || row_cascade(self.search_panel.opened_at)
            || cc_moving
            || timer_moved
            || battery_moving
            || seg_moving
            || ws_moving
            || dock_moving
            || icons_arrived
            || music_arrived
            || lock_changed
            || tiles_moved;
        if self.config.theme.animations {
            moving |= self.wm.animate(anim_dt);
        }

        // The card goes away after its time; the notification stays in the
        // list until dismissed (Glitter tracked notifications).
        if self.toast.as_ref().is_some_and(|t| t.press.is_none() && t.until.is_some_and(|u| now >= u)) {
            let gone = self.toast.as_ref().is_some_and(|t| t.leaving.is_some_and(|l| now.saturating_duration_since(l) > Duration::from_millis(350)));
            if gone || !animate {
                self.toast = None;
            } else if let Some(t) = self.toast.as_mut() {
                t.leaving.get_or_insert(now);
            }
        } else if let Some(t) = self.toast.as_mut() {
            t.leaving = None;
        }
        // Clock popup and power menu: Glitter `Pop` motion; the list rows
        // fling, slide and morph their corners.
        {
            let layout = self.calendar_layout();
            let ids = self.calendar_ids(&layout);
            let list = self.calendar.tick(anim_dt, &ids, &layout, animate);
            moving |= list.moving;
            for id in list.gone {
                self.close_notification(id, crate::notify::CLOSED_DISMISSED);
            }
            if list.cleared {
                self.clear_notifications();
            }
            let scale = self.theme.density.scale;
            moving |= self.power.tick(anim_dt, self.screen, scale, animate);
            moving |= self.clip_panel.tick(anim_dt, self.screen, scale, animate);
            moving |= self.tick_console(now, anim_dt, animate);
            moving |= self.media_pop.tick(anim_dt, &self.media, animate);
        }
        moving |= self.media_press.tick(anim_dt, animate);
        if self.osd.as_mut().is_some_and(|o| !o.tick(now, anim_dt, animate)) {
            self.osd = None;
        }
        if let Some((sym, at)) = self.media_hold.filter(|h| now >= h.1) {
            self.media_hold = Some((sym, at.max(now - MEDIA_REPEAT) + MEDIA_REPEAT));
            if let Some(key) = crate::osd::media_key(sym) {
                self.press_media_key(key);
            }
        }

        // The dock is measured from its tile count at layout time. When an
        // app that is not pinned opens or closes (or the app index changes),
        // lay the bars out again; before, the new tiles spilled out of the
        // dock body until the next resize.
        self.sync_signs();
        let song = self.song_measure();
        if self.dock_changed() || self.ctl_changed() || song != self.song_laid_out {
            self.song_laid_out = song;
            self.relayout_all();
            moving = true;
        }

        // The song's name on the bar: the last one is kept while it leaves.
        if self.media.title != self.song_title.0 {
            let old = std::mem::replace(&mut self.song_title, (self.media.title.clone(), self.media.artist.clone()));
            self.song_was = (!old.0.is_empty()).then_some((old.0, old.1, now));
        }
        if self.song_was.as_ref().is_some_and(|w| now.saturating_duration_since(w.2) < SONG_SWAP * 2) {
            moving = true;
        }
        for bar in &mut self.bars {
            // (A dock moves its own tiles; the status bar is Android's.)
            if bar.spec.role != Role::Dock && !bar.resolved.placements.iter().any(|p| p.kind == "dock") {
                moving |= bar.fx.tick(&bar.resolved.placements, bar.spec.edge.is_vertical(), bar.spec.gap, anim_dt, animate);
            }
        }

        // Maximized windows fill what `max_area_of` says, however they got
        // there (a button, a double click, the top edge, a changed bar).
        if !self.config.theme.tablet_mode {
            let maxed: Vec<(WindowId, Rect)> = self.wm.windows().iter().filter(|w| w.maximized && !w.fullscreen && !w.minimized && !w.closing).map(|w| (w.id, w.rect)).collect();
            for (id, now) in maxed {
                let want = self.max_area_of(id);
                let off = (now.x - want.x).abs().max((now.y - want.y).abs()).max((now.w - want.w).abs()).max((now.h - want.h).abs());
                if off > 0.5 && !want.is_empty() {
                    self.wm.set_maximized(id, true, want);
                    moving = true;
                }
            }
        }

        // Autohide: overlap mode hides only while a window touches the bar
        // (KDE's dodge-windows), timeout mode after the pointer has been away.
        // A fullscreen window takes the whole screen: every bar slides away,
        // whatever its own setting, and comes back when it ends.
        let windows = self.window_footprints();
        let fullscreen = self.fullscreen_active();
        for bar in &mut self.bars {
            if self.bared.open {
                // Edited: every bar stays in sight.
                bar.hidden = false;
            } else if fullscreen {
                bar.hidden = true;
            } else if !bar.spec.autohide {
                bar.hidden = false;
            } else {
                // A dock dodges windows only: with an empty desktop it must stay
                // visible even though the pointer is somewhere in the middle.
                // Compare against the *resting* rect: using the slidden rect made
                // a hidden bar look uncovered and pop back in immediately.
                let rect = bar.resolved.rect;
                if bar.spec.role == Role::Dock {
                    // …and the pointer at its edge (or on it) brings it back,
                    // as Glitter's dock hot zone did.
                    bar.hidden = !bar.hover && windows.iter().any(|w| !w.intersection(rect).is_empty());
                } else if !bar.hover {
                    if bar.spec.autohide_overlap {
                        bar.hidden = windows.iter().any(|w| !w.intersection(rect).is_empty());
                    } else if bar.spec.autohide_timeout_ms > 0 {
                        if let Some(left) = bar.left_at {
                            bar.hidden = now.saturating_duration_since(left)
                                >= Duration::from_millis(bar.spec.autohide_timeout_ms as u64);
                        }
                    }
                } else {
                    bar.hidden = false;
                }
            }
            let target = if bar.hidden { 1.0 } else { 0.0 };
            bar.hide.set_target(target);
            bar.hide.update(Spring::token(tokens::SPATIAL_DEFAULT), anim_dt);
            bar.hide_offset = bar.hide.position
                * hide_travel(&bar.spec);
            moving |= bar.hide.is_moving();
        }
        moving
    }

    /// A window is fullscreen on the active workspace: bars and dock
    /// get out of its way.
    pub fn fullscreen_active(&self) -> bool {
        let active = self.wm.active_workspace();
        self.wm
            .windows()
            .iter()
            .any(|w| w.fullscreen && w.workspace == active && !w.minimized && !w.closing)
    }

    /// What the visible windows cover, frames included: a floating window's
    /// title bar and border count, so a bar dodges it before the client area
    /// touches it. Windows on other workspaces and minimized ones cover nothing.
    fn window_footprints(&self) -> Vec<Rect> {
        let (border, mut bar) = self.frame_metrics();
        if self.decor.bare {
            bar = border;
        }
        let active = self.wm.active_workspace();
        self.wm
            .windows()
            .iter()
            .filter(|w| w.workspace == active && !w.minimized && !w.closing && !w.rect.is_empty())
            .map(|w| {
                if w.maximized || w.fullscreen {
                    w.rect
                } else {
                    Rect::new(
                        w.rect.x - border,
                        w.rect.y - bar,
                        w.rect.w + 2.0 * border,
                        w.rect.h + bar + border,
                    )
                }
            })
            .collect()
    }

    /// Running on battery (the battery module reports "Discharging").
    pub fn on_battery(&self) -> bool {
        self.modules
            .snapshot(sources::BATTERY)
            .and_then(|s| s.get("status"))
            .is_some_and(|status| status.trim().eq_ignore_ascii_case("discharging"))
    }

    /// The wallpaper cannot be seen: a window covers the whole work area
    /// (maximized or fullscreen on the active workspace) and is not glass.
    pub fn wallpaper_covered(&self) -> bool {
        let glass = self.theme.window_backdrops && self.config.decor.window_blur && self.theme.glass_coverage() < 0.97;
        if glass { self.fullscreen_active() } else { self.window_over_all() }
    }

    fn window_over_all(&self) -> bool {
        let work = self.work;
        if work.is_empty() {
            return false;
        }
        let active = self.wm.active_workspace();
        self.wm.windows().iter().any(|w| {
            w.workspace == active
                && !w.minimized
                && !w.closing
                && (w.fullscreen || {
                    // (A maximized one keeps a gap and its title bar.)
                    let r = w.rect;
                    let seen = (r.right().min(work.right()) - r.x.max(work.x)).max(0.0) * (r.bottom().min(work.bottom()) - r.y.max(work.y)).max(0.0);
                    seen >= work.w * work.h * 0.86
                })
        })
    }

    /// How often the animated wallpaper needs a new frame, or `None` while it
    /// is still (a photo, the solid effect, or covered by a window). Both
    /// backends pace the drift with this; before, the procedural wallpaper
    /// redrew the whole screen 60 times a second even on battery and behind
    /// a maximized window, because nobody filled in the pacing context.
    pub fn wallpaper_interval(&self) -> Option<Duration> {
        use leafy_core::wallpaper::{frame_interval, resolve_image, Motion, PacingContext, PacingPolicy};
        let picture = resolve_image(&self.config.wallpaper_image);
        let film = picture.as_deref().is_some_and(leafy_core::wallpaper::is_film);
        // Through a window's glass it needs no more frames than the glass.
        let most = match self.config.decor.glass_fps {
            n if n > 0 && self.window_over_all() => n.min(30),
            _ => 30,
        };
        // Nobody at the keyboard: half as many frames do for a slow drift.
        let most = if self.unattended { most.min(15) } else { most };
        let still = self.config.saver.on && self.config.saver.still && !self.wall_pending;
        let motion = if still {
            Motion::Idle
        } else if self.wall_pending || (self.wall_live() && self.wall_busy()) {
            Motion::Active { max_fps: most }
        } else if film && self.wall_live() {
            Motion::Active { max_fps: most.min(24) }
        } else if picture.is_some() {
            Motion::Idle
        } else {
            self.config.wallpaper.motion()
        };
        let ctx = PacingContext {
            visible: !self.wallpaper_covered(),
            fullscreen_app: self.fullscreen_active(),
            on_battery: self.on_battery(),
            battery_saver: false,
        };
        frame_interval(motion, &ctx, &PacingPolicy::default())
    }

    /// The wallpaper may move now: it can be seen, animations are on, and the
    /// machine is plugged in (or the user wants effects anyway).
    pub fn wall_live(&self) -> bool {
        self.config.theme.animations
            && !self.lock.open
            && !self.fullscreen_active()
            && !self.wallpaper_covered()
            && (self.config.wall.on_battery || !self.on_battery())
    }

    /// Something in it moves by itself, pointer or not.
    fn wall_busy(&self) -> bool {
        use leafy_core::wallfx;
        let w = &self.config.wall;
        let sound = crate::walls::listens(w) && self.media.playing;
        self.wall_moving || sound || wallfx::look_moves(&w.look) || wallfx::sways(&w.fx) || (!wallfx::drawn(&w.fx).is_empty() && !wallfx::still(&w.fx))
    }

    /// The effects to draw over the wallpaper now.
    pub fn wall_fx(&self) -> Vec<&'static str> {
        if self.wall_live() {
            leafy_core::wallfx::drawn(&self.config.wall.fx)
        } else {
            Vec::new()
        }
    }

    fn tick_wall(&mut self, dt: f32) {
        let w = &self.config.wall;
        if !crate::walls::WallMotion::used(w) {
            self.wall_motion = Default::default();
            self.wall_moving = false;
            return;
        }
        if !self.wall_live() {
            self.wall_moving = false;
            return;
        }
        let s = self.work;
        let (px, py) = self.pointer.unwrap_or((s.x + s.w * 0.5, s.y + s.h * 0.5));
        let at = (((px - s.x) / s.w.max(1.0)).clamp(0.0, 1.0), ((py - s.y) / s.h.max(1.0)).clamp(0.0, 1.0));
        let sound = (crate::walls::listens(w) && self.media.playing).then(leafy_core::audio::levels).flatten();
        // The speed slider's default is one.
        self.wall_motion.run(dt.min(0.5) * self.config.wallpaper.speed / 0.35);
        self.wall_moving = self.wall_motion.tick(&self.config.wall, at, sound, dt.min(0.1));
    }

    /// Advance the workspace-pill springs (one per workspace; the active one
    /// is the target 1). Returns `true` while any is still moving.
    fn tick_workspace_fx(&mut self, dt: f32, animate: bool) -> bool {
        let count = self.wm.workspace_count() as usize;
        let active = self.wm.active_workspace() as usize;
        if self.ws_fx.len() != count {
            self.ws_fx = (1..=count)
                .map(|ws| SpringState::at(if ws == active { 1.0 } else { 0.0 }))
                .collect();
        }
        let mut moving = false;
        for (i, state) in self.ws_fx.iter_mut().enumerate() {
            let target = if i + 1 == active { 1.0 } else { 0.0 };
            if animate {
                state.set_target(target);
                state.update(Spring::token(tokens::SPATIAL_DEFAULT), dt);
            } else {
                state.reset_to(target);
            }
            moving |= state.is_moving();
        }
        moving
    }

    /// True while something is moving *because of the user* or is about to
    /// settle: a spring in flight, a panel opening, a window appearing, icons
    /// arriving. The compositor renders every vblank while this holds. Things
    /// that merely run on their own clock (a playing track, a toast waiting to
    /// expire) are `is_ambient` and get a slower cadence instead.
    pub fn is_animating(&self) -> bool {
        if self.toast.as_ref().is_some_and(|t| t.press.is_some() || t.entering(Instant::now())) {
            return true;
        }
        if self.shot.is_animating(Instant::now()) {
            return true;
        }
        if self.launcher.open_spring.is_moving()
            || (self.config.theme.tablet_mode && self.home.is_moving())
            || self.recents_moving
            || self.split_moving
            || self.bubbles_moving
            || self.split.is_pressed()
            || self.desk.is_busy()
            || self.dock_drag.is_moving()
            || (self.desk.is_pressed() && self.decor.coarse)
            || self.deskw.is_pressed()
            || self.toys.is_moving()
            || self.osk.is_moving()
            || self.decor.frames_moving()
            || self.bars.iter().any(|b| b.fx.is_moving())
            || self.song_was.as_ref().is_some_and(|w| w.2.elapsed() < SONG_SWAP)
            || (self.launcher.open && (self.drawer.is_moving() || self.start_menu.is_moving()))
            || self.autorotate.is_moving(Instant::now())
            || self.search_panel.spring.is_moving()
            || self.cc.is_moving()
            || self.calendar.is_moving()
            || self.power.is_moving()
            || self.clip_panel.is_moving()
            || self.console.is_moving()
            || (self.console.open && self.library.is_scanning())
            || self.media_pop.is_moving()
            || self.icon_menu.as_ref().is_some_and(|m| m.opened.elapsed() < Duration::from_millis(250))
            || self.osd.as_ref().is_some_and(|o| o.is_moving())
            || self.search_slide.is_moving()
            || (self.search_slide.position > 0.5) != self.search_out
            || (self.search_panel.open && (self.file_due.is_some() || self.file_busy || self.rates_wait))
            || self.media_hold.is_some()
            || self.lock.is_checking()
            || self.lock.is_animating()
            || self.auth.is_animating()
        {
            return true;
        }
        let now = Instant::now();
        if self
            .launcher
            .opened_at
            .is_some_and(|t| now.duration_since(t) < Duration::from_millis(1200))
            || self
                .search_panel
                .opened_at
                .is_some_and(|t| now.duration_since(t) < Duration::from_millis(1200))
        {
            return true;
        }
        if self.bars.iter().any(|b| b.hide.is_moving()) {
            return true;
        }
        if self
            .wm
            .windows()
            .iter()
            .any(|w| w.appear.is_moving() || w.shrink.is_moving())
        {
            return true;
        }
        if self.icon_cache.loading()
            || self.seg_fx.is_moving()
            || self.dock_fx.is_moving()
            || self.ws_fx.iter().any(|s| s.is_moving())
        {
            return true;
        }
        if self.music.open && ((self.music.wave_amp - if self.media.playing { 1.0 } else { 0.0 }).abs() > 0.002 || self.music.scrubbing) {
            return true;
        }
        if self.tablet.gesture.is_some() || self.tablet.recents_open || self.tablet.is_moving() {
            return true;
        }
        false
    }

    /// True while content changes on its own clock rather than in response to
    /// the user: a playing track's progress bar and visualizer, a toast or
    /// volume OSD waiting to expire. These need new frames, but not one per
    /// vblank — the compositor draws them every `AMBIENT_INTERVAL` (about
    /// 30 fps), which roughly halves the GPU/CPU cost of listening to music
    /// compared with treating the visualizer like a spring.
    pub fn is_ambient(&self) -> bool {
        self.media.playing || crate::addons::lively() || self.toast.is_some() || self.osd.is_some() || (self.console.is_ambient() && self.config.theme.animations)
    }

    /// Whether an ambient frame would show anything new. A song alone moves
    /// only the four strokes in the bar: no frame while they stand where they
    /// are, or while no bar with them is to be seen (a fullscreen film).
    pub fn ambient_due(&self) -> bool {
        if self.toast.is_some() || self.osd.is_some() || (self.console.is_ambient() && self.config.theme.animations) {
            return true;
        }
        if !self.media.playing {
            return false;
        }
        if self.config.theme.tablet_mode || self.music.open || self.cc.open || self.calendar.open || self.console.open || self.lock.open || self.media_pop.visible() || self.cc.is_moving() {
            return true;
        }
        let active = self.wm.active_workspace();
        if self.wm.windows().iter().any(|w| w.fullscreen && !w.minimized && w.workspace == active) && self.screens.len() < 2 {
            return false;
        }
        let shown = |kinds: &[&str]| self.bars.iter().filter(|b| b.hide.position < 0.98).any(|b| b.spec.widgets().any(|w| kinds.contains(&w.kind.as_str())));
        if shown(&["visualizer"]) {
            return true;
        }
        if shown(&["lyrics"]) && self.song_art.sings() && lyric_mark(self.song_art.lyrics(), self.song_art.clock(), if self.config.saver.on { 10.0 } else { 60.0 }) != self.lyric_shown.get() {
            return true;
        }
        (shown(&["music", "media"]) || shown(&["lyrics"]) && !self.song_art.sings()) && leafy_core::audio::levels().is_none_or(|l| strokes(&l) != self.strokes_shown.get())
    }

    /// Button press/release edge for `Seg` press feedback. The compositor
    /// calls this on both edges; `click` stays the activation path.
    pub fn pointer_button(&mut self, x: f32, y: f32, pressed: bool) {
        self.btn_held = pressed;
        // What the control centre holds is its own to let go of, whatever
        // waits under it (an open folder of the Home screen took it once).
        if !pressed && self.cc.open && self.cc.drag != cc::Drag::None {
            self.pointer = Some((x, y));
            self.cc_release(x, y);
            return;
        }
        if !pressed {
            self.lock.drop_it();
            if let Some(osd) = &mut self.osd {
                osd.drag = false;
            }
            self.search_edge(x, y);
        }
        self.pointer = Some((x, y));
        if self.shot.picking {
            if self.shot.color {
                // The picker (its hint) is gone from the next frame on.
                if !pressed {
                    self.shot.cancel();
                    self.pending_actions.push(Action::PickColor { x, y });
                }
            } else if pressed {
                self.shot.press(x, y);
            } else if let Some(region) = self.shot.release(x, y) {
                // The picker is gone from the next frame on.
                self.pending_actions.push(Action::Screenshot { region: Some(region), delay_ms: 60 });
            }
            return;
        }
        if !pressed && self.clip_panel.is_pressed() {
            let action = match self.clip_panel.release(x, y, Instant::now()) {
                // (The page stays for the next one.)
                Some((_, Some(emoji))) => Some(Action::Insert(emoji)),
                Some((hit, None)) => self.clip_panel_act(hit),
                None => None,
            };
            self.pending_actions.extend(action);
            return;
        }
        if !pressed && self.osk.pressing(-1) {
            self.osk.release(-1, x, y, Instant::now());
            return;
        }
        if !pressed && self.console.is_pressed() {
            self.console.release();
            return;
        }
        if !pressed && self.toys.is_held() {
            self.toys.let_go(self.toy_at.elapsed().as_secs_f32());
            // Only touched: a flick.
            if self.toy_tap {
                self.toys.tap(crate::toys::Toy::Spinner, 0);
            }
            return;
        }
        if !pressed && self.deskw.is_pressed() {
            if let Some(i) = self.deskw.release() {
                let hit = crate::homewidgets::hit(self.deskw.items[i].kind, self.deskw.rect(i), self.theme.density.scale, x, y);
                let action = self.widget_tap(hit);
                self.pending_actions.extend(action);
            }
            return;
        }
        if !pressed && self.desk.is_pressed() {
            self.desk.release(x, y);
            return;
        }
        if !pressed && self.bubbles.is_dragging() {
            let (work, scale) = (self.work_area(), self.theme.density.scale);
            if let Some(id) = self.bubbles.release(x, y, work, scale) {
                self.pending_actions.push(Action::CloseWindow(id));
            }
            return;
        }
        if !pressed && self.split.is_pressed() {
            if let Some(alone) = self.split.release(Instant::now()) {
                self.end_split(Some(alone));
            }
            return;
        }
        if !pressed && self.recents.is_pressed() {
            let style = self.config.theme.recents_style;
            let event = self.recents.release(style, x, y, Instant::now(), self.theme.density.scale);
            self.recents_event(event);
            return;
        }
        if !pressed && self.start_menu.is_pressed() {
            if let Some(look) = self.start_look() {
                let out = self.start_menu.release(x, y, Instant::now(), look, self.config.theme.tablet_mode, &self.apps, self.theme.density.scale);
                self.start_out(out);
            }
            return;
        }
        if !pressed && self.drawer.press.is_some() {
            let event = self.drawer.release(x, y, Instant::now(), self.theme.density.scale);
            match self.drawer_event(event) {
                Some(Action::Handled) | Some(Action::CloseLauncher) | None => {}
                Some(action) => self.pending_actions.push(action),
            }
            return;
        }
        if !pressed && self.config.theme.tablet_mode && self.home.is_active() {
            self.tablet.home_swipe = None;
            let event = self.home.release(x, y, self.theme.density.scale);
            self.home_event(event);
            return;
        }
        if !pressed && self.tablet.home_swipe.take().is_some() {
            return;
        }
        if let Some((sx, sy)) = self.tablet.shade_pull {
            if let Some(v) = (!pressed).then(|| self.cc.pull.take()).flatten() {
                // Let go: on past a third, else back up.
                self.tablet.shade_pull = None;
                if v < 0.33 {
                    self.cc.close();
                    self.calendar.open = false;
                }
                return;
            }
            if !pressed {
                self.tablet.shade_pull = None;
                let slop = 8.0 * self.theme.density.scale;
                if (x - sx).abs() < slop * 2.0 && (y - sy).abs() < slop * 2.0 {
                    self.open_shade(sx);
                }
            }
            return;
        }
        if self.tablet.back.is_some() {
            if !pressed {
                if let Some(b) = self.tablet.back.as_mut() {
                    b.update(x, y, self.theme.density.scale);
                }
                if self.tablet.end_back() {
                    self.back_pressed();
                }
            }
            return;
        }
        if self.toast_button(x, y, pressed) {
            return;
        }
        if self.calendar_button(x, y, pressed) {
            return;
        }
        if !pressed && self.bared.drag.is_some() {
            let scale = self.theme.density.scale;
            let live = live_bars(&self.bars, &self.config, &self.focus_monitor);
            let over = bared::build(&self.config, &self.bared, self.screen, scale).panel.contains(x, y);
            if self.bared.release(&mut self.config, &live, self.screen, over, scale) {
                self.settings_changed();
            }
            return;
        }
        if !pressed {
            self.seg_pressed = None;
            self.dock_pressed = None;
            if let Some((app, order)) = self.dock_drag.release() {
                match order {
                    Some(order) => self.keep_dock_order(&order, app),
                    None => {
                        if let Some(action) = self.dock_open(app) {
                            self.pending_actions.push(action);
                        }
                    }
                }
                return;
            }
            self.cc_release(x, y);
            if let Some(frac) = self.media_pop.scrub.take() {
                if self.media.length > 0.0 {
                    self.media.position = frac as f64 * self.media.length;
                    self.media.progress = frac;
                    self.pending_actions.push(Action::Spawn(seek_command(self.media.position)));
                }
            }
            if self.music.scrubbing {
                self.music.scrubbing = false;
                if self.media.length > 0.0 {
                    let frac = self.music.scrub_value;
                    self.media.position = frac as f64 * self.media.length;
                    self.media.progress = frac;
                    self.pending_actions.push(Action::Spawn(seek_command(frac as f64 * self.media.length)));
                }
            }
            // Decor release edges act on the window model (close/min/max).
            // Presses are consumed in `click`; releases never forward a
            // click to the client because the backend only forwards on
            // `click()` returning None on the press edge.
            let scale = self.theme.density.scale;
            let screen = self.screen;
            if self.config.theme.tablet_mode && self.tablet.gesture.is_some() {
                let _ = screen;
                let has_windows = self.wm.active_windows().any(|w| !w.minimized && !w.closing);
                let up = self.tablet.gesture.as_ref().is_some_and(|g| g.start_y - y > 24.0 * scale);
                let mut outcome = self.tablet.on_release(x, y, Instant::now(), scale, has_windows);
                // Over the shade the swipe only puts the shade away.
                if self.cc.open || self.calendar.open {
                    if up {
                        self.cc.close();
                        self.calendar.open = false;
                    }
                    outcome = crate::tablet::GestureOutcome::None;
                }
                if outcome == crate::tablet::GestureOutcome::Taskbar {
                    self.tablet.show_taskbar(Instant::now());
                } else {
                    // The finger came back down, or went on to home or
                    // recents: the taskbar it raised stashes again.
                    self.tablet.hide_taskbar();
                }
                match outcome {
                    crate::tablet::GestureOutcome::Home => self.go_home(),
                    crate::tablet::GestureOutcome::OpenRecents => self.open_recents(),
                    crate::tablet::GestureOutcome::OpenLauncher => { self.open_launcher(); }
                    crate::tablet::GestureOutcome::QuickSwitch(previous) => self.quick_switch(previous),
                    crate::tablet::GestureOutcome::Taskbar | crate::tablet::GestureOutcome::None => {}
                }
                return;
            }
            if let Some(rel) = self.decor.pointer_release(&mut self.wm, screen, x, y, scale, Instant::now()) {
                use crate::decor::ReleaseAction;
                match rel {
                    ReleaseAction::Close(id) => { self.pending_actions.push(Action::CloseWindow(id)); }
                    ReleaseAction::Minimize(id) => { self.wm.set_minimized(id, true); }
                    // The work area of the screen the window is on.
                    ReleaseAction::Maximize(id) => { let work = self.work_area_of(id); self.wm.toggle_maximize(id, work); }
                    ReleaseAction::Consumed | ReleaseAction::DragEnded => {}
                }
            }
            return;
        }
        self.seg_pressed = self.seg_at(x, y);
        self.dock_pressed = self.dock_tile_at(x, y);
    }

    /// The dock tile (or the dock's Start button) under (x, y).
    fn dock_tile_at(&self, x: f32, y: f32) -> Option<String> {
        if self.tray_open {
            return self
                .hits
                .iter()
                .rev()
                .find(|h| matches!(h.action, HitAction::TrayIcon(_) | HitAction::TrayMenu(_) | HitAction::TrayBack) && h.rect.contains(x, y))
                .map(|h| h.id.clone());
        }
        if self.overlay_open() {
            return None;
        }
        self.hits
            .iter()
            .rev()
            .find(|h| {
                let tile = matches!(h.action, HitAction::App(_) | HitAction::WinCtl(..))
                    || (h.id == "launcher" && h.action == HitAction::Launcher);
                tile && h.rect.contains(x, y)
            })
            .map(|h| h.id.clone())
    }

    /// The `[keys]` binding for Super + `keysym`, run. `None` when nothing
    /// is bound (the built-in Super shortcuts then apply).
    /// A free window goes, or grows, a step by the keys.
    fn nudge(&mut self, dir: leafy_core::state::Direction, resize: bool) {
        use leafy_core::state::Direction as To;
        const STEP: f32 = 48.0;
        let Some(w) = self.wm.focused().and_then(|id| self.wm.window(id)).filter(|w| !w.maximized && !w.fullscreen) else { return };
        let (id, mut r, work) = (w.id, w.rect, self.work_area_of(w.id));
        let (dx, dy) = match dir {
            To::Left => (-STEP, 0.0),
            To::Right => (STEP, 0.0),
            To::Up => (0.0, -STEP),
            To::Down => (0.0, STEP),
        };
        if resize {
            (r.w, r.h) = ((r.w + dx).clamp(200.0, work.w.max(200.0)), (r.h + dy).clamp(120.0, work.h.max(120.0)));
        } else {
            (r.x, r.y) = (r.x + dx, r.y + dy);
        }
        let (_, bar) = self.frame_metrics();
        r.x = r.x.clamp(work.x, (work.right() - r.w).max(work.x));
        r.y = r.y.clamp(work.y + bar, (work.bottom() - r.h).max(work.y + bar));
        self.wm.set_rect(id, r);
    }

    /// `own`: a shortcut of `[keys]`, otherwise a built-in one.
    fn run_binding(&mut self, keysym: u32, own: bool) -> Option<Key> {
        use leafy_core::keys::{key_name, Chord};
        let base = self.base_key.filter(|b| key_name(*b).is_some()).unwrap_or(keysym);
        let held = Chord { sup: self.meta_down, ctrl: self.ctrl_down, alt: self.chord_alt, shift: self.shift_held, key: key_name(base)? };
        let digit = held.key.parse::<u8>().ok().filter(|d| (1..=9).contains(d));
        let is = |chord: &str| Chord::parse(chord).is_some_and(|c| c.is(&held));
        let action = if own {
            self.config.keys.iter().find(|b| is(&b.chord)).map(|b| b.action.trim().to_string())?
        } else {
            leafy_core::keys::BUILT_IN.iter().find(|b| is(b.0)).map(|b| b.1.to_string())?
        };
        self.meta_chord |= held.sup;
        let (verb, arg) = action.split_once(':').map_or((action.as_str(), ""), |(v, a)| (v, a.trim()));
        Some(match verb.trim() {
            "spawn" if !arg.is_empty() => {
                self.close_launcher();
                Key::Run(Action::Spawn(apps::bound_command(arg)))
            }
            "desktop" => {
                self.show_desktop();
                Key::Handled
            }
            "launcher" => {
                if self.launcher.open {
                    self.close_launcher();
                    Key::Run(Action::CloseLauncher)
                } else {
                    self.open_launcher();
                    Key::Run(Action::ToggleLauncher)
                }
            }
            "search" => {
                if self.search_panel.open { self.close_search() } else { self.open_search() }
                Key::Handled
            }
            "close" => Key::Run(Action::CloseFocused),
            "focus" if matches!(arg, "first" | "last") => {
                self.wm.focus_end(arg == "last");
                Key::Handled
            }
            way @ ("focus" | "move" | "resize" | "stack") => {
                use leafy_core::state::Direction;
                let dir = match arg {
                    "left" => Direction::Left,
                    "right" => Direction::Right,
                    "up" => Direction::Up,
                    "down" => Direction::Down,
                    _ => return None,
                };
                let done = match way {
                    "focus" => {
                        self.wm.focus_direction(dir);
                        true
                    },
                    "move" => self.wm.move_tile(dir),
                    "resize" => self.wm.resize_tile(dir),
                    _ => {
                        self.wm.stack_tile(dir);
                        true
                    }
                };
                if !done {
                    self.nudge(dir, way == "resize");
                }
                Key::Handled
            }
            "float" => {
                if let Some(id) = self.wm.focused() {
                    self.wm.toggle_float(id);
                }
                Key::Handled
            }
            "split" => {
                self.wm.turn_split();
                Key::Handled
            }
            "width" => {
                self.wm.next_width();
                Key::Handled
            }
            "center" => {
                self.wm.center_column();
                Key::Handled
            }
            "layout" => {
                self.config.window_mode = match self.config.window_mode {
                    WindowMode::Floating => WindowMode::Tiling,
                    WindowMode::Tiling => WindowMode::Scrolling,
                    WindowMode::Scrolling => WindowMode::Floating,
                };
                self.settings_changed();
                Key::Handled
            }
            "fullscreen" => {
                if let Some(id) = self.wm.focused() {
                    let on = self.wm.window(id).is_some_and(|w| !w.fullscreen);
                    let screen = self.screen_of(id);
                    self.wm.set_fullscreen(id, on, screen);
                }
                Key::Handled
            }
            "send" => {
                let ws = arg.parse::<u8>().ok().or(digit)?;
                if let Some(id) = self.wm.focused().filter(|_| ws <= self.wm.workspace_count()) {
                    self.wm.move_to_workspace(id, ws);
                    self.wm.focus(id);
                }
                Key::Handled
            }
            // Taken off: the key is the app's again, with Super nobody's.
            "none" => if held.sup { Key::Handled } else { Key::Unhandled },
            "do" if !arg.is_empty() => {
                self.run_step(leafy_core::automation::Step::act(arg));
                Key::Handled
            }
            "clips" => {
                self.toggle_clips();
                Key::Handled
            }
            "emoji" => {
                self.toggle_emoji();
                Key::Handled
            }
            "console" => {
                self.toggle_console();
                Key::Handled
            }
            "monitor" => {
                self.launch_app("monitor", None);
                Key::Handled
            }
            "area" => {
                self.shot.start_picking();
                Key::Handled
            }
            "maximize" | "minimize" => {
                if let Some(id) = self.wm.focused() {
                    if verb.trim() == "minimize" {
                        self.wm.set_minimized(id, true);
                    } else if self.wm.window(id).is_some_and(|w| w.maximized || w.fullscreen) || !self.wm.fill_column() {
                        let work = self.work_area_of(id);
                        self.wm.toggle_maximize(id, work);
                    }
                }
                Key::Handled
            }
            "workspace" => {
                let step = |by| crate::scroll::next_workspace(self.wm.active_workspace(), self.wm.workspace_count(), by);
                let ws = match arg {
                    "next" => step(1),
                    "prev" => step(-1),
                    _ => arg.parse::<u8>().ok().or(digit)?,
                };
                self.wm.switch_workspace(ws);
                Key::Run(Action::Workspace(ws))
            }
            "lock" => {
                self.lock.lock();
                Key::Handled
            }
            "power" => {
                self.power.open = !self.power.open;
                Key::Handled
            }
            "settings" => {
                self.open_settings();
                Key::Handled
            }
            "files" => {
                self.open_files(None);
                Key::Handled
            }
            "cc" | "control-center" => {
                if self.cc.open { self.cc.open = false } else { self.open_cc() }
                Key::Handled
            }
            _ => return None,
        })
    }

    /// Press and release on the heads-up card (Glitter Toast.qml): tap runs
    /// the default action or hides it, a sideways swipe dismisses, an upward
    /// one hides it. Returns `true` when the card took the event.
    fn toast_button(&mut self, x: f32, y: f32, pressed: bool) -> bool {
        if self.overlay_open() || self.lock.open {
            return false;
        }
        let Some(t) = self.toast.as_mut() else { return false };
        if pressed {
            if t.rect.contains(x, y) {
                t.press = Some((x, y));
                t.drag = (0.0, 0.0);
                return true;
            }
            return false;
        }
        let Some(from) = t.press.take() else { return false };
        let id = t.id;
        let drag = std::mem::take(&mut t.drag);
        if let Some(key) = t.buttons.iter().find(|(r, _)| r.contains(from.0, from.1) && r.contains(x, y)).map(|b| b.1.clone()) {
            self.invoke_notification(id, &key);
            return true;
        }
        let has_default = self.notifications.iter().any(|n| n.id == id && n.has_default_action());
        match crate::notify::release_kind(drag, has_default) {
            crate::notify::ToastRelease::Dismiss => self.close_notification(id, crate::notify::CLOSED_DISMISSED),
            crate::notify::ToastRelease::Hide => self.toast = None,
            crate::notify::ToastRelease::Activate => self.invoke_notification(id, "default"),
            crate::notify::ToastRelease::Cancel => {}
        }
        true
    }

    /// The clock popup's layout for the notifications it shows now.
    fn calendar_layout(&self) -> calendar::Layout {
        let shown = self.notifications.len().min(self.config.theme.notif_max.max(1) as usize);
        calendar::layout_in(self.screen, self.theme.density.scale, shown, self.calendar.attached)
    }

    /// Ids of the rows in `layout`, newest first.
    fn calendar_ids(&self, layout: &calendar::Layout) -> Vec<u32> {
        self.notifications.iter().rev().take(layout.rows.len()).map(|n| n.id).collect()
    }

    /// Press/release on a notification row: a tap runs it, a sideways
    /// swipe dismisses it (Glitter `nrow` DragHandler).
    fn calendar_button(&mut self, x: f32, y: f32, pressed: bool) -> bool {
        if !self.calendar.open {
            return false;
        }
        if !pressed {
            self.calendar.clear_pressed = false;
        }
        if pressed {
            let layout = self.calendar_layout();
            self.calendar.clear_pressed = calendar::hit(&layout, x, y) == calendar::CalHit::Clear;
            if let calendar::CalHit::Row(i) = calendar::hit(&layout, x, y) {
                if let Some(&id) = self.calendar_ids(&layout).get(i) {
                    self.calendar.list.press_row(id, x);
                    return self.calendar.list.press.is_some();
                }
            }
            return false;
        }
        if self.calendar.list.press.is_none() {
            return false;
        }
        if let crate::notify::RowRelease::Activate(id) = self.calendar.list.release() {
            if self.notifications.iter().any(|n| n.id == id && n.has_default_action()) {
                self.invoke_notification(id, "default");
            } else {
                self.close_notification(id, crate::notify::CLOSED_DISMISSED);
            }
        }
        true
    }

    /// The game in front, if the window with the focus is one: from the
    /// games' menu, from Steam or Wine, or full screen with no menu entry.
    pub fn game_in_front(&self) -> Option<(leafy_core::state::WindowId, String)> {
        let active = self.wm.active_workspace();
        let w = self.wm.focused().and_then(|id| self.wm.windows().iter().find(|w| w.id == id)).filter(|w| w.is_visible(active))?;
        let entry = self.apps.entries.iter().find(|e| entry_matches(e, &w.app_id));
        let id = w.app_id.to_lowercase();
        let game = entry.is_some_and(|e| apps::AppCategory::of(&e.categories) == apps::AppCategory::Games)
            || id.starts_with("steam_app_")
            || id.starts_with("minecraft")
            || id == "gamescope"
            || id.ends_with(".exe")
            || (w.fullscreen && entry.is_none());
        let name = entry.map(|e| e.name.clone()).unwrap_or_else(|| if w.title.is_empty() { w.app_id.clone() } else { w.title.clone() });
        game.then_some((w.id, name))
    }

    fn console_cats(&mut self) -> Vec<crate::console::Cat> {
        self.apps.ensure_scanned();
        let (wifi, _) = self.cc_ctx_online_volume();
        let m = &self.media;
        crate::console::build(&crate::console::Facts {
            game: self.console.game.as_ref().map(|g| g.1.as_str()),
            apps: &self.apps,
            library: &self.library.games,
            song: (!m.title.is_empty()).then_some((m.title.as_str(), m.artist.as_str(), m.playing)),
            volume: self.shown_volume().clamp(0.0, 1.0),
            brightness: crate::display::brightness(),
            wifi,
            bluetooth: self.cc.bt_on,
            dnd: self.config.theme.dnd,
            night: self.config.output.night_light,
            ultra: self.config.ultra.is_some(),
            pad_mouse: self.config.theme.gamepad,
            pad_pause: self.config.theme.pad_pause,
            shape: self.console.shape,
        })
    }

    pub fn toggle_console(&mut self) {
        if self.console.open {
            self.close_console();
        } else {
            self.open_console();
        }
    }

    pub fn open_console(&mut self) {
        if self.lock.open || self.auth.open || self.console.open {
            return;
        }
        // It covers everything: nothing else stays open under it.
        self.alt_tab.cancel();
        self.close_launcher();
        self.close_search();
        self.cc.open = false;
        self.power.open = false;
        self.calendar.open = false;
        self.tray_open = false;
        self.media_pop.close();
        self.icon_menu = None;
        self.close_recents(None);
        self.apps.ensure_scanned();
        self.apps.refresh_if_stale(APP_INDEX_MAX_AGE);
        self.console.game = self.game_in_front();
        self.console.frozen = false;
        if let Some((id, _)) = self.console.game.as_ref().filter(|_| self.config.theme.pad_pause) {
            self.pending_actions.push(Action::Freeze(*id));
        }
        let shape = crate::console::Shape::parse(&self.config.theme.pad_layout);
        self.console.shape = shape;
        self.library.scan(&self.config.theme.rom_dir);
        let cats = self.console_cats();
        self.console.show(shape, cats);
        self.console.refreshed = Some(Instant::now());
    }

    pub fn close_console(&mut self) {
        if self.console.open {
            self.console.close();
            // Always, whatever was or was not stopped.
            self.pending_actions.push(Action::Thaw);
        }
    }

    fn tick_console(&mut self, now: Instant, dt: f32, animate: bool) -> bool {
        // The lock screen and the password question come first.
        if self.console.open && (self.lock.open || self.auth.open) {
            self.close_console();
        }
        let mut changed = self.library.poll() && self.console.open;
        if self.console.open && (changed || self.console.refreshed.is_none_or(|t| now.saturating_duration_since(t) >= Duration::from_millis(700))) && !self.console.is_pressed() {
            self.console.refreshed = Some(now);
            // The game may have ended meanwhile.
            if self.console.game.as_ref().is_some_and(|(id, _)| !self.wm.windows().iter().any(|w| w.id == *id && !w.closing)) {
                self.console.game = None;
                self.console.frozen = false;
            }
            let cats = self.console_cats();
            changed |= self.console.refresh(cats);
        }
        let was = self.console.visible();
        let moving = self.console.tick(now, dt, animate);
        if was && !self.console.visible() {
            self.icon_cache.forget_big();
        }
        moving || changed
    }

    /// The pad on the console screen (`Nav` and the buttons).
    pub fn console_pad(&mut self, button: crate::gamepad::Button) -> Option<Action> {
        use crate::gamepad::Button as B;
        let event = match button {
            B::A => self.console.ok(Instant::now()),
            B::B | B::Start => self.console.back(),
            B::Lb | B::Lt => {
                self.console.step_cat(-1);
                return None;
            }
            B::Rb | B::Rt => {
                self.console.step_cat(1);
                return None;
            }
            B::Y => crate::console::Event::NextLayout,
            _ => return None,
        };
        self.console_event(event)
    }

    pub fn console_nav(&mut self, dir: crate::gamepad::Dir) -> Option<Action> {
        let event = self.console.nav(dir);
        self.console_event(event)
    }

    fn console_event(&mut self, event: crate::console::Event) -> Option<Action> {
        use crate::console::{Act, Event, Shape, LAYOUTS};
        // What was just changed must not jump back from older readings.
        self.console.refreshed = Some(Instant::now());
        match event {
            Event::None => None,
            Event::Close => {
                self.close_console();
                None
            }
            Event::Set(kind, v) => {
                if kind == cc::Kind::Vol {
                    self.volume_hint = Some((v, Instant::now() + Duration::from_millis(1500)));
                }
                self.cc_apply_slider(kind, v);
                None
            }
            Event::NextLayout | Event::Run(Act::Layout) => {
                let i = Shape::ALL.iter().position(|s| *s == self.console.shape).unwrap_or(0);
                let next = (i + 1) % LAYOUTS.len();
                self.config.theme.pad_layout = LAYOUTS[next].0.into();
                self.console.set_shape(Shape::ALL[next]);
                self.settings_changed();
                let cats = self.console_cats();
                self.console.refresh(cats);
                None
            }
            Event::Run(act) => match act {
                Act::Return => {
                    self.close_console();
                    None
                }
                Act::Shot => {
                    self.close_console();
                    Some(Action::Screenshot { region: None, delay_ms: 450 })
                }
                Act::EndGame => {
                    let game = self.console.game.take();
                    self.close_console();
                    // After `Thaw`: a stopped program cannot close.
                    if let Some((id, _)) = game {
                        self.pending_actions.push(Action::CloseWindow(id));
                    }
                    None
                }
                Act::App(i) => {
                    let cmd = apps::launch_command(self.apps.entries.get(i)?, apps::terminal_exec());
                    self.close_console();
                    Some(Action::Spawn(cmd))
                }
                Act::Start(cmd) => {
                    self.close_console();
                    Some(Action::Spawn(cmd))
                }
                Act::Own(name) => {
                    self.close_console();
                    self.launch_app(name, None);
                    None
                }
                Act::Toggle(kind) => {
                    self.cc_press(kind);
                    self.console.refreshed = Some(Instant::now() - Duration::from_millis(400));
                    None
                }
                Act::PadMouse => {
                    self.config.theme.gamepad = !self.config.theme.gamepad;
                    self.console_setting()
                }
                Act::PadPause => {
                    self.config.theme.pad_pause = !self.config.theme.pad_pause;
                    self.console_setting()
                }
                Act::Player(what) => {
                    self.pending_actions.push(Action::Spawn(format!("playerctl {what}")));
                    None
                }
                Act::Power(action) => {
                    self.close_console();
                    self.run_power(action)
                }
                Act::Layout | Act::Slider(_) => None,
            },
        }
    }

    fn console_setting(&mut self) -> Option<Action> {
        self.settings_changed();
        let cats = self.console_cats();
        self.console.refresh(cats);
        None
    }

    /// Carry out a power action (power menu, search).
    fn run_power(&mut self, action: power::PowerAction) -> Option<Action> {
        match action {
            power::PowerAction::Lock => {
                self.lock.lock();
                None
            }
            power::PowerAction::Logout => Some(Action::Quit),
            _ => {
                if action == power::PowerAction::Suspend && self.sleep_playing() {
                    return None;
                }
                if action == power::PowerAction::Suspend {
                    // Wake up to a locked session, as Glitter did.
                    self.lock.lock();
                }
                let cmd = action.command();
                let sound = match action {
                    power::PowerAction::Suspend => "sleep",
                    _ => "shutdown",
                };
                (!cmd.is_empty()).then(|| Action::Spawn(self.after_sfx(sound, cmd)))
            }
        }
    }

    /// The interactive bar segment under (x, y), by geometry from the last
    /// paint. Nothing reacts while an overlay covers the bars.
    fn seg_at(&self, x: f32, y: f32) -> Option<String> {
        if self.overlay_open() {
            return None;
        }
        self.seg_rects
            .iter()
            .rev()
            .find(|(_, r)| r.contains(x, y))
            .map(|(id, _)| id.clone())
    }

    fn search_place(&self) -> search::Place {
        // Clear of the bars that show, reserving room or not.
        let mut work = self.work_area();
        let s = self.screen;
        for r in self.bars.iter().map(|b| (b.spec.edge, b.drawn_rect())).filter(|(_, r)| s.contains(r.x + r.w * 0.5, r.y + r.h * 0.5)) {
            let (x, y, right, bottom) = (work.x, work.y, work.right(), work.bottom());
            let (x, y, right, bottom) = match r {
                (Edge::Top, r) => (x, y.max(r.bottom()), right, bottom),
                (Edge::Bottom, r) => (x, y, right, bottom.min(r.y)),
                (Edge::Left, r) => (x.max(r.right()), y, right, bottom),
                (Edge::Right, r) => (x, y, right.min(r.x), bottom),
            };
            work = Rect::new(x, y, right - x, bottom - y);
        }
        let mut place = search::Place::new(&self.config.search_edge, &self.config.search_at, work);
        place.from = if self.search_panel.bar { crate::pop::anchor(crate::pop::Pop::Search).map(|a| a.chip) } else { None };
        place
    }

    /// How many results fit on this screen.
    fn search_rows(&self) -> usize {
        search::layout_for(self.screen, self.theme.density.scale, 1.0, self.search_place()).rows
    }

    /// The pointer at the search's edge pulls its handle out.
    fn search_edge(&mut self, x: f32, y: f32) {
        let calm = !self.btn_held && !self.shot.picking && !self.config.theme.tablet_mode && !self.overlay_open() && !self.fullscreen_active() && !self.decor.has_press();
        self.search_out = calm && self.search_place().calls(self.screen, self.theme.density.scale, self.search_out, x, y);
    }

    /// The handle, when it is there to be clicked.
    fn search_handle_at(&self, x: f32, y: f32) -> bool {
        self.search_out && !self.overlay_open() && self.search_place().handle(self.theme.density.scale).contains(x, y)
    }

    fn hot_corner(&mut self, x: f32, y: f32) {
        let s = self.screen;
        let (l, r) = (x >= s.x && x < s.x + 2.0, x >= s.right() - 2.0 && x <= s.right());
        let (t, b) = (y >= s.y && y < s.y + 2.0, y >= s.bottom() - 2.0 && y <= s.bottom());
        let at = [l && t, r && t, l && b, r && b].iter().position(|c| *c);
        let was = std::mem::replace(&mut self.in_corner, at);
        let Some(at) = at.filter(|_| was != at) else { return };
        if  self.btn_held || self.shot.picking || self.lock.open || self.auth.open || self.config.theme.tablet_mode {
            return;
        }
        match self.config.hot_corners[at].as_str() {
            "start" if self.launcher.open => self.close_launcher(),
            "start" => self.open_launcher(),
            "search" if self.search_panel.open => self.close_search(),
            "search" => self.open_search(),
            "desktop" => self.show_desktop(),
            "lock" => self.lock.lock(),
            "cc" if self.cc.open => self.cc.open = false,
            "cc" => self.open_cc(),
            "wallpapers" => self.launch_app("walls", None),
            "console" => self.toggle_console(),
            "cmd" if !self.config.hot_command.is_empty() => self.pending_actions.push(Action::Spawn(self.config.hot_command.clone())),
            _ => {}
        }
    }

    /// Something was copied: to the front of the history.
    pub fn clip_copied(&mut self, text: String) {
        if text.trim().is_empty() {
            return;
        }
        let due = self.clip_panel.paste.take_if(|p| p.0 == text || p.1.elapsed() > Duration::from_secs(3)).filter(|p| p.0 == text);
        if due.is_some() {
            self.pending_actions.push(Action::Paste);
        }
        // (An emoji that had to go this way is no text to remember.)
        if due.is_some_and(|p| p.2) {
            return;
        }
        self.clips.retain(|c| *c != text);
        self.clips.insert(0, text);
        self.clips.truncate(CLIPS);
        self.arrange_clips();
    }

    fn arrange_clips(&mut self) {
        if self.clip_panel.open {
            self.clip_panel.arrange(&self.clips, &self.text, self.screen, self.theme.density.scale);
        }
    }

    fn toggle_clip_panel(&mut self, tab: crate::clipboard::Tab) {
        if self.clip_panel.open {
            if self.clip_panel.tab == tab {
                return self.clip_panel.close();
            }
            self.clip_panel.turn(tab);
            return self.arrange_clips();
        }
        self.tray_open = false;
        self.alt_tab.cancel();
        self.calendar.open = false;
        self.power.open = false;
        self.cc.open = false;
        self.media_pop.close();
        if self.search_panel.open {
            self.close_search();
        }
        if self.launcher.open {
            self.close_launcher();
        }
        let at = self.pointer.filter(|p| !self.config.theme.tablet_mode && self.screen.contains(p.0, p.1));
        self.clip_panel.show(tab, at);
        self.arrange_clips();
    }

    /// What was copied (Super+V).
    pub fn toggle_clips(&mut self) {
        self.toggle_clip_panel(crate::clipboard::Tab::Clips);
    }

    /// Every emoji (Super+.).
    pub fn toggle_emoji(&mut self) {
        self.toggle_clip_panel(crate::clipboard::Tab::Emoji);
    }

    /// A note goes back to the clipboard and into the app.
    fn take_clip(&mut self, i: usize) -> Option<Action> {
        let text = self.clips.get(i)?.clone();
        self.clip_panel.close();
        Some(self.copy_and_paste(text, false))
    }

    /// `passing`: not to be remembered among what was copied.
    pub fn copy_and_paste(&mut self, text: String, passing: bool) -> Action {
        let copy = format!("printf %s {} | wl-copy", leafy_core::proc::quote(&text));
        self.clip_panel.paste = Some((text, Instant::now(), passing));
        Action::Spawn(copy)
    }

    fn clip_panel_act(&mut self, hit: crate::clipboard::Hit) -> Option<Action> {
        use crate::clipboard::Hit;
        match hit {
            Hit::Tab(tab) => self.clip_panel.turn(tab),
            Hit::Kind(i) => {
                self.clip_panel.query.clear();
                self.clip_panel.emoji.pick(i);
            }
            Hit::Clear => self.clips.clear(),
            Hit::Drop(i) if i < self.clips.len() => drop(self.clips.remove(i)),
            Hit::Note(i) => return self.take_clip(i),
            _ => {}
        }
        self.arrange_clips();
        None
    }

    fn clip_panel_key(&mut self, keysym: u32, typed: Option<char>) -> Key {
        use crate::clipboard::Tab;
        const ESCAPE: u32 = 0xff1b;
        const BACKSPACE: u32 = 0xff08;
        const RETURN: u32 = 0xff0d;
        const KP_ENTER: u32 = 0xff8d;
        const TAB: u32 = 0xff09;
        const LEFT: u32 = 0xff51;
        const UP: u32 = 0xff52;
        const RIGHT: u32 = 0xff53;
        const DOWN: u32 = 0xff54;
        let (screen, scale) = (self.screen, self.theme.density.scale);
        let p = &mut self.clip_panel;
        match keysym {
            ESCAPE => p.close(),
            UP => p.step(0, -1, screen, scale),
            DOWN => p.step(0, 1, screen, scale),
            LEFT => p.step(-1, 0, screen, scale),
            RIGHT => p.step(1, 0, screen, scale),
            TAB => {
                p.turn(if p.tab == Tab::Clips { Tab::Emoji } else { Tab::Clips });
                self.arrange_clips();
            }
            RETURN | KP_ENTER if p.tab == Tab::Emoji => {
                if let Some(e) = p.emoji.take_marked() {
                    p.close();
                    return Key::Run(Action::Insert(e));
                }
            }
            RETURN | KP_ENTER => {
                if let Some(a) = p.chosen().and_then(|i| self.take_clip(i)) {
                    return Key::Run(a);
                }
            }
            0xffff if p.tab == Tab::Clips => {
                if let Some(i) = p.chosen() {
                    return self.clip_panel_act(crate::clipboard::Hit::Drop(i)).map_or(Key::Handled, Key::Run);
                }
            }
            _ => {
                match typed {
                    _ if keysym == BACKSPACE => drop(p.query.pop()),
                    Some(c) if !c.is_control() => p.query.push(c),
                    _ => return Key::Handled,
                }
                if p.tab == Tab::Emoji {
                    let q = p.query.clone();
                    p.emoji.find(&q);
                }
                self.arrange_clips();
            }
        }
        Key::Handled
    }

    /// What the automations look at, once a second.
    fn tick_automation(&mut self, now: Instant) {
        let (ssid, bt) = self.automation.links(now, &self.config.auto);
        let is = crate::auto::State {
            minute: self.dt.hour as u32 * 60 + self.dt.minute as u32,
            weekday: self.dt.weekday as u32,
            on_battery: self.on_battery_was,
            battery: self.modules.snapshot(sources::BATTERY).and_then(|s| s.get("capacity").and_then(|c| c.trim().parse().ok())),
            open: running_apps(&self.wm),
            ssid,
            bt,
            music: self.media.playing,
            dnd: self.config.theme.dnd,
            locked: self.lock.open,
            tablet: self.config.theme.tablet_mode,
            screens: self.screens.len(),
        };
        for step in self.automation.tick(now, is, &self.config.auto) {
            self.run_step(step);
        }
    }

    /// Run the automation called `name`, or `#n` of the list.
    fn run_automation(&mut self, name: &str) -> bool {
        let at = name.strip_prefix('#').and_then(|n| n.parse::<usize>().ok()).and_then(|n| n.checked_sub(1));
        let rules = &self.config.auto.rules;
        let rule = at.and_then(|i| rules.get(i)).or_else(|| rules.iter().find(|r| r.when.kind == "tap" && r.when.arg.eq_ignore_ascii_case(name))).cloned();
        let Some(rule) = rule else { return false };
        for step in self.automation.start(&rule, Instant::now()) {
            self.run_step(step);
        }
        true
    }

    fn run_step(&mut self, step: leafy_core::automation::Step) {
        let (on, arg) = (step.on(), step.arg.as_str());
        let verb = if on { "on" } else { "off" };
        let quote = leafy_core::proc::quote;
        let mut run = |c: String| self.pending_actions.push(Action::Spawn(c));
        match step.kind {
            "dnd" | "mode" | "night" | "tablet" | "wallpaper" => {
                match step.kind {
                    "dnd" => self.config.theme.dnd = on,
                    "mode" => self.config.theme.mode = if arg == "light" { leafy_core::config::ModeSetting::Light } else { leafy_core::config::ModeSetting::Dark },
                    "night" => self.config.output.night_light = on,
                    "tablet" => self.config.theme.tablet_mode = on,
                    _ if std::path::Path::new(arg).is_file() => self.config.wallpaper_image = arg.into(),
                    _ => return,
                }
                self.settings_changed();
            }
            "volume" => run(format!("wpctl set-volume @DEFAULT_AUDIO_SINK@ {}%", step.num().min(100))),
            "brightness" => self.brightness_to(step.num().clamp(1, 100) as f32 / 100.0),
            "media" => run(format!("playerctl {arg}")),
            "wifi" => run(format!("nmcli radio wifi {verb}")),
            "bluetooth" => run(format!("bluetoothctl power {verb}")),
            "plane" => {
                let radio = if on { "off" } else { "on" };
                run(format!("nmcli radio all {radio}"));
                run(format!("bluetoothctl power {radio}"));
            }
            "saver" => self.set_saver(on),
            "open" => {
                self.apps.ensure_scanned();
                let entry = self.apps.entries.iter().find(|e| e.id.eq_ignore_ascii_case(arg)).or_else(|| self.apps.entries.iter().find(|e| entry_matches(e, arg)));
                if let Some(e) = entry {
                    self.pending_actions.push(Action::Spawn(apps::launch_command(e, apps::terminal_exec())));
                }
            }
            "close" => {
                let id = arg.to_lowercase();
                let gone: Vec<WindowId> = self.wm.windows().iter().filter(|w| !w.closing && w.app_id.to_lowercase().contains(&id)).map(|w| w.id).collect();
                self.pending_actions.extend(gone.into_iter().map(Action::CloseWindow));
            }
            "web" => {
                let url = if arg.contains("://") { arg.to_string() } else { format!("https://{arg}") };
                if url.starts_with("https://") || url.starts_with("http://") {
                    run(format!("xdg-open {}", quote(&url)));
                }
            }
            "notify" => self.notify(leafy_core::i18n::t("Automations"), arg),
            "timer" => {
                self.clock.start_timer(step.num().max(1) * 60, "", leafy_core::clock::now_ms());
                self.save_clock();
            }
            "pomodoro" => {
                self.clock.start_pomodoro(leafy_core::clock::now_ms());
                self.save_clock();
            }
            "shot" => self.pending_actions.push(Action::Screenshot { region: None, delay_ms: 0 }),
            "macro" => {
                self.pending_actions.push(Action::Macro(format!("load {arg}")));
                self.pending_actions.push(Action::Macro("play".into()));
            }
            "lock" => self.lock.lock(),
            "sleep" => run(crate::power::PowerAction::Suspend.command().into()),
            "run" if !arg.is_empty() => run(arg.to_string()),
            _ => {}
        }
    }

    /// Open the apps of the last session (`[auto] restore`).
    pub fn restore_session(&mut self) {
        if !self.config.auto.restore {
            return;
        }
        self.apps.ensure_scanned();
        for id in crate::auto::last_session() {
            let entry = self.apps.entries.iter().find(|e| e.id.eq_ignore_ascii_case(&id)).or_else(|| self.apps.entries.iter().find(|e| entry_matches(e, &id)));
            if let Some(e) = entry {
                self.pending_actions.push(Action::Spawn(apps::launch_command(e, apps::terminal_exec())));
            }
        }
    }

    /// Put every window of this desktop away, or bring back what it put away.
    pub fn show_desktop(&mut self) {
        let up: Vec<WindowId> = self.wm.active_windows().filter(|w| !w.minimized && !w.closing).map(|w| w.id).collect();
        if up.is_empty() {
            for id in std::mem::take(&mut self.put_away) {
                self.wm.set_minimized(id, false);
            }
            return;
        }
        for id in &up {
            self.wm.set_minimized(*id, true);
        }
        self.put_away = up;
    }

    pub fn pointer_move(&mut self, x: f32, y: f32) {
        if self.lock.open {
            if self.pointer.is_none_or(|p| (p.0 - x).abs() + (p.1 - y).abs() > 1.5) {
                self.lock.activity();
            }
            self.lock.drag(x, y);
        }
        self.pointer = Some((x, y));
        self.hot_corner(x, y);
        self.search_edge(x, y);
        self.shot.motion(x, y);
        self.shot.pointer_over(self.screen, self.theme.density.scale, x, y);
        // Panels open on the screen under the pointer, and stay there while
        // open (the pointer may wander to another screen meanwhile).
        if self.screens.len() > 1 && !self.overlay_open() && !self.osk.open {
            if let Some((m, _)) = self.screens.iter().find(|(_, r)| r.contains(x, y)) {
                if *m != self.focus_monitor {
                    self.focus_monitor = m.clone();
                }
            }
        }
        if self.osk.pressing(-1) {
            self.osk.motion(-1, x, y, Instant::now());
            return;
        }
        if self.osd.as_ref().is_some_and(|o| o.drag) {
            self.drag_osd(x);
            return;
        }
        if self.cc.open && self.cc.drag != cc::Drag::None {
            self.cc_drag(x, y);
            return;
        }
        let slop = if self.decor.coarse { 12.0 } else { 6.0 } * self.theme.density.scale;
        if self.dock_drag.motion(x, y, slop) {
            if self.dock_drag.lifted().is_some() {
                self.dock_pressed = None;
            }
            return;
        }
        if self.console.is_pressed() {
            let event = self.console.motion(x, y);
            if let Some(a) = self.console_event(event) {
                self.pending_actions.push(a);
            }
            return;
        }
        if self.toys.is_held() {
            if let Some((cx, cy, _)) = self.deskw.menu.filter(|i| *i < self.deskw.items.len()).map(|i| crate::toys::spinner_at(self.deskw.rect(i))) {
                let was = self.toys.angle;
                self.toys.drag(x - cx, y - cy, self.toy_at.elapsed().as_secs_f32());
                self.toy_tap &= (self.toys.angle - was).abs() < 0.03;
                self.toy_at = Instant::now();
            }
            return;
        }
        if !self.config.theme.tablet_mode && !self.deskw.items.is_empty() {
            let held = self.deskw.is_pressed();
            let over = !held && self.off_desk(x, y);
            self.deskw.motion(x, y, over);
            if held {
                return;
            }
        }
        if self.config.theme.desktop_icons && !self.config.theme.tablet_mode {
            let over = self.off_desk(x, y);
            let out = self.desk.motion(x, y, over);
            if out != crate::desk::Out::None {
                self.desk_out(out, x, y);
                return;
            }
        }
        if self.bubbles.is_dragging() {
            self.bubbles.motion(x, y);
            return;
        }
        if self.split.is_pressed() {
            let work = self.work_area();
            self.split.motion(x, y, work, self.theme.density.scale);
            return;
        }
        if self.recents.is_pressed() {
            let style = self.config.theme.recents_style;
            self.recents.motion(style, x, y, Instant::now(), self.theme.density.scale);
            return;
        }
        if self.start_menu.is_pressed() {
            if let Some(look) = self.start_look() {
                if self.start_menu.motion(x, y, Instant::now(), look, self.theme.density.scale) {
                    self.icon_menu = None;
                }
            }
            return;
        }
        if self.drawer.press.is_some() {
            self.drawer.motion(x, y, Instant::now(), self.theme.density.scale);
            return;
        }
        if self.home.menu.is_some() {
            self.tablet.home_swipe = None;
        }
        if self.config.theme.tablet_mode && self.home.is_active() && self.home.motion(x, y, self.theme.density.scale) {
            self.tablet.home_swipe = None;
            return;
        }
        if let Some((sx, sy)) = self.tablet.home_swipe {
            // Down: the shade, as from the status bar; the sheet comes along
            // under the finger.
            let scale = self.theme.density.scale;
            let slop = if self.config.theme.split_shade { crate::tablet::HOME_SWIPE_DP } else { 12.0 };
            if y - sy >= slop * scale && y - sy > (x - sx).abs() {
                self.home.press = None;
                self.tablet.home_swipe = None;
                if self.config.theme.split_shade {
                    self.open_shade(sx);
                } else {
                    self.tablet.shade_pull = Some((sx, y));
                    self.open_cc();
                    self.cc.pull = Some(0.0);
                }
                return;
            }
            if sy - y >= crate::tablet::HOME_SWIPE_DP * self.theme.density.scale {
                self.home.press = None;
                self.tablet.home_swipe = None;
                self.open_launcher();
            }
            return;
        }
        if let Some(b) = self.tablet.back.as_mut() {
            b.update(x, y, self.theme.density.scale);
            return;
        }
        if let Some((sx, sy)) = self.tablet.shade_pull {
            // Tablet: the sheet comes down under the finger.
            let scale = self.theme.density.scale;
            if self.config.theme.tablet_mode && !self.config.theme.split_shade && (self.cc.pull.is_some() || y - sy >= 8.0 * scale) {
                if self.cc.pull.is_none() {
                    self.open_cc();
                }
                let travel = cc::sheet_travel(self.screen, scale, &self.cc);
                self.cc.pull = Some(((y - sy) / travel).clamp(0.0, 1.0));
                return;
            }
            if y - sy >= crate::tablet::SHADE_PULL_DP * self.theme.density.scale {
                self.tablet.shade_pull = None;
                self.open_shade(sx);
            }
            return;
        }
        if let Some(t) = self.toast.as_mut() {
            if let Some((px, py)) = t.press {
                t.drag = (x - px, (y - py).min(0.0));
                return;
            }
        }
        if self.calendar.open {
            if self.calendar.list.drag(x) {
                return;
            }
            let layout = self.calendar_layout();
            let hit = calendar::hit(&layout, x, y);
            let hover = match hit {
                calendar::CalHit::Row(i) => self.calendar_ids(&layout).get(i).copied(),
                _ => None,
            };
            self.calendar.list.hover = hover;
            self.calendar.clear_hovered = hit == calendar::CalHit::Clear;
            if !self.calendar.clear_hovered {
                self.calendar.clear_pressed = false;
            }
        }
        if self.clip_panel.open {
            self.clip_panel.motion(self.screen, self.theme.density.scale, x, y, Instant::now());
        }
        if self.power.open {
            let layout = power::layout_for(self.screen, self.theme.density.scale);
            self.power.hover = match power::hit(&layout, x, y) {
                power::PowerHit::Action(a) => Some(a),
                _ => None,
            };
        }
        if self.bared.open && self.bared.motion(x, y, self.theme.density.scale) {
            return;
        }
        if self.media_pop.open {
            let scale = self.theme.density.scale;
            if self.media_pop.scrub.is_some() {
                self.media_pop.scrub = Some(crate::mediapop::scrub_at(self.screen, scale, x));
                return;
            }
            self.media_pop.hover = Some(crate::mediapop::hit(&crate::mediapop::layout_for(self.screen, scale), x, y));
        }
        self.dock_hover = self.dock_tile_at(x, y);
        let hover = self.seg_at(x, y);
        if hover != self.seg_hover {
            self.seg_hover = hover;
        }
        if self.music.scrubbing && self.music.open {
            let layout = self.music_layout();
            self.music.scrub_value = music::progress_pick(layout.progress, x);
            return;
        }
        // An active Decor press/drag owns the pointer until release.
        if self.decor.has_press() {
            let scale = self.theme.density.scale;
            // Windows move across every screen.
            let screen = if self.decor.is_dragging() { self.desktop_bounds() } else { self.screen };
            self.decor.pointer_move(&mut self.wm, screen, x, y, scale);
            return;
        }
        if self.config.theme.tablet_mode && self.tablet.gesture.is_some() && !self.cc.open {
            let scale = self.theme.density.scale;
            if self.tablet.on_move(x, y, Instant::now(), scale) == crate::tablet::GestureOutcome::OpenRecents {
                self.open_recents();
            } else if self.tablet.gesture_lift(scale).is_some_and(|l| l >= crate::taskbar::SHOW_DP)
                && !self.tablet.recents_open
                && self.wm.active_windows().any(|w| !w.minimized && !w.closing)
            {
                // Past 40dp the handle becomes the taskbar, live.
                if !self.tablet.taskbar_open {
                    self.apps.warm();
                }
                self.tablet.show_taskbar(Instant::now());
            }
        }
        let now = Instant::now();
        for bar in &mut self.bars {
            if !bar.spec.autohide {
                bar.hidden = false;
                bar.hover = false;
                continue;
            }
            let rect = bar.drawn_rect();
            // The reveal strip is measured from where the bar *rests*: a
            // hidden bottom/right bar is drawn off-screen, so its drawn rect
            // put the strip beyond the last pixel row and a hidden dock could
            // never be brought back with the pointer. Along the edge the
            // strip covers the bar's own span (a centred dock is not revealed
            // from a screen corner).
            let rest = bar.resolved.rect;
            let strip = 2.0;
            let along_x = x >= rest.x && x <= rest.right();
            let along_y = y >= rest.y && y <= rest.bottom();
            let near_edge = match bar.spec.edge {
                Edge::Top => along_x && y <= rest.y - bar.spec.margin.top + strip,
                Edge::Bottom => along_x && y >= rest.bottom() + bar.spec.margin.bottom - strip,
                Edge::Left => along_y && x <= rest.x - bar.spec.margin.left + strip,
                Edge::Right => along_y && x >= rest.right() + bar.spec.margin.right - strip,
            };
            let hover = rect.contains(x, y) || near_edge;
            bar.hover = hover;
            if hover {
                bar.left_at = None;
            } else if bar.left_at.is_none() {
                bar.left_at = Some(now);
            }
            // Docks never hide on pointer-leave; `tick` hides them only when
            // a window actually covers them (Glitter dodge-windows).
            if bar.spec.role == Role::Dock {
                continue;
            }
            // Overlap mode is evaluated in `tick`, where window rects are known;
            // timeout mode hides immediately once the pointer has left.
            if !hover && bar.spec.autohide_timeout_ms > 0 {
                if let Some(left) = bar.left_at {
                    bar.hidden = now.saturating_duration_since(left)
                        >= Duration::from_millis(bar.spec.autohide_timeout_ms as u64);
                }
            } else if !hover && !bar.spec.autohide_overlap {
                bar.hidden = true;
            } else if hover {
                bar.hidden = false;
            }
        }
        // Window frames under the pointer: button hover, the compact bar
        // opening, the handle's spring. Not through a bar or a panel.
        let over_shell = self.overlay_open()
            || self.lock.open
            || self.config.theme.tablet_mode
            || self.bars.iter().any(|b| !b.hidden && b.drawn_rect().contains(x, y));
        if over_shell {
            self.decor.clear_hover();
        } else {
            let scale = self.theme.density.scale;
            self.decor.pointer_move(&mut self.wm, self.screen, x, y, scale);
        }
    }

    /// Paint every bar and overlay for this output (legacy entry point: all
    /// monitors' bars). Multi-output backends should call `draw_on` with the
    /// output name so each monitor paints only its own bars — painting every
    /// bar on every output is what duplicated/clipped panels across screens.
    pub fn draw(&mut self, screen: Rect, scene: &mut Scene) {
        self.draw_on("", screen, scene);
    }

    /// Paint bars belonging to `monitor` (empty = all) plus global overlays.
    pub fn draw_on(&mut self, monitor: &str, screen: Rect, scene: &mut Scene) {
        self.draw_on_inner(monitor, screen, scene);
        if monitor.is_empty() {
            return;
        }
        // Hit lists are rebuilt per paint, and each output paints separately:
        // keep every output's latest so a click on a bar of one screen is
        // still found after another screen painted last.
        if self.bars.iter().all(|b| b.monitor == monitor) {
            self.hit_stash.clear();
            return;
        }
        self.hit_stash
            .insert(monitor.to_string(), (self.hits.clone(), self.seg_rects.clone()));
        self.hits = self.hit_stash.values().flat_map(|(h, _)| h.iter().cloned()).collect();
        self.seg_rects = self.hit_stash.values().flat_map(|(_, s)| s.iter().cloned()).collect();
    }

    fn draw_on_inner(&mut self, monitor: &str, screen: Rect, scene: &mut Scene) {
        let recent_entries = if self.config.theme.tablet_mode && (self.tablet.recents_open || self.tablet.recent_t() > 0.001) {
            self.recent_entries()
        } else {
            (Vec::new(), Vec::new())
        };
        let taskbar_items = if self.tablet.taskbar_open || self.tablet.taskbar_t() > 0.001 {
            self.taskbar_items()
        } else {
            (Vec::new(), None)
        };
        // Panels and overlays belong to one screen (see `focus_monitor`);
        // the others show their own bars and the windows' frames.
        let active = self.is_active_monitor(monitor);
        if active || self.screen.is_empty() {
            self.screen = screen;
        }
        self.hits.clear();
        self.seg_rects.clear();
        let data = self.bar_data();
        // Locked: the lock screen alone. Bars, the dock and the windows'
        // title bars are not painted under it, so not one title of the
        // session shows through its glass (on the software path glass
        // blends with what is under it).
        if self.lock.open {
            let scale = self.theme.density.scale;
            scene.squircle = self.config.glass.squircle;
            let user = self.lock.login.as_ref().map(|l| l.name().to_string()).unwrap_or_else(crate::lock::current_username);
            let extras = self.lock_extras(&data);
            if active {
                self.lock.cards = if self.lock.is_login() { Vec::new() } else { crate::lock::cards(&extras, screen, scale) };
            }
            crate::lock::paint(&mut self.lock, &user, &extras, active, screen, &self.theme, &mut self.text, &mut self.quads, scene, scale);
            // A finger types the password on the on-screen keyboard.
            if self.osk.open || self.osk.t() > 0.005 {
                let bottom = if self.config.theme.tablet_mode { screen.bottom() - crate::tablet::nav_height(scale) } else { screen.bottom() };
                self.osk.layout(screen, bottom, scale);
                self.osk.paint(&self.theme, &mut self.text, &mut self.quads, scene, scale, Instant::now());
            }
            if self.screen_off {
                scene.push_solid(screen, 0.0, Color::BLACK);
            }
            return;
        }
        let app_area = self.app_area(screen);
        let running = running_apps(&self.wm);
        let notif_apps = notification_apps(&self.notifications);
        let dnd = self.config.theme.dnd;
        let (split_shown, split_work) = (self.split_shown(), self.work_area());
        let bubble_apps: Vec<(WindowId, Option<usize>)> = self
            .bubbles
            .list
            .iter()
            .filter_map(|id| Some((*id, self.apps.entries.iter().position(|e| self.wm.window(*id).is_some_and(|w| entry_matches(e, &w.app_id))))))
            .collect();
        let search_place = self.search_place();
        let search_slide = &self.search_slide.position.clamp(0.0, 1.1);
        let Shell {
            config,
            theme,
            text,
            quads,
            bars,
            hits,
            apps,
            launcher,
            settings,
            song_art,
            song_was,
            strokes_shown,
            lyric_shown,
            split,
            bubbles,
            caps,
            clips,
            rec,
            timer,
            music,
            cc,
            calendar,
            search_panel,
            clip_panel,
            bar_taps: self_bar_taps,
            alt_tab,
            power,
            media_pop,
            tray_open,
            tray_rect,
            tray,
            files,
            notes,
            tasks,
            gallery,
            calc,
            game,
            lock,
            decor,
            wm,
            media,
            dt,
            notifications,
            toast,
            osd,
            tablet,
            drawer,
            start_menu,
            home,
            system,
            toys,
            desk,
            seg_fx,
            seg_rects,
            ws_fx,
            icon_cache: self_icon_cache,
            dock_cache,
            dock_drag,
            dock_fx,
            recents,
            recent_thumbs,
            ..
        } = self;
        let self_icon_cache = self_icon_cache;
        let self_pointer = self.pointer;
        let self_dock_hover = self.dock_hover.clone();
        // Animated workspace pills: the spring position of each workspace.
        let ws_fx_pos: Vec<f32> = data
            .workspaces
            .iter()
            .map(|(id, _, active)| {
                ws_fx
                    .get((*id as usize).saturating_sub(1))
                    .map(|s| s.position)
                    .unwrap_or(if *active { 1.0 } else { 0.0 })
            })
            .collect();
        let scale = theme.density.scale;
        let glass_cfg = config.glass;
        let time = self.started.elapsed().as_secs_f32();
        let _ = &self.started;
        scene.squircle = config.glass.squircle;
        if active && config.theme.desktop_icons && !config.theme.tablet_mode {
            desk.paint_over(theme, config.theme.icon_weight, &mut *self_icon_cache, text, scene);
        }
        // Tablet home: the icons on the wallpaper, under everything else.
        if active && config.theme.tablet_mode {
            let lang = leafy_core::i18n::current();
            let wctx = crate::homewidgets::Ctx {
                card: widget_card(config, theme),
                hour: format!("{:02}", dt.hour),
                minute: format!("{:02}", dt.minute),
                weekday: leafy_core::i18n::weekday(lang, dt.weekday, false).to_string(),
                month_long: leafy_core::i18n::month(lang, dt.month, false, false).to_string(),
                weekday_short: leafy_core::i18n::weekday(lang, dt.weekday, true).to_string(),
                day: dt.day,
                month: leafy_core::i18n::month(lang, dt.month, true, false).to_string(),
                battery: data.battery,
                charging: data.charging,
                media: (!media.title.is_empty()).then(|| (media.title.clone(), media.artist.clone(), media.playing, media.progress)),
                cover: song_art.large(),
                now: *dt,
                system: system.0,
                toys: *toys,
                press: self.media_press,
            };
            home.paint(screen, apps, &mut *self_icon_cache, theme, text, quads, scene, scale, config.theme.icon_weight, leafy_core::config::GridLook { icon: config.theme.home_icon, cols: config.theme.home_cols, rows: config.theme.home_rows, labels: config.theme.home_labels, dock: config.theme.home_dock }, &wctx);
        }
        if active && split_shown {
            split.paint(scene, text, theme, split_work, scale);
        }
        if active && config.theme.tablet_mode && !bubbles.list.is_empty() && !lock.open && !tablet.recents_open && !launcher.open {
            let entry_apps = &bubble_apps;
            let mut icon = |scene: &mut Scene, text: &mut TextEngine, rect: Rect, id: WindowId, _: &str| {
                match entry_apps.iter().find(|a| a.0 == id).and_then(|a| a.1).and_then(|i| apps.entries.get(i)) {
                    Some(app) => crate::shell::paint_app_icon(rect, app, &mut *self_icon_cache, theme, text, scene),
                    None => {
                        let bg = theme.roles.container_high.mix(theme.roles.primary, 0.22);
                        let fg = theme.roles.primary.mix(theme.roles.on_surface, 0.12);
                        scene.push_solid(rect, rect.w.min(rect.h) * 0.5, bg);
                        icons::app_tile(scene, rect, bg, first_letter("•"), text, fg);
                    }
                }
            };
            bubbles.paint(scene, text, theme, split_work, scale, self_pointer, &mut icon);
        }
        // Tablet recents under the bars: the status bar and the handle stay
        // on top of the overview, like Android's.
        if active && config.theme.tablet_mode && (tablet.recents_open || tablet.recent_t() > 0.001) {
            let (entries, entry_apps) = &recent_entries;
            let style = config.theme.recents_style;
            recents.update(style, screen, scale, entries, tablet.recent_t());
            recents.update_chips(style, screen, scale, entries, text);
            let mut icon = |scene: &mut Scene, text: &mut TextEngine, rect: Rect, id: WindowId, name: &str| {
                match entry_apps.iter().find(|a| a.0 == id).and_then(|a| a.1).and_then(|i| apps.entries.get(i)) {
                    Some(app) => crate::shell::paint_app_icon(rect, app, &mut *self_icon_cache, theme, text, scene),
                    None => {
                        let bg = theme.roles.container_high.mix(theme.roles.primary, 0.22);
                        let fg = theme.roles.primary.mix(theme.roles.on_surface, 0.12);
                        scene.push_solid(rect, rect.w.min(rect.h) * 0.5, bg);
                        icons::app_tile(scene, rect, bg, first_letter(name), text, fg);
                    }
                }
            };
            recents.paint(style, scene, text, quads, theme, screen, scale, config.theme.icon_weight, entries, &mut icon, tablet.recent_t());
            // The windows keep their see-through background in the cards
            // (the window glass, or its tint alone), so the cards overlap
            // like the windows do instead of turning solid.
            let backing = theme.roles.container.with_alpha(theme.glass_coverage());
            let glass = config.decor.window_blur.then(|| theme.panel_glass(theme.roles.container, 0.96));
            *recent_thumbs = recents.thumbs(entries, backing, glass);
        } else {
            recent_thumbs.clear();
        }

        let mut bar_starts: Vec<(usize, Rect)> = Vec::new();
        for bar in bars
            .iter()
            .filter(|b| monitor.is_empty() || b.monitor == monitor)
        {
            let rect = bar.drawn_rect();
            if rect.is_empty() {
                continue;
            }
            bar_starts.push((scene.cmds.len(), rect));
            let radius = bar.spec.radius.unwrap_or(config.theme.radius * scale);
            let status_bar = bar.spec.role == Role::Status;
            if status_bar {
                // Over a full-screen app the status bar takes the app's own
                // background, the window glass (see-through like it, not a
                // flat colour); over the wallpaper it is clear.
                let fill = tablet.status_fill();
                if fill > 0.002 {
                    paint_system_bar_bg(scene, theme, rect, fill);
                }
            }
            let offset_y = rect.y - bar.resolved.rect.y;
            let offset_x = rect.x - bar.resolved.rect.x;

            // Glitter Seg segmentation (SPEC §3.5): one glass `Seg.qml`
            // per widget, free corners 18 / touching corners 6, spacing 3,
            // shadow spread 10 offY 4, hover tint 0.07 / press tint 0.18,
            // press squash x0.955 y0.92 (spring 6/0.3). Widgets that touch
            // are one segment row; a single widget is its own segment.
            // Same material as every panel (one recipe in `panel_glass`).
            let _ = glass_cfg;
            let mut tint_glass = theme.panel_glass(theme.roles.container, 0.96);
            if let Some(c) = widgets::named_color(&bar.spec.background, theme) {
                tint_glass.tint = [c.r, c.g, c.b];
            }
            if let Some(o) = bar.spec.opacity {
                tint_glass.opacity = o;
            }
            let solid_bg = widgets::named_color(&bar.spec.background, theme).unwrap_or(theme.roles.container_high).with_alpha(bar.spec.opacity.unwrap_or(1.0));
            let vertical = bar.spec.edge.is_vertical();
            let seg_r = theme.panel_radius() * scale;
            let seg_inner = theme.inner_radius() * scale;
            let seg_spacing = 3.0 * scale;
            // Collect segments in paint order (start, center, end as laid out).
            // One `Seg.qml` per widget, except the status cluster. Glitter
            // draws Wi-Fi, volume and battery inside a single status pill
            // (spacing 12) and the old per-widget pills made the right side
            // look like a row of unrelated chips.
            let status = widgets::is_status;
            let mut segs: Vec<(String, Rect)> = Vec::new();
            let mut open: Option<(String, Rect, bool)> = None;
            // Kinds that react to the pointer; a pill made only of other
            // widgets (visualiser, text) gets no hover or press feedback.
            let interactive = |k: &str| {
                matches!(
                    k,
                    "launcher" | "power" | "clock" | "notifications" | "volume" | "network" | "battery" | "tray" | "music" | "media" | "visualizer" | "lyrics" | "workspaces"
                ) || k.starts_with("addon/") && crate::addons::item(k).is_some_and(|i| !i.tap.is_empty())
            };
            let mut interactive_ids: Vec<String> = Vec::new();
            // Where the modules are drawn this frame.
            let moving_mods = bar.fx.shown();
            let placements: Vec<crate::barfx::Shown> = moving_mods.unwrap_or_else(|| {
                bar.resolved.placements.iter().map(|p| crate::barfx::Shown { placed: p.clone(), show: 1.0, full: if vertical { p.rect.h } else { p.rect.w }, fresh: false }).collect()
            });
            // A module coming or going swells and fades about its middle.
            let come = |scene: &mut Scene, start: usize, r: Rect, show: f32| {
                if (show - 1.0).abs() > 0.002 {
                    let s = 0.55 + 0.45 * show.max(0.0);
                    scene.transform_from(start, (r.x + r.w * 0.5, r.y + r.h * 0.5), s, 0.0, 0.0);
                    scene.fade_from(start, show.clamp(0.0, 1.0));
                }
            };
            for crate::barfx::Shown { placed, .. } in &placements {
                if placed.kind == "separator" || placed.kind == "dock" || placed.kind == "spacer" {
                    continue;
                }
                // Widgets that are currently empty (no music, no visualiser)
                // must not count as neighbours, or the next pill gets the
                // small "touching" corners although nothing is beside it.
                let extent = if vertical { placed.rect.h } else { placed.rect.w };
                if extent < 4.0 * scale {
                    continue;
                }
                let mut wrect = placed.rect;
                wrect.x += offset_x;
                wrect.y += offset_y;
                if interactive(&placed.kind) {
                    // A status cluster is one pill whose id is its first widget.
                    let id = match open.as_ref() {
                        Some((id, _, true)) if status(&placed.kind) => id.clone(),
                        _ => placed.id.clone(),
                    };
                    if !interactive_ids.contains(&id) {
                        interactive_ids.push(id);
                    }
                }
                match open.as_mut() {
                    Some((_, prev, is_status)) if *is_status && status(&placed.kind) => {
                        let x = prev.x.min(wrect.x);
                        let y = prev.y.min(wrect.y);
                        let r = prev.right().max(wrect.right());
                        let b = prev.bottom().max(wrect.bottom());
                        *prev = Rect::new(x, y, r - x, b - y);
                    }
                    _ => {
                        if let Some((id, r, _)) = open.take() {
                            segs.push((id, r));
                        }
                        open = Some((
                            placed.id.clone(),
                            wrect,
                            status(&placed.kind),
                        ));
                    }
                }
            }
            if let Some((id, r, _)) = open.take() {
                segs.push((id, r));
            }
            let n_segs = segs.len();
            let item_bg = bar.spec.item_bg || bar.spec.role == Role::Dock;
            let paint_surface = |scene: &mut Scene, zn: Rect, corners: leafy_render::Corners, item_bg: bool, border: bool| {
                if item_bg {
                    match bar.spec.glass.as_str() {
                        "none" | "solid" => scene.push_solid_corners(zn, corners, solid_bg),
                        _ => scene.push_glass_corners(zn, corners, tint_glass),
                    }
                }
                // Optional ornamental border in the accent colour (off by
                // default: the old always-on pale rim made every pill look
                // double-edged).
                if border {
                    let w = bar.spec.border_px.clamp(0.5, 8.0) * scale;
                    let outer = Rect::new(zn.x - w, zn.y - w, zn.w + w * 2.0, zn.h + w * 2.0);
                    let oc = leafy_render::Corners {
                        tl: corners.tl + w,
                        tr: corners.tr + w,
                        br: corners.br + w,
                        bl: corners.bl + w,
                    };
                    scene.push_ring_corners(outer, oc, zn, corners, theme.roles.primary);
                }
            };
            // A bar that only hosts a dock (or is empty) keeps one surface.
            let has_dock_only = !bar.resolved.placements.is_empty()
                && bar.resolved.placements.iter().all(|p| p.kind == "dock" || p.kind == "separator");
            if status_bar {
                // Flat: no pills, no hover tint, no shadow.
            } else if segs.is_empty() || has_dock_only {
                // Only the dock (one wide surface) gets a drop shadow. Per
                // segment shadows overlapped into a full-width dark band that
                // read as a solid bar instead of Glitter's floating pills.
                if bar.spec.shadow {
                    scene.push_shadow_off(rect, 6.0 * scale, radius.max(6.0 * scale), Color::BLACK.with_alpha(0.28), (20.0 * scale).max(6.0));
                }
                paint_surface(scene, rect, leafy_render::Corners::uniform(radius), item_bg, bar.spec.accent_border || bar.spec.accent_bar);
            } else {
                if bar.spec.bar_bg {
                    if bar.spec.shadow {
                        scene.push_shadow_off(rect, 6.0 * scale, radius.max(6.0 * scale), Color::BLACK.with_alpha(0.22), (18.0 * scale).max(6.0));
                    }
                    match bar.spec.glass.as_str() {
                        "none" | "solid" => scene.push_solid_corners(rect, leafy_render::Corners::uniform(radius), solid_bg),
                        _ => scene.push_glass_corners(rect, leafy_render::Corners::uniform(radius), tint_glass),
                    }
                }
                if bar.spec.accent_bar {
                    paint_surface(scene, rect, leafy_render::Corners::uniform(radius), false, true);
                }
                // A segment only gets the small 6px corners on sides that
                // actually touch a neighbour (gap 3); isolated centre/end
                // segments keep all four free corners at 18.
                let touches = |i: usize, prev_side: bool| -> bool {
                    if prev_side && i == 0 {
                        return false;
                    }
                    let (a, b) = if prev_side {
                        (i - 1, i)
                    } else {
                        (i, i + 1)
                    };
                    if b >= n_segs {
                        return false;
                    }
                    let (_, za) = &segs[a];
                    let (_, zb) = &segs[b];
                    let gap = if vertical {
                        zb.y - za.bottom()
                    } else {
                        zb.x - za.right()
                    };
                    (gap - seg_spacing).abs() < 2.0 * scale
                };
                for (i, (seg_id, zr)) in segs.iter().enumerate() {
                    let seg_start = scene.cmds.len();
                    let show = placements.iter().find(|s| s.placed.id == *seg_id).map_or(1.0, |s| s.show);
                    let first = !touches(i, true);
                    let last = !touches(i, false);
                    let free_r = (zr.w.min(zr.h) * 0.5).max(seg_r);
                    // Beside one that is coming or going the corner turns with it.
                    let there = |j: Option<usize>| j.and_then(|j| segs.get(j)).and_then(|s| placements.iter().find(|p| p.placed.id == s.0)).map_or(1.0, |p| p.show.clamp(0.0, 1.0));
                    let side = |touching: bool, j: Option<usize>| if touching { free_r + (seg_inner.min(free_r) - free_r) * there(j) } else { free_r };
                    let (a, b) = (side(!first, i.checked_sub(1)), side(!last, Some(i + 1)));
                    let corners = if vertical { leafy_render::Corners { tl: a, tr: a, br: b, bl: b } } else { leafy_render::Corners { tl: a, bl: a, tr: b, br: b } };
                    // Seg press squash (0.955 / 0.92) around the segment centre
                    // + accent tint 0.07 hover / 0.18 pressed — all driven by
                    // springs (`SegFx`), so hover fades in and a click squashes
                    // and rebounds instead of snapping.
                    if interactive_ids.contains(seg_id) {
                        seg_rects.push((seg_id.clone(), *zr));
                    }
                    let fx = seg_fx.get(seg_id);
                    let (sx, sy) = fx.scale();
                    let tint_alpha = fx.tint();
                    let pill = if (sx - 1.0).abs() > 1e-4 || (sy - 1.0).abs() > 1e-4 {
                        let cx = zr.x + zr.w * 0.5;
                        let cy = zr.y + zr.h * 0.5;
                        let (w, h) = (zr.w * sx, zr.h * sy);
                        Rect::new(cx - w * 0.5, cy - h * 0.5, w, h)
                    } else {
                        *zr
                    };
                    // Each window's buttons are a pill of their own.
                    let split = !vertical && data.ctl.len() > 1 && placements.iter().any(|p| p.placed.id == *seg_id && p.placed.kind == "winctl");
                    let parts: Vec<(Rect, leafy_render::Corners)> = if split {
                        let n = data.ctl.len();
                        winctl_pills(pill, n, scale)
                            .enumerate()
                            .map(|(k, r)| {
                                let (l, e) = (if k == 0 { a } else { free_r }, if k + 1 == n { b } else { free_r });
                                (r, leafy_render::Corners { tl: l, bl: l, tr: e, br: e })
                            })
                            .collect()
                    } else {
                        vec![(pill, corners)]
                    };
                    for (pill, corners) in parts {
                    // An element may have a plate of its own, or none.
                    match bar.spec.widgets().find(|w| w.id == *seg_id).and_then(|w| w.get("plate")).unwrap_or("") {
                        "none" => {}
                        "accent" => scene.push_solid_corners(pill, corners, theme.roles.primary),
                        "tint" => scene.push_solid_corners(pill, corners, theme.roles.primary.with_alpha(0.22)),
                        "solid" => scene.push_solid_corners(pill, corners, theme.roles.container_high),
                        "glass" => scene.push_glass_corners(pill, corners, tint_glass),
                        _ => paint_surface(scene, pill, corners, item_bg, bar.spec.accent_border),
                    }
                    if tint_alpha > 0.002 {
                        scene.push_solid_corners(pill, corners, theme.roles.primary.with_alpha(tint_alpha.min(0.3)));
                    }
                    }
                    come(scene, seg_start, *zr, show);
                }
            }

            let leaving = song_was.as_ref().filter(|_| data.media.is_none() && ["music", "media", "lyrics", "visualizer"].iter().any(|k| bar.fx.losing(k)));
            let song_levels: Option<[f32; 8]> = if data.playing && bar.spec.widgets().any(|w| matches!(w.kind.as_str(), "music" | "media" | "visualizer") || w.kind == "lyrics" && !song_art.sings()) { leafy_core::audio::levels() } else { None };
            if let Some(l) = &song_levels {
                strokes_shown.set(strokes(l));
            }
            let lyric = (song_art.sings() && data.media.is_some()).then(|| (song_art.lyrics(), song_art.clock()));
            if let Some((lyrics, at)) = lyric {
                lyric_shown.set(lyric_mark(lyrics, at, if config.saver.on { 10.0 } else { 60.0 }));
            }
            let mut env = Env {
                theme,
                scale,
                text,
                quads,
                clock: &data.clock,
                date: &data.date,
                workspaces: &data.workspaces,
                signs: &data.signs,
                workspace_fx: &ws_fx_pos,
                battery: data.battery,
                charging: data.charging,
                online: data.online,
                caps: *caps,
                clips: clips.len(),
                rec: *rec,
                timer: *timer,
                signal: data.signal,
                volume: data.volume,
                // (A song that ended keeps its name while the module leaves.)
                media: data.media.as_deref().or(leaving.map(|w| w.0.as_str())),
                media_progress: data.progress,
                media_playing: data.playing,
                time,
                notifications: notifications.len(),
                icon_weight: config.theme.icon_weight,
                status: status_bar,
                notif_apps: &notif_apps,
                notif_mark: (config.theme.notif_mark, config.theme.notif_icons as usize),
                dnd,
                battery_style: config.theme.battery_style,
                cover: song_art.image(),
                levels: song_levels,
                lyric,
                vertical,
                artist: if data.media.is_none() { leaving.map_or("", |w| w.1.as_str()) } else { &data.artist },
                mine: Default::default(),
                song: Default::default(),
            };

            // The pill's end slots carry extra room on their outer side; the
            // glyph is drawn inside the rest so spacing stays equal.
            let ends = {
                let items: Vec<(&str, f32)> = placements
                    .iter()
                    .map(|s| &s.placed)
                    .map(|p| (p.kind.as_str(), if vertical { p.rect.h } else { p.rect.w }))
                    .collect();
                widgets::status_ends(&items, 4.0 * scale)
            };
            for (index, crate::barfx::Shown { placed, show, full, fresh }) in placements.iter().enumerate() {
                let widget = bar.spec.widgets().find(|w| w.id == placed.id);
                let Some(widget) = widget else {
                    continue;
                };
                let mut wrect = placed.rect;
                wrect.x += offset_x;
                wrect.y += offset_y;
                let room = wrect;
                if *fresh {
                    // Laid out at its full length, scaled below.
                    if vertical {
                        wrect.y -= (full - wrect.h) * 0.5;
                        wrect.h = *full;
                    } else {
                        wrect.x -= (full - wrect.w) * 0.5;
                        wrect.w = *full;
                    }
                }
                // Where the glyph is drawn (the hit area stays the full slot).
                let end = ends.get(index).copied().unwrap_or_default();
                let content = if status_bar {
                    wrect
                } else {
                    widgets::status_content(wrect, end, vertical, bar.spec.gap, scale)
                };

                // The element's own size, colour and padding.
                env.own(widget, dt, scale);
                let content = {
                    let (mut c, p) = (content, widgets::own_pad(widget) * scale);
                    if vertical {
                        c.y += p;
                        c.h -= p * 2.0;
                    } else {
                        c.x += p;
                        c.w -= p * 2.0;
                    }
                    c
                };
                let widget_start = scene.cmds.len();
                env.song = widgets::SongFx {
                    was: song_was.as_ref().filter(|w| data.media.is_some() && w.2.elapsed() < SONG_SWAP).map(|w| {
                        let t: f32 = w.2.elapsed().as_secs_f32() / SONG_SWAP.as_secs_f32();
                        (w.0.as_str(), 1.0 - (1.0 - t).powi(3))
                    }),
                    grow: full - if vertical { wrect.h } else { wrect.w },
                };
                match widget.kind.as_str() {
                    "dock" => {
                        paint_dock(
                            wrect,
                            apps,
                            &mut *dock_cache,
                            &*dock_drag,
                            widget,
                            &mut *self_icon_cache,
                            &mut env,
                            theme,
                            scene,
                            hits,
                            &running,
                            scale,
                            self_pointer,
                            dock_fx,
                            &bar.spec,
                        );
                    }
                    "winctl" if vertical => {}
                    "winctl" => {
                        paint_winctl(content, &data.ctl, apps, &mut *self_icon_cache, theme, env.text, scene, hits, dock_fx, scale);
                    }
                    _ => {
                        widgets::draw(&widget.kind, widget, content, &mut env, scene);
                    }
                }

                // The sheet has a big clock of its own.
                if status_bar && cc.sheet && matches!(widget.kind.as_str(), "clock" | "date") {
                    scene.fade_from(widget_start, (1.0 - cc.spring.position * 2.0).clamp(0.0, 1.0));
                }
                if *fresh {
                    let k = (if vertical { room.h } else { room.w } / full.max(1.0)).clamp(0.02, 1.0);
                    scene.transform_from(widget_start, (room.x + room.w * 0.5, room.y + room.h * 0.5), k, 0.0, 0.0);
                    scene.fade_from(widget_start, show.clamp(0.0, 1.0));
                }

                let action = match widget.get("tap").unwrap_or(widget.kind.as_str()) {
                    "launcher" => Some(HitAction::Launcher),
                    "search" => Some(HitAction::Search),
                    "desktop" => Some(HitAction::ShowDesktop),
                    "cc" => Some(HitAction::ControlCenter),
                    "calendar" => Some(HitAction::Calendar),
                    "nothing" => None,
                    "power" => Some(HitAction::Power),
                    "clock" | "notifications" => Some(HitAction::Calendar),
                    // The right-hand status cluster opens the Control Center,
                    // like Glitter's status pill.
                    "volume" | "network" | "battery" => Some(HitAction::ControlCenter),
                    "tray" => Some(HitAction::Tray),
                    "clips" => Some(HitAction::Clips),
                    "rec" => Some(HitAction::Recorder),
                    "timer" => Some(HitAction::Clock),
                    "ai" => Some(HitAction::Ai),
                    k if k.starts_with("addon/") => crate::addons::item(k).filter(|i| !i.tap.is_empty()).map(|i| HitAction::Addon(i.id)),
                    "music" | "media" | "visualizer" | "lyrics" => Some(HitAction::Media),
                    _ => None,
                };
                if let Some(action) = action {
                    hits.push(Hit {
                        id: widget.id.clone(),
                        rect: wrect,
                        action,
                    });
                }
                // Workspace indicator: one hit per dot, so clicking the third
                // dot goes to workspace 3 instead of "switch to first".
                if widget.kind == "workspaces" {
                    for (ws, rect) in widgets::workspace_slots(widget, wrect, &data.workspaces, &data.signs) {
                        hits.push(Hit {
                            id: format!("workspace:{ws}"),
                            rect,
                            action: HitAction::Workspace(ws),
                        });
                    }
                }
            }
        }

        let bars_end = scene.cmds.len();
        let top_inset = bars
            .iter()
            .filter(|b| (monitor.is_empty() || b.monitor == monitor) && b.spec.edge == Edge::Top)
            .map(|b| b.drawn_rect().bottom())
            .fold(screen.y, f32::max);
        // Popups anchor under the notifications widget on the top bar
        // (Android Quick Settings pattern): volume/capslock OSD and toast
        // cards drop from the bell instead of floating mid-screen.
        let notif_anchor = bars
            .iter()
            .filter(|b| (monitor.is_empty() || b.monitor == monitor) && b.spec.edge == Edge::Top)
            .find_map(|b| {
                b.resolved
                    .placements
                    .iter()
                    .find(|p| p.kind == "clock")
                    .map(|p| (p.rect.x + p.rect.w * 0.5, b.drawn_rect().bottom()))
            })
            .unwrap_or((screen.right() - 200.0 * scale, top_inset));
        // Window Decor is *under* every shell panel: a Control Center or
        // Settings card must cover a window title, not be drawn under it.
        decor.top_reserved = top_inset;
        decor.max_gap = window_gap(bars, config.theme.tablet_mode, screen);
        crate::decor::paint(decor, wm, screen, theme, text, quads, scene, scale);
        if !active {
            if self.screen_off {
                scene.push_solid(screen, 0.0, Color::BLACK);
            }
            return;
        }
        *tray_rect = Rect::default();
        // Popups hang off the bar element that opens them, whatever edge its
        // bar is on (`pop::place`).
        let find = |pop: crate::pop::Pop, kinds: &[&str]| {
            // The one that was pressed, else the first that opens it.
            let pressed = self_bar_taps[pop as usize].and_then(|(x, y)| {
                bars.iter().filter(|b| monitor.is_empty() || b.monitor == monitor).find_map(|b| {
                    let p = b.resolved.placements.iter().find(|p| p.rect.contains(x, y))?;
                    Some(crate::pop::Anchor { chip: p.rect, bar: b.resolved.rect, edge: b.spec.edge })
                })
            });
            pressed.or_else(|| bars.iter().filter(|b| monitor.is_empty() || b.monitor == monitor).find_map(|b| {
                let seen = |p: &&layout::Placed| kinds.contains(&p.kind.as_str()) && p.rect.w > 1.0 && p.rect.h > 1.0;
                let p = b.resolved.placements.iter().find(seen)?;
                Some(crate::pop::Anchor { chip: p.rect, bar: b.resolved.rect, edge: b.spec.edge })
            }))
        };
        {
            use crate::pop::{set_anchor, Pop};
            set_anchor(Pop::ControlCenter, find(Pop::ControlCenter, &["volume", "network", "battery"]));
            set_anchor(Pop::Calendar, find(Pop::Calendar, &["clock", "date", "notifications"]));
            set_anchor(Pop::Power, find(Pop::Power, &["power"]).or_else(|| find(Pop::Power, &["launcher"])));
            set_anchor(Pop::Start, find(Pop::Start, &["launcher"]));
            set_anchor(Pop::Media, find(Pop::Media, &["music", "media", "visualizer", "lyrics"]));
            set_anchor(Pop::Tray, find(Pop::Tray, &["tray"]));
            set_anchor(Pop::Clips, find(Pop::Clips, &["clips"]));
            set_anchor(Pop::Search, find(Pop::Search, &["search"]));
        }
        // (A bar that is hidden now has nothing to pour a card out of.)
        let toast_chip = crate::pop::anchor(crate::pop::Pop::Calendar)
            .filter(|a| bars.iter().any(|b| b.resolved.rect == a.bar && { let d = b.drawn_rect(); (d.x - a.bar.x).abs() + (d.y - a.bar.y).abs() < 1.0 }))
            .map(|a| a.chip);
        let mut toast_bottom = None;
        if let Some(t) = toast.as_mut() {
            if let Some(n) = notifications.iter().find(|n| n.id == t.id) {
                crate::notify::paint_toast(
                    t,
                    n,
                    (notif_anchor.0, notif_anchor.1.max(top_inset)),
                    toast_chip,
                    screen,
                    Instant::now(),
                    config.theme.animations,
                    config.theme.notif_lines as usize,
                    theme,
                    text,
                    quads,
                    scene,
                    &mut *self_icon_cache,
                    config.theme.icon_weight,
                    scale,
                );
                hits.push(Hit { id: "toast".into(), rect: t.rect, action: HitAction::Notification(0) });
                toast_bottom = Some(t.rect.bottom()).filter(|b| *b < screen.y + screen.h * 0.5);
            }
        }
        // The tray flyout grows out of its bar chip and folds back into it.
        let chip = crate::pop::anchor(crate::pop::Pop::Tray).map(|a| (a.chip, a.bar.bottom()));
        let (chip_rect, bar_bottom) = chip.unwrap_or((Rect::new(screen.right() - 52.0 * scale, top_inset - 40.0 * scale, 40.0 * scale, 32.0 * scale), top_inset));
        let now = Instant::now();
        if *tray_open != tray.was_open {
            tray.was_open = *tray_open;
            tray.morph = Some(crate::morph::Morph::turn(tray.morph, chip_rect, *tray_open));
            if !*tray_open {
                tray.menu = None;
            }
        }
        let (t, closed) = crate::tray::morph_state(tray, now);
        if closed {
            tray.morph = None;
        }
        if *tray_open || (tray.morph.is_some() && !closed) {
            let (flyout, menu_rect) = crate::tray::layout(tray, screen, chip_rect, bar_bottom, scale);
            let animating = (t - 1.0).abs() > 1e-3;
            let content = scene.cmds.len();
            let mut tray_hits = Vec::new();
            let hover = self_dock_hover.as_deref();
            let fx = &*dock_fx;
            let icons = &mut *self_icon_cache;
            crate::tray::paint(
                tray,
                flyout,
                menu_rect,
                theme,
                text,
                quads,
                scene,
                &|id| fx.scale(id),
                hover,
                &mut |name| icons.get(name),
                &mut tray_hits,
                scale,
            );
            if animating {
                crate::morph::emerge(scene, content, chip_rect, t);
            }
            if *tray_open {
                *tray_rect = menu_rect.map_or(flyout, |m| {
                    let x = flyout.x.min(m.x);
                    let y = flyout.y.min(m.y);
                    Rect::new(x, y, flyout.right().max(m.right()) - x, flyout.bottom().max(m.bottom()) - y)
                });
                for (id, rect, hit) in tray_hits {
                    let action = match hit {
                        crate::tray::TrayHit::Icon(i) => HitAction::TrayIcon(i),
                        crate::tray::TrayHit::Menu(m) => HitAction::TrayMenu(m),
                        crate::tray::TrayHit::Back => HitAction::TrayBack,
                    };
                    hits.push(Hit { id, rect, action });
                }
            }
        }
        // Popups grow out of the bar element that opens them (Apple-like
        // zoom from the chip), and fold back into it.
        let chip_of = |pop| crate::pop::anchor(pop).map(|a| a.chip);
        calendar.fx.emerge_from = if calendar.attached.is_some() { None } else { chip_of(crate::pop::Pop::Calendar) };
        power.fx.emerge_from = chip_of(crate::pop::Pop::Power);
        media_pop.fx.emerge_from = chip_of(crate::pop::Pop::Media);
        cc.emerge_from = if cc.sheet { None } else { chip_of(crate::pop::Pop::ControlCenter) };
        // Tablet sheet: the screen dims under it, notifications included;
        // they sit under the sheet as it is drawn (hits follow the paint).
        if calendar.attached.is_some() {
            calendar.attached = Some(cc::layout_for(screen, scale, cc, Some(text)).panel);
        }
        if cc.sheet && cc.visible() {
            // Full screen, as Android's shade: the blurred backdrop fades in
            // over everything while the tiles come down.
            let p = cc.spring.position.clamp(0.0, 1.0);
            scene.push_solid(screen, 0.0, Color::BLACK.with_alpha(0.18 * p));
            let mut glass = crate::panel_glass(theme, theme.roles.container, 0.97);
            glass.opacity = (glass.opacity * 1.45).clamp(glass.opacity, 0.92);
            glass.fade = p;
            scene.push_glass(screen, 0.0, glass);
        }
        let calendar_start = scene.cmds.len();
        calendar::paint(
            calendar,
            &notifications[..],
            calendar::NotifList {
                max: config.theme.notif_max as usize,
                lines: config.theme.notif_lines as usize,
                weight: config.theme.icon_weight,
            },
            *dt,
            screen,
            theme,
            text,
            quads,
            scene,
            &mut *self_icon_cache,
            scale,
        );
        if let Some(chip) = calendar.fx.emerge_from {
            crate::morph::emerge(scene, calendar_start, chip, calendar.fx.emerge_progress());
        }
        if let Some(sheet) = calendar.attached {
            // The notifications ride with the sheet.
            let (dy, fade) = cc::sheet_motion(cc, screen, scale, sheet);
            scene.transform_from(calendar_start, (sheet.x, sheet.y), 1.0, 0.0, dy);
            scene.fade_from(calendar_start, fade);
        }
        settings::paint(
            settings,
            config,
            app_area,
            theme,
            text,
            quads,
            scene,
            scale,
        );
        music::paint(
            music,
            media,
            screen,
            theme,
            text,
            quads,
            scene,
            scale,
            time,
            config.theme.music_wave,
            config.theme.icon_weight,
        );
        leafy_apps::paint(files, app_area, theme, text, quads, scene, scale);
        leafy_apps::notes::paint(notes, app_area, theme, text, quads, scene, scale);
        leafy_apps::tasks::paint(tasks, app_area, theme, text, quads, scene, scale);
        leafy_apps::gallery::paint(gallery, app_area, theme, text, quads, scene, scale);
        leafy_apps::calc::paint(calc, app_area, theme, text, quads, scene, scale);
        leafy_apps::game::paint(game, app_area, theme, text, quads, scene, scale);
        let cc_start = scene.cmds.len();
        let sheet_clock = cc.sheet.then(|| {
            let lang = leafy_core::i18n::current();
            let date = format!(
                "{}, {} {}",
                leafy_core::i18n::weekday(lang, dt.weekday, false),
                dt.day,
                leafy_core::i18n::month(lang, dt.month, false, false)
            );
            (format!("{:02}:{:02}", dt.hour, dt.minute), date)
        });
        cc::paint(
            cc,
            &cc::Ctx {
                config,
                online: data.online,
                volume: data.volume,
                media,
                clock: sheet_clock.as_ref().map(|(t, d)| (t.as_str(), d.as_str())),
                time,
                wavy: config.theme.music_wave,
                press: self.media_press,
            },
            screen,
            theme,
            text,
            quads,
            scene,
            scale,
        );
        if let Some(chip) = cc.emerge_from {
            crate::morph::emerge(scene, cc_start, chip, cc.spring.position);
        }
        let media_start = scene.cmds.len();
        crate::mediapop::paint(
            media_pop,
            media,
            song_art.large(),
            song_art.sound(),
            screen,
            time,
            config.theme.music_wave,
            config.theme.icon_weight,
            theme,
            text,
            quads,
            scene,
            scale,
        );
        if let Some(chip) = media_pop.fx.emerge_from {
            crate::morph::emerge(scene, media_start, chip, media_pop.fx.emerge_progress());
        }
        let power_start = scene.cmds.len();
        power::paint(power, screen, theme, text, quads, scene, scale);
        if let Some(chip) = power.fx.emerge_from {
            crate::morph::emerge(scene, power_start, chip, power.fx.emerge_progress());
        }
        // From its element on the bar it comes out under it; called by a key
        // it grows at the pointer, over everything.
        let clip_from = if clip_panel.bar { chip_of(crate::pop::Pop::Clips) } else { clip_panel.at.map(|(x, y)| Rect::new(x - 12.0 * scale, y - 12.0 * scale, 24.0 * scale, 24.0 * scale)) };
        clip_panel.fx.emerge_from = clip_from;
        if clip_panel.bar {
            let start = scene.cmds.len();
            crate::clipboard::paint(clip_panel, screen, theme, text, quads, scene, scale, config.theme.icon_weight);
            if let Some(chip) = clip_from {
                crate::morph::emerge(scene, start, chip, clip_panel.fx.emerge_progress());
            }
        }
        // The bars go over the popups (and window titles) painted since:
        // a popup grows out from under its bar, never over it.
        // (Another bar it reaches, a dock under a long control centre, stays
        // below it.)
        let sheet = cc.visible().then(|| cc::layout_for(screen, scale, cc, Some(text)).panel);
        let own = crate::pop::anchor(crate::pop::Pop::ControlCenter).map(|a| a.bar);
        let (mut to, mut end) = (scene.cmds.len(), bars_end);
        for (start, rect) in bar_starts.iter().rev() {
            let over = sheet.is_some_and(|p| p.intersects(rect)) && own.is_some_and(|b| !b.intersects(rect));
            if !over && end > *start {
                scene.raise(*start..end, to);
                to -= end - *start;
            }
            end = *start;
        }
        // Fullscreen start menu: one sheet inset from every edge, with the
        // 2×2 category grid (or an open category folder) inside.
        let start_look = look_of(&config.theme);
        if let Some(look) = start_look.filter(|_| launcher.open || launcher.open_spring.position > 0.01) {
            let tablet = config.theme.tablet_mode;
            let pos = launcher.open_spring.position;
            let full = tablet || look == crate::startmenu::Look::Pages;
            let bottom = if tablet { screen.bottom() - crate::tablet::nav_height(scale) } else { screen.bottom() };
            let area = if full {
                let top = top_inset + 4.0 * scale;
                Rect::new(screen.x, top, screen.w, (bottom - top).max(120.0))
            } else {
                crate::startmenu::panel_rect(screen, top_inset, scale, config.theme.start_tiles)
            };
            if full {
                let mut glass = crate::panel_glass(theme, theme.roles.container, 0.96);
                glass.opacity = (glass.opacity + 0.12).min(0.98);
                glass.fade *= pos.clamp(0.0, 1.0) * (1.0 - (start_menu.pull / screen.h.max(1.0)).clamp(0.0, 1.0));
                scene.push_glass_corners(screen, Corners::uniform(0.0), glass);
            }
            let start = scene.cmds.len();
            let ctx = crate::startmenu::Ctx { look, tablet, query: &launcher.query, found: &launcher.results, apps, theme, weight: config.theme.icon_weight, scale };
            start_menu.paint(&ctx, area, self_pointer.filter(|_| !tablet), &mut *self_icon_cache, text, quads, scene);
            if config.theme.animations && (pos - 1.0).abs() > 0.001 {
                if full {
                    let (alpha, grow, slide) = start_menu_transition(pos, scale);
                    scene.transform_from(start, (area.x + area.w * 0.5, area.y + area.h * 0.5), grow, 0.0, slide);
                    scene.fade_from(start, alpha);
                } else {
                    let chip = crate::pop::anchor(crate::pop::Pop::Start).map_or(Rect::new(area.x + area.w * 0.5 - 20.0, area.bottom(), 40.0, 40.0), |a| a.chip);
                    // The first glass is the panel; its shadow comes before it.
                    crate::morph::emerge(scene, start, chip, pos);
                }
            }
        } else if config.theme.tablet_mode && (launcher.open || launcher.open_spring.position > 0.01) {
            // Tablet: Launcher3 all apps, a bottom sheet over the screen.
            let bottom = screen.bottom() - crate::tablet::nav_height(scale);
            let order = launcher.results.clone();
            let layout = crate::drawer::layout(screen, top_inset, bottom, scale, order.len(), leafy_core::config::GridLook { icon: config.theme.drawer_icon, cols: config.theme.drawer_cols, rows: 0, labels: config.theme.drawer_labels, dock: 1.0 }, config.theme.drawer_search);
            crate::drawer::paint(
                drawer,
                layout,
                launcher.open_spring.position,
                &launcher.query,
                &order,
                apps,
                &mut *self_icon_cache,
                theme,
                text,
                quads,
                scene,
                scale,
                Instant::now(),
                config.theme.drawer_style == leafy_core::config::DrawerStyle::Categories,
                config.theme.drawer_fill,
            );
        } else if launcher.open || launcher.open_spring.position > 0.01 {
            // The raw spring position may overshoot a little: that is the
            // settle of the content. Opacity uses the clamped value.
            let raw_position = launcher.open_spring.position;
            let progress = raw_position.clamp(0.0, 1.0);
            // Full screen: the glass sheet itself is painted before the
            // bars (so the bar stays on top); only the content moves.
            let inset = 0.0;
            let top = (top_inset + 4.0 * scale).max(screen.y + inset);
            let width = screen.w;
            let height = (screen.bottom() - top).max(120.0);
            let rect = Rect::new(screen.x, top, width, height);
            // The start menu's full-screen glass sits above every bar, dock
            // and panel.
            {
                let mut glass = crate::panel_glass(theme, theme.roles.container, 0.96);
                glass.opacity = (glass.opacity + 0.12).min(0.98);
                glass.fade *= progress;
                scene.push_glass_corners(screen, Corners::uniform(0.0), glass);
            }
            let _ = &config.motion_blur;
            let scene_start = scene.cmds.len();
            let hits_start = hits.len();
            paint_launcher(
                rect,
                launcher,
                apps,
                &mut *self_icon_cache,
                theme,
                text,
                quads,
                scene,
                hits,
                scale,
                config.theme.icon_weight,
                config.theme.animations,
            );
            // Enter/exit: the whole content fades, grows from 94 % and rises
            // as one piece (hit rectangles follow, so a press lands on what
            // is drawn). The same curve runs backwards on close.
            if config.theme.animations && raw_position < 0.999 {
                let (alpha, grow, slide) = start_menu_transition(raw_position, scale);
                let origin = (rect.x + rect.w * 0.5, rect.y + rect.h * 0.5);
                scene.transform_from(scene_start, origin, grow, 0.0, slide);
                scene.fade_from(scene_start, alpha);
                for hit in &mut hits[hits_start..] {
                    hit.rect = leafy_render::scene::transform_rect(hit.rect, origin, grow, 0.0, slide);
                }
            }
        }

        search::paint(
            search_panel,
            screen,
            theme,
            text,
            quads,
            scene,
            scale,
            apps,
            self_icon_cache,
            config.theme.icon_weight,
            config.theme.animations,
            search_place,
        );
        if !clip_panel.bar {
            let start = scene.cmds.len();
            crate::clipboard::paint(clip_panel, screen, theme, text, quads, scene, scale, config.theme.icon_weight);
            if let Some(at) = clip_from {
                crate::morph::grow(scene, start, at, clip_panel.fx.emerge_progress());
            }
        }
        if !search_panel.open {
            // Taken over by the field growing out of it.
            search::paint_handle(search_place, *search_slide * (1.0 - search_panel.spring.position.clamp(0.0, 1.0) * 3.0).max(0.0), theme, text, quads, scene, scale, screen, config.theme.icon_weight);
        }
        crate::alttab::paint(alt_tab, wm, screen, theme, text, quads, scene, scale);
        recent_thumbs.extend(crate::alttab::thumbs(alt_tab, wm, screen, scale, theme.roles.surface_dim));
        // Tablet: gesture pill at bottom + recents overlay (Glitter Tablet.qml).
        if config.theme.tablet_mode {
            let pressed = tablet.gesture.is_some();
            let lift = tablet.gesture.as_ref().map(|g| {
                let py = self_pointer.map(|(_, py)| py).unwrap_or(g.start_y);
                g.start_y - py
            }).unwrap_or(0.0);
            // The handle's strip: the app's glass too, like the status bar.
            let fill = tablet.status_fill();
            if fill > 0.002 {
                let h = crate::tablet::nav_height(scale);
                let strip = Rect::new(screen.x, screen.bottom() - h, screen.w, h);
                match crate::tablet::nav_color(&config.theme, theme).filter(|_| !theme.window_backdrops) {
                    Some(c) => scene.push_solid(strip, 0.0, c.with_alpha(fill)),
                    None => paint_system_bar_bg(scene, theme, strip, fill),
                }
            }
            let bar_t = tablet.taskbar_t();
            let handle_start = scene.cmds.len();
            // Hidden handle (a setting): it still shows while a finger drags it.
            if config.theme.gesture_handle || tablet.pill_t() > 0.01 || lift.abs() > 0.5 {
                crate::tablet::paint_pill_t(scene, screen, scale, pressed, lift, crate::tablet::handle_color(&config.theme, theme, fill > 0.5), tablet.pill_t());
            }
            if bar_t > 0.001 {
                // The handle turns into the taskbar.
                scene.fade_from(handle_start, (1.0 - bar_t * 2.0).max(0.0));
                let (items, focused) = &taskbar_items;
                let l = crate::taskbar::layout(screen, scale, config.theme.home_dock, items);
                let handle = crate::tablet::handle_rect(screen, scale, tablet.pill_t(), lift);
                crate::taskbar::paint(&l, handle, bar_t, items, *focused, apps, &mut *self_icon_cache, theme, text, scene, scale, config.theme.icon_weight);
            }
            // Above everything it can go back from.
            crate::tablet::paint_back(scene, text, tablet, screen, scale, theme);
            // Rotation locked and the tablet turned: SystemUI's floating
            // rotate button.
            let now = Instant::now();
            if let Some((_, at)) = self.autorotate.suggestion {
                let age = now.saturating_duration_since(at).as_secs_f32();
                let left = crate::display::SUGGESTION_TIMEOUT.as_secs_f32() - age;
                let t = (age / 0.2).min(1.0).min(left / 0.25).clamp(0.0, 1.0);
                if t > 0.0 {
                    let r = crate::display::suggestion_rect(screen, scale);
                    let start = scene.cmds.len();
                    scene.push_shadow_off(r, 2.0 * scale, r.w * 0.5, Color::BLACK.with_alpha(0.3), 8.0 * scale);
                    scene.push_solid(r, r.w * 0.5, theme.roles.container_high);
                    let g = 22.0 * scale;
                    crate::iconfont::draw(
                        scene,
                        text,
                        Rect::new(r.x + (r.w - g) * 0.5, r.y + (r.h - g) * 0.5, g, g),
                        crate::iconfont::glyph::DEVICE_ROTATE,
                        config.theme.icon_weight,
                        theme.roles.primary,
                    );
                    if t < 0.999 {
                        let e = 1.0 - (1.0 - t).powi(3);
                        scene.transform_from(start, (r.x + r.w * 0.5, r.y + r.h * 0.5), 0.6 + 0.4 * e, 0.0, 0.0);
                        scene.fade_from(start, e);
                    }
                }
            }
        }

        if self.console.visible() && active {
            let user = crate::lock::current_username();
            let look = crate::console::Look {
                theme,
                weight: config.theme.icon_weight,
                clock: &data.clock,
                date: &data.date,
                battery: data.battery,
                charging: data.charging,
                battery_style: config.theme.battery_style,
                online: data.online,
                signal: data.signal,
                user: &user,
                still: !config.theme.animations,
            };
            self.console.paint(screen, &look, apps, &mut *self_icon_cache, text, quads, scene);
        }
        if self.osk.open || self.osk.t() > 0.005 {
            let bottom = if config.theme.tablet_mode { screen.bottom() - crate::tablet::nav_height(scale) } else { screen.bottom() };
            self.osk.layout(screen, bottom, scale);
            self.osk.paint(theme, text, quads, scene, scale, Instant::now());
        }
        if self.bared.open {
            let live = live_bars(bars, config, monitor);
            bared::paint(&self.bared, config, &live, screen, theme, text, quads, scene, scale);
        }
        self.shot.paint(screen, theme, config.theme.icon_weight, text, quads, scene, scale, Instant::now());
        if let Some(menu) = &self.icon_menu {
            crate::drawer::paint_menu(menu, self_pointer, menu.rows.first().is_some_and(|r| self_pointer.is_some_and(|p| p.1 > r.0.bottom() + r.0.h)), theme, text, quads, scene, scale, Instant::now());
        }
        crate::auth::paint(&self.auth, screen, theme, text, quads, scene, scale);
        if self.auth.open && self.osk.open {
            // The keyboard types into the dialog, so it is over its scrim.
            self.osk.paint(theme, text, quads, scene, scale, Instant::now());
        }
        if let Some(osd) = osd {
            // Below a toast at the same place, over everything else.
            let y = toast_bottom.map_or(notif_anchor.1, |b| b + 2.0 * scale);
            crate::osd::paint(screen, osd, theme, config, text, quads, scene, scale, (screen.x + screen.w * 0.5, y));
        }
        if let (Some(label), Some((x, y))) = (&self.drag_label, self_pointer.filter(|p| screen.contains(p.0, p.1))) {
            let (px, h) = (13.0 * scale, 34.0 * scale);
            let shown = crate::widgets::fit_text(text, label, crate::fonts::MEDIUM, px, 240.0 * scale);
            let w = text.measure(&shown, crate::fonts::MEDIUM, px) + 28.0 * scale;
            let r = Rect::new((x + 14.0 * scale).min(screen.right() - w), (y + 14.0 * scale).min(screen.bottom() - h), w, h);
            scene.push_shadow_off(r, 3.0 * scale, h * 0.5, Color::BLACK.with_alpha(0.3), 10.0 * scale);
            scene.push_solid(r, h * 0.5, theme.roles.primary_container);
            quads.clear();
            text.layout(&shown, crate::fonts::MEDIUM, px, r.x + 14.0 * scale, r.y + h * 0.5 + px * 0.36, theme.roles.on_primary_container, quads);
            scene.push_text(quads, Some(r));
        }
        // Glitter's `Corner` is on the overlay layer: over panels, the lock
        // screen and fullscreen windows alike.
        paint_corners(screen, theme, scene, scale);
        if self.screen_off {
            scene.push_solid(screen, 0.0, Color::BLACK);
        }
        // The picture just turned: fade it in from black over the relayout.
        if let Some(at) = self.autorotate.rotated_at {
            let t = Instant::now().saturating_duration_since(at).as_secs_f32() / 0.35;
            if t < 1.0 {
                scene.push_solid(screen, 0.0, Color::BLACK.with_alpha(1.0 - t * t));
            }
        }
    }

    /// One of LeafyUI's own apps (`leafy-app NAME`, a normal window): an
    /// open one comes to the front, else a new one starts. With `arg` (a
    /// folder, a file) a new window always starts.
    pub fn launch_app(&mut self, name: &str, arg: Option<&str>) {
        self.close_launcher();
        self.cc.open = false;
        self.power.open = false;
        self.clip_panel.close();
        self.media_pop.close();
        self.calendar.open = false;
        let id = format!("leafy-{name}");
        if arg.is_none() {
            if let Some(w) = self.wm.windows().iter().rev().find(|w| w.app_id == id).map(|w| w.id) {
                self.wm.set_minimized(w, false);
                self.wm.focus(w);
                return;
            }
        }
        let mut cmd = format!("{} {name}", leafy_core::proc::quote(&leafy_core::extras::app_exe().to_string_lossy()));
        if let Some(arg) = arg {
            cmd.push(' ');
            cmd.push_str(&leafy_core::proc::quote(arg));
        }
        self.pending_actions.push(Action::Spawn(cmd));
    }

    /// The mini chat: the small window by the bar, or away with it.
    pub fn toggle_ai(&mut self) {
        if let Some(id) = self.ai_mini.take().filter(|id| self.wm.window(*id).is_some_and(|w| !w.closing)) {
            if self.wm.focused() == Some(id) {
                self.pending_actions.push(Action::CloseWindow(id));
            } else {
                self.wm.set_minimized(id, false);
                self.wm.focus(id);
                self.ai_mini = Some(id);
            }
            return;
        }
        let what = self.config.apps.get("ai_mini").map_or("chat", |s| s.as_str());
        let arg = if what == "chat" { "mini".to_string() } else { what.to_string() };
        self.launch_app("ai", Some(&arg));
        self.ai_asked = Some(Instant::now());
    }

    /// Is `id` the mini chat that was just asked for? It stands in the
    /// corner by the bar element that opened it.
    fn place_ai(&mut self, id: WindowId) {
        let ours = self.wm.window(id).is_some_and(|w| w.app_id == "leafy-ai-mini" || w.app_id.starts_with("leafy-web-"));
        if !ours || self.ai_asked.take_if(|t| t.elapsed() < Duration::from_secs(30)).is_none() {
            return;
        }
        self.ai_mini = Some(id);
        if self.config.theme.tablet_mode {
            return;
        }
        let (work, gap) = (self.work_area_of(id), 12.0 * self.theme.density.scale);
        let bar = 34.0 * self.theme.density.scale;
        let (w, h) = (430.0f32.min(work.w - gap * 2.0), 620.0f32.min(work.h - gap * 2.0 - bar));
        // By its element: over a bar below, under one above.
        let at = self.hits.iter().find(|h| h.action == HitAction::Ai).map(|h| h.rect).unwrap_or(Rect::new(work.right(), work.bottom(), 0.0, 0.0));
        let x = (at.x + at.w * 0.5 - w * 0.5).clamp(work.x + gap, (work.right() - gap - w).max(work.x + gap));
        let y = if at.y > work.y + work.h * 0.5 { work.bottom() - gap - h } else { work.y + gap + bar };
        self.wm.set_rect(id, Rect::new(x, y, w, h));
    }

    /// The Files window, optionally at `path`.
    pub fn open_files(&mut self, path: Option<&std::path::Path>) {
        let arg = path.map(|p| p.display().to_string());
        self.launch_app("files", arg.as_deref());
    }

    /// Music is a real window (`leafy-app music`), like Settings.
    pub fn open_music(&mut self) {
        self.alt_tab.cancel();
        self.music.open = false;
        self.launch_app("music", None);
    }

    /// The music panel drawn by the shell itself (previews and tests).
    pub fn open_music_panel(&mut self) {
        self.alt_tab.cancel();
        self.cc.open = false;
        self.power.open = false;
        self.clip_panel.close();
        self.media_pop.close();
        self.notes.open = false;
        self.tasks.open = false;
        self.gallery.open = false;
        self.calc.open = false;
        self.game.open = false;
        self.files.open = false;
        self.search_panel.open = false;
        self.music.ensure_library();
        self.music.open = true;
        self.settings.open = false;
        self.close_launcher();
    }

    pub fn open_tasks(&mut self) {
        self.alt_tab.cancel();
        self.cc.open = false;
        self.power.open = false;
        self.clip_panel.close();
        self.media_pop.close();
        self.notes.open = false;
        self.calc.open = false;
        self.game.open = false;
        self.files.open = false;
        self.music.open = false;
        self.settings.open = false;
        self.search_panel.open = false;
        self.calendar.open = false;
        self.gallery.open = false;
        self.tasks.load();
        self.tasks.open = true;
        self.close_launcher();
    }

    pub fn open_gallery(&mut self) {
        self.alt_tab.cancel();
        self.gallery.open = false;
        self.launch_app("gallery", None);
    }

    /// The gallery panel drawn by the shell itself (previews).
    pub fn open_gallery_panel(&mut self) {
        self.alt_tab.cancel();
        self.cc.open = false;
        self.power.open = false;
        self.clip_panel.close();
        self.media_pop.close();
        self.notes.open = false;
        self.tasks.open = false;
        self.calc.open = false;
        self.game.open = false;
        self.files.open = false;
        self.music.open = false;
        self.settings.open = false;
        self.search_panel.open = false;
        self.calendar.open = false;
        self.gallery.load();
        self.gallery.open = true;
        self.close_launcher();
    }

    pub fn open_calc(&mut self) {
        self.alt_tab.cancel();
        self.cc.open = false;
        self.power.open = false;
        self.clip_panel.close();
        self.media_pop.close();
        self.notes.open = false;
        self.tasks.open = false;
        self.gallery.open = false;
        self.calc.open = false;
        self.game.open = false;
        self.files.open = false;
        self.music.open = false;
        self.settings.open = false;
        self.search_panel.open = false;
        self.calendar.open = false;
        self.calc.open = true;
        self.calc.refresh_currency();
        self.close_launcher();
    }

    /// Clock popup: calendar + notifications (Glitter `popupView = "cal"`).
    pub fn open_calendar(&mut self) {
        self.tray_open = false;
        self.alt_tab.cancel();
        self.cc.open = false;
        self.power.open = false;
        self.clip_panel.close();
        self.media_pop.close();
        self.music.open = false;
        self.tasks.open = false;
        self.gallery.open = false;
        self.calc.open = false;
        self.settings.open = false;
        self.search_panel.open = false;
        self.close_launcher();
        self.calendar.open_at(self.dt);
    }

    fn cc_ctx_online_volume(&mut self) -> (bool, f32) {
        let d = self.bar_data();
        (d.online, d.volume)
    }

    fn cc_apply_slider(&mut self, kind: cc::Kind, v: f32) {
        let pct = (v * 100.0).round() as i32;
        match kind {
            cc::Kind::Vol => {
                let changed = self.cc.vol_drag.map_or(true, |o| (o * 100.0).round() as i32 != pct);
                self.cc.vol_drag = Some(v);
                if changed {
                    // One process per frame at most: a drag produces a value
                    // per pointer event, only the newest matters.
                    self.pending_actions
                        .retain(|a| !matches!(a, Action::Spawn(c) if crate::scroll::is_volume_command(c)));
                    self.pending_actions.push(Action::Spawn(format!("wpctl set-volume @DEFAULT_AUDIO_SINK@ {pct}%")));
                    self.sfx("volume");
                }
            }
            _ => {
                let changed = (crate::display::brightness() * 100.0).round() as i32 != pct;
                self.cc.bright = v;
                if changed {
                    self.brightness_to(v);
                }
            }
        }
    }

    fn cc_click(&mut self, x: f32, y: f32) {
        let scale = self.theme.density.scale;
        let layout = cc::layout_for(self.screen, scale, &self.cc, None);
        let hit = cc::hit(&self.cc, &layout, scale, x, y);
        match hit {
            // The notifications' side: a push up or down, or a tap to close.
            cc::CcHit::Outside if self.cc.sheet && !self.cc.editing => self.cc.drag = cc::Drag::Sheet(-y),
            cc::CcHit::Outside => {
                self.cc.close();
                if self.calendar.attached.is_some() {
                    self.calendar.open = false;
                }
            }
            cc::CcHit::Chrome => {
                if self.cc.editing {
                    self.cc.drag = cc::Drag::Page(y);
                } else if self.cc.sheet {
                    self.cc.drag = cc::Drag::Sheet(y);
                }
            }
            // (While editing too: each has its own tiles.)
            cc::CcHit::ToggleShort => self.cc.set_short(!self.cc.short),
            cc::CcHit::Settings => {
                self.cc.close();
                self.open_settings();
            }
            cc::CcHit::Power => {
                self.cc.close();
                self.power.open = true;
            }
            cc::CcHit::ToggleEdit => {
                self.cc.editing = !self.cc.editing;
                self.cc.drag = cc::Drag::None;
                if !self.cc.editing {
                    self.cc.save();
                }
            }
            cc::CcHit::Reset => {
                self.cc.reset();
            }
            cc::CcHit::Add(k) => {
                cc::add_item(&mut self.cc, k);
                self.cc.save();
            }
            // On release: the finger may be about to carry the tile.
            cc::CcHit::Remove(i) | cc::CcHit::Rotate(i) => {
                if let Some(cell) = layout.cells.get(i) {
                    self.cc.drag = cc::Drag::Tile { from: i, x, y, ox: x - cell.x, oy: y - cell.y, moved: false };
                    self.cc.badge = Some(hit);
                }
            }
            cc::CcHit::Resize(i) => {
                // Drag the handle to a size (a click alone steps to the next).
                if let Some(cell) = layout.cells.get(i) {
                    self.cc.drag = cc::Drag::Resize { idx: i, sx: x, sy: y, x, y, bw: cell.w, bh: cell.h, moved: false };
                }
            }
            cc::CcHit::DragStart(i, ox, oy) => {
                self.cc.drag = cc::Drag::Tile { from: i, x, y, ox, oy, moved: false };
            }
            cc::CcHit::Slider(kind, v) => {
                self.cc.drag = cc::Drag::Slider(kind);
                self.cc_apply_slider(kind, v);
            }
            cc::CcHit::MediaPrev => {
                self.media_press.hit(0);
                self.pending_actions.push(Action::Spawn("playerctl previous".into()));
            }
            cc::CcHit::MediaPlay => {
                self.media_press.hit(1);
                self.pending_actions.push(Action::Spawn("playerctl play-pause".into()));
            }
            cc::CcHit::MediaNext => {
                self.media_press.hit(2);
                self.pending_actions.push(Action::Spawn("playerctl next".into()));
            }
            cc::CcHit::Player => self.cc.drag = cc::Drag::Player(x),
            cc::CcHit::Seek(v) => self.cc.drag = cc::Drag::Seek(v),
            cc::CcHit::PlayerDot(i) => self.choose_player = self.players.get(i).map(|m| m.player.clone()),
            cc::CcHit::Tile(kind) => {
                self.cc.pressed = Some(kind);
                self.cc_press(kind);
            }
        }
    }

    /// What a tile does, from the Control Center or the console screen.
    fn cc_press(&mut self, kind: cc::Kind) {
        if let Some(row) = cc::row_kind(kind) {
            if settings::adjust(&mut self.config, row, 1) {
                self.settings_changed();
            }
            return;
        }
        match kind {
            cc::Kind::Wifi => {
                let (online, _) = self.cc_ctx_online_volume();
                let verb = if online { "off" } else { "on" };
                self.pending_actions.push(Action::Spawn(format!("nmcli radio wifi {verb}")));
            }
            cc::Kind::Bt => {
                self.cc.bt_on = !self.cc.bt_on;
                let verb = if self.cc.bt_on { "on" } else { "off" };
                self.pending_actions.push(Action::Spawn(format!("bluetoothctl power {verb}")));
            }
            cc::Kind::Mute => {
                self.cc.muted = !self.cc.muted;
                self.pending_actions.push(Action::Spawn("wpctl set-mute @DEFAULT_AUDIO_SINK@ toggle".into()));
            }
            cc::Kind::Lock => {
                self.cc.close();
                self.lock.lock();
            }
            cc::Kind::Shot => {
                // Once the panel has slid away.
                self.cc.close();
                self.pending_actions.push(Action::Screenshot { region: None, delay_ms: 400 });
            }
            cc::Kind::Addon(n) => {
                if let Some(t) = crate::addons::tile(n).filter(|t| !t.tap.is_empty()) {
                    crate::addons::tapped(n);
                    // A switch stays in sight, anything else opens something.
                    if t.state.is_empty() {
                        self.cc.close();
                    }
                    let action = self.run_addon(&t);
                    self.pending_actions.extend(action);
                }
            }
            // Something counts: hold it or go on. Else the app.
            cc::Kind::Timer if self.clock.shown(leafy_core::clock::now_ms()).is_some() => {
                self.clock.toggle_shown(leafy_core::clock::now_ms());
                self.save_clock();
            }
            cc::Kind::Timer => {
                self.cc.close();
                self.launch_app("clock", None);
            }
            cc::Kind::Console => {
                self.cc.close();
                self.open_console();
            }
            cc::Kind::Pomo => {
                let now = leafy_core::clock::now_ms();
                match self.clock.pomo {
                    Some((p, run)) => self.clock.pomo = Some((p, run.toggled(now))),
                    None => self.clock.start_pomodoro(now),
                }
                self.save_clock();
            }
            cc::Kind::Alarm => {
                self.cc.close();
                self.launch_app("clock", Some("alarm"));
            }
            cc::Kind::Mic => {
                self.cc.mic_off = !self.cc.mic_off;
                self.pending_actions.push(Action::Spawn(format!("wpctl set-mute @DEFAULT_AUDIO_SOURCE@ {}", self.cc.mic_off as u8)));
            }
            cc::Kind::Saver => {
                self.set_saver(!self.config.saver.on);
            }
            cc::Kind::Plane => {
                self.cc.plane = !self.cc.plane;
                self.cc.bt_on = !self.cc.plane;
                let to = if self.cc.plane { "off" } else { "on" };
                self.pending_actions.push(Action::Spawn(format!("nmcli radio all {to}")));
                self.pending_actions.push(Action::Spawn(format!("bluetoothctl power {to}")));
            }
            cc::Kind::Zoom => {
                self.config.access.zoom = if self.config.access.zoom > 1.0 { 1.0 } else { 2.0 };
                self.settings_changed();
            }
            cc::Kind::Invert => {
                self.config.access.filter = if self.config.access.filter == "invert" { "none" } else { "invert" }.into();
                self.settings_changed();
            }
            cc::Kind::Osk => {
                self.cc.close();
                if self.osk.open {
                    self.osk_hide();
                } else {
                    self.osk_show(crate::osk::Purpose::Text, false, None);
                }
            }
            cc::Kind::Clips => {
                self.cc.close();
                self.toggle_clips();
            }
            cc::Kind::Picker => self.launch_app("picker", None),
            cc::Kind::Record => self.launch_app("record", None),
            cc::Kind::Calc => self.launch_app("calc", None),
            _ => {}
        }
    }

    fn cc_drag(&mut self, x: f32, y: f32) {
        let scale = self.theme.density.scale;
        match self.cc.drag {
            cc::Drag::Slider(kind) => {
                let layout = cc::layout_for(self.screen, scale, &self.cc, None);
                if let Some(i) = self.cc.items.iter().position(|it| it.kind == kind) {
                    let v = cc::slider_value(layout.cells[i], x, y);
                    self.cc_apply_slider(kind, v);
                }
            }
            // Under the finger: the panel's edge, then the whole sheet.
            cc::Drag::Sheet(from) => {
                let dy = y - from.abs();
                let base = !self.cc.short as u8 as f32;
                let g = base + dy / self.cc.grow_travel(&cc::layout_for(self.screen, scale, &self.cc, None));
                self.cc.grow_pull = (dy.abs() > 4.0 * scale || self.cc.grow_pull.is_some()).then_some(g.clamp(0.0, 1.0));
                self.cc.pull = (self.cc.short && dy < -4.0 * scale && !self.cc.editing).then(|| 1.0 + dy / cc::sheet_travel(self.screen, scale, &self.cc));
            }
            cc::Drag::Page(from) => {
                self.cc.scroll_by(self.screen, scale, from - y);
                self.cc.drag = cc::Drag::Page(y);
            }
            cc::Drag::Tile { from, x: sx, y: sy, ox, oy, moved } => {
                let far = (x - sx).abs() + (y - sy).abs() > 6.0 * scale;
                let moved = moved || far;
                let mut from = from;
                // The others make room while it is carried (Glitter's
                // dragOver): it takes the slot under the pointer at once,
                // and the tiles glide to their new places.
                if moved {
                    let layout = cc::layout_for(self.screen, scale, &self.cc, None);
                    let to = cc::nearest_place(&self.cc, &layout, from, x - ox, y - oy);
                    if to != from {
                        cc::reorder(&mut self.cc, from, to);
                        from = to;
                    }
                }
                // (Until it moves, how far is counted from where it was taken:
                // a slow finger got nowhere.)
                let (x, y) = if moved { (x, y) } else { (sx, sy) };
                self.cc.drag = cc::Drag::Tile { from, x, y, ox, oy, moved };
            }
            cc::Drag::Resize { idx, sx, sy, bw, bh, moved, .. } => {
                let moved = moved || (x - sx).abs() + (y - sy).abs() > 6.0 * scale;
                if moved {
                    let layout = cc::layout_for(self.screen, scale, &self.cc, None);
                    if let Some(it) = self.cc.items.get(idx).copied() {
                        let w = ((bw + (x - sx) + layout.gap) / (layout.cell_w + layout.gap)).clamp(1.0, 4.0);
                        let h = ((bh + (y - sy) + layout.gap) / (layout.row_h + layout.gap)).clamp(1.0, 3.0);
                        let (nw, nh) = cc::nearest_size(it.kind, w, h);
                        if (nw, nh) != (it.w, it.h) {
                            self.cc.items[idx] = cc::Item { w: nw, h: nh, ..it };
                        }
                    }
                }
                self.cc.drag = cc::Drag::Resize { idx, sx, sy, x, y, bw, bh, moved };
            }
            cc::Drag::Seek(_) => {
                let layout = cc::layout_for(self.screen, scale, &self.cc, None);
                if let Some(i) = self.cc.items.iter().position(|it| it.kind == cc::Kind::Media) {
                    self.cc.drag = cc::Drag::Seek(cc::media_seek(layout.cells[i], scale, x));
                }
            }
            cc::Drag::None | cc::Drag::Player(_) => {}
        }
    }

    fn cc_release(&mut self, x: f32, y: f32) {
        self.cc.pressed = None;
        match self.cc.drag {
            cc::Drag::Sheet(from) => {
                let (dy, far) = (y - from.abs(), 36.0 * self.theme.density.scale);
                (self.cc.grow_pull, self.cc.pull) = (None, None);
                // Down: the long one. Up: back to the short one, then away.
                if dy > far {
                    self.cc.set_short(false);
                } else if dy < -far && !self.cc.short {
                    self.cc.set_short(true);
                } else if dy < -far || (from < 0.0 && dy.abs() < far * 0.3) {
                    self.cc.close();
                    self.calendar.open = false;
                }
            }
            cc::Drag::Seek(at) if self.media.length > 0.0 => {
                let to = at as f64 * self.media.length;
                self.media.position = to;
                self.media.progress = at;
                self.pending_actions.push(Action::Spawn(seek_command(to)));
            }
            // Pushed aside: the next player, as the cards on Android.
            cc::Drag::Player(from) if self.players.len() > 1 && (x - from).abs() > 36.0 * self.theme.density.scale => {
                let n = self.players.len();
                let next = (self.cc.players.1 + if x < from { 1 } else { n - 1 }) % n;
                self.choose_player = Some(self.players[next].player.clone());
            }
            // Already in its new slot (moved while carried).
            cc::Drag::Tile { moved: true, .. } => self.cc.save(),
            cc::Drag::Tile { from, .. } => {
                match self.cc.badge.take() {
                    Some(cc::CcHit::Remove(_)) if from < self.cc.items.len() => drop(self.cc.items.remove(from)),
                    Some(cc::CcHit::Rotate(_)) if from < self.cc.items.len() => self.cc.items[from] = cc::rotated(self.cc.items[from]),
                    _ => {}
                }
                self.cc.save();
            }
            cc::Drag::Resize { idx, moved, .. } => {
                if !moved {
                    if let Some(it) = self.cc.items.get(idx).copied() {
                        self.cc.items[idx] = cc::next_size(it);
                    }
                }
                self.cc.save();
            }
            cc::Drag::Slider(cc::Kind::Vol) => {
                // The audio source reports the new level a moment later:
                // keep showing where the finger left it (it used to jump
                // back to the old level, then forward).
                if let Some(v) = self.cc.vol_drag.take() {
                    self.volume_hint = Some((v, Instant::now() + Duration::from_millis(1500)));
                }
            }
            _ => {}
        }
        self.cc.badge = None;
        self.cc.drag = cc::Drag::None;
    }

    /// A finger landing here in tablet mode starts the edge back gesture
    /// (the compositor asks only for touch, so the mouse keeps the edges).
    pub fn back_edge_at(&self, x: f32, y: f32) -> bool {
        if !self.config.theme.tablet_mode || self.lock.open || self.tablet.gesture.is_some() {
            return false;
        }
        let screen = self.full_screen();
        let top = self
            .bars
            .iter()
            .filter(|b| b.spec.edge == leafy_core::layout::Edge::Top)
            .map(|b| b.drawn_rect().bottom())
            .fold(screen.y, f32::max);
        crate::tablet::back_zones(screen, self.theme.density.scale, top)
            .iter()
            .any(|z| z.contains(x, y))
    }

    /// Start the back gesture for a finger at (x, y) (see `back_edge_at`).
    pub fn begin_back(&mut self, x: f32, y: f32) {
        let screen = self.full_screen();
        let left = x < screen.x + screen.w * 0.5;
        self.tablet.back = Some(crate::tablet::BackSwipe::new(left, x, y));
        self.tablet.back_exit = None;
    }

    /// The back gesture fired: a shell panel closes like on Escape,
    /// otherwise the focused app gets the Back key.
    fn back_pressed(&mut self) {
        // Like Android: back first puts the keyboard away.
        if self.osk.open {
            self.osk_hide();
            return;
        }
        if self.launcher.open && self.start_look().is_some() && (self.icon_menu.take().is_some() || self.start_menu.back()) {
            return;
        }
        if self.launcher.open && (self.drawer.menu.is_some() || self.drawer.category.is_some()) {
            // Back steps out of the app menu, then out of the category.
            if self.drawer.menu.take().is_none() {
                self.drawer.set_category(None, Instant::now());
            }
            return;
        }
        if self.overlay_open() || self.tablet.recents_open {
            if self.tablet.recents_open && self.recents.back() {
                return;
            }
            if self.tablet.recents_open {
                // Back to the app that was open.
                self.close_recents(self.recent_entries().0.first().map(|e| e.id));
            } else {
                let _ = self.key(0xff1b, true);
            }
        } else {
            self.pending_actions.push(Action::Back);
        }
    }

    /// A text field got focus and the last input was a finger, the pen or
    /// the pad: bring the keyboard up (tablet mode: windows shrink above it).
    pub fn osk_show(&mut self, purpose: crate::osk::Purpose, auto_cap: bool, before: Option<&str>) {
        let was = self.osk.open;
        self.osk.show(purpose, auto_cap, before);
        if !was && self.config.theme.tablet_mode {
            self.relayout_all();
        }
    }

    pub fn osk_hide(&mut self) {
        if self.osk.open {
            self.osk.hide();
            if self.config.theme.tablet_mode {
                self.relayout_all();
            }
        }
    }

    /// The field's text before the cursor changed (auto-capitals).
    pub fn osk_context(&mut self, before: Option<&str>) {
        self.osk.context(before);
    }

    /// The apps of the transient taskbar: pins (the dock's `pinned` list),
    /// then running apps that are not pinned; and the focused item.
    pub fn taskbar_items(&self) -> (Vec<crate::taskbar::Item>, Option<usize>) {
        let Some(widget) = self.config.bars.iter().flat_map(|b| b.widgets()).find(|w| w.kind == "dock") else {
            return (Vec::new(), None);
        };
        let running = running_apps(&self.wm);
        let pinned = dock_entry_indices(&self.apps, &[], widget);
        let all = dock_entry_indices(&self.apps, &running, widget);
        let focused_app = self.wm.focused().and_then(|id| self.wm.window(id)).map(|w| w.app_id.clone());
        let mut focused = None;
        let items = all
            .iter()
            .enumerate()
            .filter_map(|(k, &app)| {
                let entry = self.apps.entries.get(app)?;
                let wins: Vec<&leafy_core::state::Window> = self
                    .wm
                    .windows()
                    .iter()
                    .filter(|w| !w.closing && entry_matches(entry, &w.app_id))
                    .collect();
                if focused_app.as_deref().is_some_and(|f| entry_matches(entry, f)) {
                    focused = Some(k);
                }
                Some(crate::taskbar::Item {
                    app,
                    pinned: pinned.contains(&app),
                    running: !wins.is_empty(),
                    minimized: !wins.is_empty() && wins.iter().all(|w| w.minimized),
                })
            })
            .collect();
        (items, focused)
    }

    /// A press while the taskbar is up. `None`: outside it (the taskbar
    /// stashes and the press goes on to what is under it).
    fn taskbar_press(&mut self, x: f32, y: f32) -> Option<Action> {
        let scale = self.theme.density.scale;
        let (items, _) = self.taskbar_items();
        let l = crate::taskbar::layout(self.full_screen(), scale, self.config.theme.home_dock, &items);
        match crate::taskbar::hit(&l, x, y) {
            crate::taskbar::Hit::Outside => {
                self.tablet.hide_taskbar();
                None
            }
            crate::taskbar::Hit::Bar => {
                self.tablet.show_taskbar(Instant::now());
                Some(Action::Handled)
            }
            crate::taskbar::Hit::AllApps => {
                self.tablet.hide_taskbar();
                self.open_launcher();
                Some(Action::Handled)
            }
            crate::taskbar::Hit::Item(k) => {
                self.tablet.hide_taskbar();
                let item = *items.get(k)?;
                let entry = self.apps.entries.get(item.app)?.clone();
                // Running: bring its newest window up; otherwise start it.
                let win = self
                    .wm
                    .windows()
                    .iter()
                    .rev()
                    .find(|w| !w.closing && entry_matches(&entry, &w.app_id))
                    .map(|w| w.id);
                match win {
                    Some(id) => {
                        self.wm.set_minimized(id, false);
                        self.wm.focus(id);
                        Some(Action::Handled)
                    }
                    None => Some(Action::Spawn(apps::launch_command(&entry, apps::terminal_exec()))),
                }
            }
        }
    }

    /// Is `app` pinned to the dock?
    pub fn dock_pinned(&self, app: usize) -> bool {
        let Some(widget) = self.config.bars.iter().flat_map(|b| b.widgets()).find(|w| w.kind == "dock") else { return false };
        dock_entry_indices(&self.apps, &[], widget).contains(&app)
    }

    /// Pin `app` to the dock, or unpin it (the dock widget's `pinned`).
    /// Windows of app `app`.
    fn windows_of(&self, app: usize) -> Vec<leafy_core::state::WindowId> {
        let Some(e) = self.apps.entries.get(app) else { return Vec::new() };
        self.wm
            .windows()
            .iter()
            .filter(|w| !w.closing && entry_matches(e, &w.app_id))
            .map(|w| w.id)
            .collect()
    }

    /// A click on an app in the dock: start it, or bring up the window it
    /// has. In front already: its next window, a single one goes down.
    /// (Another window: the icon's menu, "Open".)
    fn dock_open(&mut self, app: usize) -> Option<Action> {
        let wins = self.windows_of(app);
        let here = self.wm.active_workspace();
        let front = self.wm.focused().filter(|f| self.wm.window(*f).is_some_and(|w| !w.minimized && w.workspace == here));
        let next = match front.and_then(|f| wins.iter().position(|w| *w == f)) {
            Some(_) if wins.len() == 1 => {
                self.wm.set_minimized(wins[0], true);
                return Some(Action::Handled);
            }
            Some(i) => wins[(i + 1) % wins.len()],
            // The one used last.
            None => match self.wm.recent(&wins).or_else(|| wins.last().copied()) {
                Some(id) => id,
                None => return Some(Action::Spawn(apps::launch_command(self.apps.entries.get(app)?, apps::terminal_exec()))),
            },
        };
        self.wm.set_minimized(next, false);
        self.wm.focus(next);
        Some(Action::Handled)
    }

    /// Names its windows go by.
    fn app_ids_of(&self, app: usize) -> Vec<String> {
        let mut ids: Vec<String> = self.windows_of(app).into_iter().filter_map(|id| self.wm.window(id)).map(|w| w.app_id.replace(',', "")).collect();
        ids.sort();
        ids.dedup();
        ids
    }

    fn open_icon_menu(&mut self, app: usize, x: f32, y: f32) {
        use crate::drawer::MenuItem;
        let mut items = vec![MenuItem::Open];
        if !self.windows_of(app).is_empty() {
            items.push(MenuItem::Close);
            if !self.config.theme.tablet_mode {
                let has = |list: &[String]| self.app_ids_of(app).iter().any(|a| list.contains(a));
                items.extend([MenuItem::OnTop(has(&self.config.on_top)), MenuItem::Everywhere(has(&self.config.everywhere))]);
            }
        }
        let tablet = self.config.theme.tablet_mode;
        if tablet {
            items.extend([MenuItem::Split, MenuItem::Bubble, MenuItem::AddHome]);
        }
        items.push(MenuItem::Dock);
        if self.launcher.open && !tablet && self.config.theme.start_tiles && matches!(self.start_look(), Some(crate::startmenu::Look::Letters | crate::startmenu::Look::Groups)) {
            items.push(if self.start_menu.is_pinned(app, &self.apps) { MenuItem::Unpin } else { MenuItem::Pin });
        }
        if self.config.theme.desktop_icons && !tablet {
            items.push(MenuItem::AddDesk);
        }
        items.extend([MenuItem::Rename, MenuItem::Hide]);
        // All but Settings and the Store, which LeafyUI needs.
        if self.apps.entries.get(app).is_some_and(|e| e.id.strip_prefix("leafy-").is_none_or(|n| leafy_core::extras::info(n).is_some())) {
            items.push(MenuItem::Uninstall);
        }
        let (docked, screen, scale) = (self.dock_pinned(app), self.full_screen(), self.theme.density.scale);
        self.icon_menu = Some(crate::drawer::icon_menu(app, &items, docked, (x, y), screen, &self.text, scale, Instant::now()));
    }

    /// The desktop's icons can't be reached at this point: a window, a bar or
    /// a panel is there.
    pub fn off_desk(&self, x: f32, y: f32) -> bool {
        self.captures_pointer(x, y) || self.window_footprints().iter().any(|r| r.contains(x, y))
    }

    /// Files dropped on the desktop itself (`copy`: Ctrl is held).
    pub fn desk_takes_drop(&mut self, files: Vec<std::path::PathBuf>, x: f32, y: f32) -> bool {
        let ok = self.config.theme.desktop_icons && !self.config.theme.tablet_mode && !self.off_desk(x, y);
        if ok {
            self.desk.dropped(files, x, y, self.ctrl_down);
        }
        ok
    }

    pub fn pointer_at(&self) -> (f32, f32) {
        self.pointer.unwrap_or_default()
    }

    fn tick_desk(&mut self, now: Instant) -> bool {
        let on = self.config.theme.desktop_icons && !self.config.theme.tablet_mode;
        let s = self.theme.density.scale;
        let full = self.full_screen();
        let (mut l, mut t, mut r, mut b) = (full.x, full.y, full.right(), full.bottom());
        for bar in &self.bars {
            let k = bar.resolved.rect;
            if !full.contains(k.x + k.w * 0.5, k.y + k.h * 0.5) {
                continue;
            }
            match bar.spec.edge {
                Edge::Top => t = t.max(k.bottom()),
                Edge::Bottom => b = b.min(k.y),
                Edge::Left => l = l.max(k.right()),
                Edge::Right => r = r.min(k.x),
            }
        }
        let g = 10.0 * s;
        self.deskw.set_screen(Rect::new(l, t, (r - l).max(1.0), (b - t).max(1.0)), s);
        let area = Rect::new(l + g, t + g, (r - l - 2.0 * g).max(1.0), (b - t - 2.0 * g).max(1.0));
        self.desk.pack = self.config.theme.desktop_pack;
        self.desk.size = self.config.theme.desktop_size;
        self.desk.glass = self.theme.window_backdrops && self.desk.pack && icon_plate() == leafy_core::config::IconPlate::Glass;
        self.desk.full_names = self.config.theme.desktop_endings;
        let changed = self.desk.tick(on, area, s);
        if !on {
            return changed;
        }
        for e in self.desk.take_errors() {
            self.notify(leafy_core::i18n::t("Desktop"), &e);
        }
        if self.decor.coarse {
            let (x, y) = self.pointer.unwrap_or_default();
            let out = self.desk.held(now);
            self.desk_out(out, x, y);
        }
        // Another window was given the focus: the keys are its again.
        if self.desk.focus && self.desk_window != self.wm.focused() {
            self.desk.blur();
        }
        changed
    }

    fn desk_out(&mut self, out: crate::desk::Out, x: f32, y: f32) -> Option<Action> {
        use crate::desk::{Kind, Out};
        if self.desk.focus {
            self.desk_window = self.wm.focused();
        }
        if matches!(out, Out::Open(..)) {
            self.desk.unhover();
        }
        match out {
            Out::None | Out::Handled => {}
            Out::Open(path, Kind::File) => return Some(Action::Spawn(format!("xdg-open {}", leafy_core::proc::quote(&path.to_string_lossy())))),
            Out::Open(path, Kind::Launcher) => {
                let app = crate::apps::from_file(&path)?;
                // Ours are found beside the compositor, installed or not.
                if let Some(name) = app.exec.strip_prefix("leafy-app ").map(|r| r.split_whitespace().next().unwrap_or("")).filter(|n| !n.is_empty() && !n.starts_with('%')) {
                    let name = name.to_string();
                    self.launch_app(&name, None);
                    return None;
                }
                return Some(Action::Spawn(apps::launch_command(&app, apps::terminal_exec())));
            }
            Out::Open(path, _) => {
                let _ = std::fs::create_dir_all(&path);
                self.open_files(Some(&path));
            }
            Out::Menu(items) => {
                let (screen, scale) = (self.full_screen(), self.theme.density.scale);
                self.icon_menu = Some(crate::drawer::icon_menu(usize::MAX, &items, false, (x, y), screen, &self.text, scale, Instant::now()));
            }
            Out::DragOut(files) => self.pending_actions.push(Action::DragFiles(files)),
        }
        None
    }

    fn desk_menu(&mut self, items: &[crate::drawer::MenuItem]) {
        let (screen, scale) = (self.full_screen(), self.theme.density.scale);
        self.icon_menu = Some(crate::drawer::icon_menu(usize::MAX, items, false, self.deskw.at, screen, &self.text, scale, Instant::now()));
    }

    /// What the widgets show.
    fn widget_ctx(&self, data: &BarData) -> crate::homewidgets::Ctx {
        let lang = leafy_core::i18n::current();
        let (dt, media) = (self.dt, &self.media);
        crate::homewidgets::Ctx {
            card: widget_card(&self.config, &self.theme),
            hour: format!("{:02}", dt.hour),
            minute: format!("{:02}", dt.minute),
            weekday: leafy_core::i18n::weekday(lang, dt.weekday, false).to_string(),
            weekday_short: leafy_core::i18n::weekday(lang, dt.weekday, true).to_string(),
            day: dt.day,
            month_long: leafy_core::i18n::month(lang, dt.month, false, false).to_string(),
            month: leafy_core::i18n::month(lang, dt.month, true, false).to_string(),
            battery: data.battery,
            charging: data.charging,
            media: (!media.title.is_empty()).then(|| (media.title.clone(), media.artist.clone(), media.playing, media.progress)),
            cover: self.song_art.large(),
            now: dt,
            system: self.system.0,
            toys: self.toys,
            press: self.media_press,
        }
    }

    /// Ctrl and the wheel over the desktop: larger or smaller icons.
    pub fn desk_zoom(&mut self, x: f32, y: f32, notches: f32) -> bool {
        if !self.config.theme.desktop_icons || self.config.theme.tablet_mode || self.off_desk(x, y) {
            return false;
        }
        let was = self.config.theme.desktop_size;
        // (The wheel up is negative.)
        self.config.theme.desktop_size = (was - 0.1 * notches.clamp(-2.0, 2.0)).clamp(0.5, 2.5);
        if was != self.config.theme.desktop_size {
            self.settings_changed();
        }
        true
    }

    /// How many widgets the desktop shows.
    pub fn desk_widgets(&self) -> usize {
        if self.config.theme.tablet_mode { 0 } else { self.deskw.items.len() }
    }

    /// Where a widget goes, and what it looks like as a number: it is painted
    /// again only when that changes.
    pub fn desk_widget(&self, i: usize) -> (Rect, u64) {
        use crate::{homewidgets::Kind, toys::Toy};
        use std::hash::{DefaultHasher, Hash, Hasher};
        let r = self.deskw.rect(i);
        let mut h = DefaultHasher::new();
        let kind = self.deskw.items[i].kind;
        (kind.id(), r.w.to_bits(), r.h.to_bits(), self.deskw.hover == Some(i)).hash(&mut h);
        match kind {
            Kind::Clock => (self.dt.hour, self.dt.minute, self.dt.day).hash(&mut h),
            Kind::Date => (self.dt.day, self.dt.month).hash(&mut h),
            Kind::Media => {
                let m = &self.media;
                (&m.title, &m.artist, m.playing, self.media_press.look(), (m.progress * 200.0) as i32, self.song_art.large().map(|a| std::sync::Arc::as_ptr(&a) as usize)).hash(&mut h);
            }
            Kind::Battery => {
                let d = self.bar_data();
                (d.battery.map(|b| (b * 100.0).round() as i32), d.charging).hash(&mut h);
            }
            Kind::Search => {}
            Kind::Analog | Kind::Dots => (self.dt.hour, self.dt.minute).hash(&mut h),
            Kind::Month | Kind::Year => (self.dt.day, self.dt.month, self.dt.year).hash(&mut h),
            Kind::System => ((self.system.0 .0 * 100.0).round() as i32, (self.system.0 .1 * 100.0).round() as i32).hash(&mut h),
            Kind::Spinner => self.toys.look(Toy::Spinner).hash(&mut h),
            Kind::Dice => self.toys.look(Toy::Dice).hash(&mut h),
            Kind::Coin => self.toys.look(Toy::Coin).hash(&mut h),
            Kind::Pop => self.toys.look(Toy::Pop(0)).hash(&mut h),
            Kind::Addon(id) => (crate::addons::text(id), crate::addons::picture(id).map(|p| p.1)).hash(&mut h),
        }
        (r, h.finish())
    }

    /// Something on the desktop is to have glass under it.
    pub fn wants_desk_glass(&self) -> bool {
        self.desk_widgets() > 0 && matches!(widget_card(&self.config, &self.theme), crate::homewidgets::Card::Glass(_))
            || self.config.theme.desktop_pack && !self.desk.items.is_empty() && icon_plate() == leafy_core::config::IconPlate::Glass
    }

    /// Glass under the desktop's widgets and icons: where, how round.
    pub fn desk_glass(&self) -> Vec<(Rect, f32, leafy_core::glass::Glass)> {
        let mut out = Vec::new();
        if !self.theme.window_backdrops {
            return out;
        }
        if let crate::homewidgets::Card::Glass(g) = widget_card(&self.config, &self.theme) {
            let s = self.theme.density.scale;
            out.extend((0..self.desk_widgets()).filter_map(|i| crate::homewidgets::card_of(self.deskw.items[i].kind, self.deskw.rect(i), s)).map(|(r, radius)| (r, radius, g)));
        }
        if icon_plate() == leafy_core::config::IconPlate::Glass {
            let g = plate_glass(&self.theme);
            out.extend(self.desk.plates().into_iter().map(|r| (r, if self.theme.sharp { 0.0 } else { r.w * 0.5 }, g)));
        }
        out
    }

    /// One widget, `k` picture pixels to a desktop one.
    pub fn paint_desk_widget(&mut self, i: usize, k: f32, scene: &mut Scene) {
        let mut ctx = self.widget_ctx(&self.bar_data());
        if let crate::homewidgets::Card::Glass(_) = ctx.card {
            // The compositor's, under the picture (`desk_glass`).
            ctx.card = if self.theme.window_backdrops { crate::homewidgets::Card::Bare } else { crate::homewidgets::Card::Solid };
        }
        let r = self.deskw.rect(i);
        let (r, s) = (Rect::new(0.0, 0.0, r.w * k, r.h * k), self.theme.density.scale * k);
        crate::homewidgets::paint(self.deskw.items[i].kind, r, &ctx, &self.theme, &mut self.text, &mut self.quads, scene, s, self.config.theme.icon_weight);
        if self.deskw.hover == Some(i) {
            // The corner that resizes it.
            for n in 0..3 {
                for m in 0..3 - n {
                    let d = 3.0 * s;
                    let at = |j: i32| (12.0 + j as f32 * 5.0) * s;
                    scene.push_solid(Rect::new(r.right() - at(n) - d, r.bottom() - at(m) - d, d, d), d * 0.5, self.theme.roles.on_surface_variant.with_alpha(0.8));
                }
            }
        }
    }

    /// Every three seconds, and only while there is a widget to show it.
    fn read_system(&mut self, now: Instant) {
        use crate::homewidgets::Kind;
        let shown = if self.config.theme.tablet_mode {
            self.home.items.iter().any(|i| i.id == Kind::System.id())
        } else {
            !self.wallpaper_covered() && self.deskw.items.iter().any(|i| i.kind == Kind::System)
        };
        if !shown || cfg!(test) || self.system.2.is_some_and(|t| now.saturating_duration_since(t) < Duration::from_millis(2900)) {
            return;
        }
        let read = |p| std::fs::read_to_string(p).unwrap_or_default();
        let ticks: Vec<u64> = read("/proc/stat").lines().next().unwrap_or("").split_whitespace().skip(1).take(8).filter_map(|v| v.parse().ok()).collect();
        let all: u64 = ticks.iter().sum();
        // Idle and waiting for a disk.
        let idle = ticks.iter().skip(3).take(2).sum::<u64>();
        let mem = read("/proc/meminfo");
        let kib = |name: &str| mem.lines().find_map(|l| l.strip_prefix(name)?.split_whitespace().next()?.parse::<f32>().ok()).unwrap_or(0.0);
        let was = self.system.1;
        let (d_all, d_idle) = (all.saturating_sub(was.0), idle.saturating_sub(was.1));
        let cpu = if was.0 == 0 || d_all == 0 { 0.0 } else { 1.0 - d_idle as f32 / d_all as f32 };
        self.system = ((cpu.clamp(0.0, 1.0), 1.0 - kib("MemAvailable:") / kib("MemTotal:").max(1.0)), (all, idle), Some(now));
    }

    /// A button of the media widget goes in and springs back.
    fn widget_pressed(&mut self, hit: crate::homewidgets::Hit) {
        use crate::homewidgets::Hit;
        if let Some(i) = [Hit::Prev, Hit::Play, Hit::Next].iter().position(|h| *h == hit) {
            self.media_press.hit(i);
        }
    }

    fn widget_tap(&mut self, hit: crate::homewidgets::Hit) -> Option<Action> {
        use crate::homewidgets::Hit;
        self.widget_pressed(hit);
        let cmd = match hit {
            Hit::Prev => "playerctl previous",
            Hit::Play => "playerctl play-pause",
            Hit::Next => "playerctl next",
            Hit::Search => {
                self.open_launcher();
                return None;
            }
            Hit::Tap(id) => return self.addon_tap(id),
            Hit::At(id, x, y) => {
                let item = crate::addons::touched(id, x as f32, y as f32)?;
                return self.run_addon(&item);
            }
            Hit::Toy(toy, of) => {
                self.toys.tap(toy, of);
                return None;
            }
            Hit::None => return None,
        };
        Some(Action::Spawn(cmd.into()))
    }

    fn run_desk_menu(&mut self, item: crate::drawer::MenuItem) -> Option<Action> {
        use crate::drawer::MenuItem;
        match item {
            MenuItem::Terminal => {
                let dir = crate::desk::dir();
                return Some(Action::Spawn(format!("sh -c 'cd \"$1\" && exec {}' sh {}", apps::terminal(), leafy_core::proc::quote(&dir.to_string_lossy()))));
            }
            MenuItem::Widgets => {
                let all: Vec<MenuItem> = crate::homewidgets::Kind::all().into_iter().map(MenuItem::Widget).collect();
                self.desk_menu(&all);
            }
            MenuItem::Widget(kind) => {
                let (x, y) = self.deskw.at;
                self.deskw.add(kind, x, y);
            }
            MenuItem::DropWidget => {
                if let Some(i) = self.deskw.menu.take() {
                    self.deskw.remove(i);
                }
            }
            MenuItem::Wallpaper => self.launch_app("walls", None),
            MenuItem::Settings => self.launch_app("settings", None),
            _ => {
                let out = self.desk.run(item);
                return self.desk_out(out, 0.0, 0.0);
            }
        }
        None
    }

    /// A shortcut to an app in the Desktop folder.
    fn add_to_desk(&mut self, app: usize) {
        use std::os::unix::fs::PermissionsExt;
        let Some(e) = self.apps.entries.get(app) else { return };
        let line = |s: &str| s.replace(['\n', '\r'], " ");
        let text = format!("[Desktop Entry]\nType=Application\nName={}\nExec={}\nIcon={}\nTerminal={}\n", line(&e.name), line(&e.exec), line(&e.icon), e.terminal);
        let dir = crate::desk::dir();
        let path = leafy_core::fsio::free_copy_path(&dir, &format!("{}.desktop", e.name.replace('/', "-")));
        let made = std::fs::create_dir_all(&dir).and_then(|_| leafy_core::fsio::save(&path, text.as_bytes())).and_then(|_| std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)));
        if let Err(e) = made {
            self.notify(leafy_core::i18n::t("Desktop"), &e.to_string());
        }
    }

    fn run_icon_menu(&mut self, item: crate::drawer::MenuItem, app: usize) -> Option<Action> {
        use crate::drawer::MenuItem;
        if app == usize::MAX {
            return self.run_desk_menu(item);
        }
        if self.config.theme.tablet_mode && self.launcher.open && item != MenuItem::Close {
            return self.drawer_event(crate::drawer::DrawerEvent::Item(item, app));
        }
        let entry = self.apps.entries.get(app)?;
        match item {
            MenuItem::Open => {
                let cmd = apps::launch_command(entry, apps::terminal_exec());
                self.close_launcher();
                return Some(Action::Spawn(cmd));
            }
            MenuItem::Rename | MenuItem::Hide => self.app_choice(item, app),
            MenuItem::Uninstall => {
                let arg = format!("remove {}", entry.id);
                self.launch_app("store", Some(&arg));
            }
            MenuItem::Close => {
                for id in self.windows_of(app) {
                    self.pending_actions.push(Action::CloseWindow(id));
                }
            }
            MenuItem::OnTop(on) | MenuItem::Everywhere(on) => {
                let ids = self.app_ids_of(app);
                let list = if matches!(item, MenuItem::OnTop(_)) { &mut self.config.on_top } else { &mut self.config.everywhere };
                list.retain(|a| !ids.contains(a));
                if !on {
                    list.extend(ids);
                }
                self.settings_changed();
            }
            MenuItem::Dock => self.toggle_dock_pin(app),
            MenuItem::AddDesk => self.add_to_desk(app),
            // A running app is taken as it is; another one starts there.
            MenuItem::Split | MenuItem::Bubble | MenuItem::AddHome => {
                self.tablet.hide_taskbar();
                let open = self.windows_of(app).last().copied();
                match (item, open) {
                    (MenuItem::Bubble, Some(id)) => self.start_bubble(id),
                    (MenuItem::Split, Some(id)) if self.wm.focused().is_some_and(|f| f != id && !self.bubbles.has(f)) => {
                        if let Some(first) = self.wm.focused() {
                            self.start_split(first, id);
                        }
                    }
                    _ => return self.drawer_event(crate::drawer::DrawerEvent::Item(item, app)),
                }
            }
            MenuItem::Pin | MenuItem::Unpin => self.start_menu.toggle_pin(app, &self.apps),
            _ => {}
        }
        None
    }

    /// Hide an app from the lists, or ask for another name for it.
    fn app_choice(&mut self, item: crate::drawer::MenuItem, app: usize) {
        let Some((id, name)) = self.apps.entries.get(app).map(|e| (e.id.clone(), e.name.clone())) else { return };
        if item == crate::drawer::MenuItem::Rename {
            // The settings window has the field for it (and the keyboard).
            self.launch_app("settings", Some(&format!("rename:{id}={name}")));
            return;
        }
        if self.dock_pinned(app) {
            self.toggle_dock_pin(app);
        }
        self.config.theme.apps_hidden.retain(|h| h.0 != id);
        self.config.theme.apps_hidden.push((id, name.clone()));
        self.settings_changed();
        self.notify(&leafy_core::i18n::t("%s is hidden").replace("%s", &name), leafy_core::i18n::t("Settings, Apps brings it back"));
    }

    pub fn toggle_dock_pin(&mut self, app: usize) {
        let Some(entry) = self.apps.entries.get(app).cloned() else { return };
        let pinned_now = self.dock_pinned(app);
        let Some((bar_id, spec_id, raw)) = self.config.bars.iter().find_map(|b| {
            b.widgets().find(|w| w.kind == "dock").map(|w| (b.id.clone(), w.id.clone(), w.get("pinned").unwrap_or("").to_string()))
        }) else {
            return;
        };
        let mut pins: Vec<String> = raw.split(',').map(|p| p.trim().to_string()).filter(|p| !p.is_empty()).collect();
        if pinned_now {
            // Drop the pin that found this app (any of its alternatives).
            let single = |p: &str| {
                let one = WidgetSpec { props: vec![("pinned".into(), p.to_string())], ..WidgetSpec::new("dock") };
                dock_entry_indices(&self.apps, &[], &one).contains(&app)
            };
            pins.retain(|p| !single(p));
        } else {
            pins.push(entry.id.clone());
        }
        self.set_dock_pins(&bar_id, &spec_id, pins);
    }

    /// Icons were moved on the dock.
    fn keep_dock_order(&mut self, order: &[usize], moved: usize) {
        let Some(id) = self.apps.entries.get(moved).map(|e| e.id.clone()) else { return };
        let Some((bar_id, spec_id, raw)) = self.config.bars.iter().find_map(|b| {
            b.widgets().find(|w| w.kind == "dock").map(|w| (b.id.clone(), w.id.clone(), w.get("pinned").unwrap_or("").to_string()))
        }) else {
            return;
        };
        let pins: Vec<(String, Option<usize>)> = raw
            .split(',')
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .map(|p| {
                let one = WidgetSpec { props: vec![("pinned".into(), p.to_string())], ..WidgetSpec::new("dock") };
                (p.to_string(), dock_entry_indices(&self.apps, &[], &one).first().copied())
            })
            .collect();
        let after = crate::dockdrag::pins_after(order, moved, &id, &pins);
        if !after.iter().eq(pins.iter().map(|p| &p.0)) {
            self.set_dock_pins(&bar_id, &spec_id, after);
        }
    }

    fn set_dock_pins(&mut self, bar_id: &str, spec_id: &str, pins: Vec<String>) {
        let value = pins.join(",");
        let key = format!("{bar_id}.{spec_id}");
        match self.config.widget_props.iter_mut().find(|(k, _)| *k == key) {
            Some((_, props)) => {
                props.retain(|(k, _)| k != "pinned");
                props.push(("pinned".into(), value));
            }
            None => self.config.widget_props.push((key, vec![("pinned".into(), value)])),
        }
        self.settings_changed();
    }

    /// Act on what the home screen reported.
    fn home_event(&mut self, event: crate::home::Event) {
        use crate::home::{Event, MenuAction};
        match event {
            Event::None => {}
            Event::Tap => {
                let twice = self.home_tap.replace(Instant::now()).is_some_and(|t| t.elapsed() < Duration::from_millis(350));
                if twice && self.config.theme.tap_sleep {
                    self.home_tap = None;
                    self.lock.lock();
                    self.sleep_asked = true;
                }
            }
            Event::Launch(id) => {
                if let Some(entry) = self.apps.entries.iter().find(|e| e.id == id) {
                    let cmd = apps::launch_command(entry, apps::terminal_exec());
                    self.pending_actions.push(Action::Spawn(cmd));
                }
            }
            Event::Menu(MenuAction::Wallpaper) => self.open_settings_at(Some(settings::Section::Wallpaper)),
            Event::Menu(MenuAction::HomeSettings) => self.open_settings_at(Some(settings::Section::Tablet)),
            Event::Menu(MenuAction::Edit) | Event::Menu(MenuAction::Widgets) => {}
            Event::Typing(on) => {
                if on {
                    self.osk_show(crate::osk::Purpose::Text, false, None);
                } else {
                    self.osk_hide();
                }
            }
            Event::Grid(cols, rows) => {
                if let Some(l) = self.home.layout {
                    let t = &mut self.config.theme;
                    if cols != 0 {
                        t.home_cols = (l.cols as i32 + cols).clamp(3, 12) as u8;
                    }
                    if rows != 0 {
                        t.home_rows = (l.rows as i32 + rows).clamp(2, 10) as u8;
                    }
                    self.settings_changed();
                }
            }
            Event::Widget(hit) => {
                let action = self.widget_tap(hit);
                self.pending_actions.extend(action);
            }
        }
    }

    /// Act on what the all-apps sheet reported.
    fn drawer_event(&mut self, event: crate::drawer::DrawerEvent) -> Option<Action> {
        use crate::drawer::{DrawerEvent, MenuItem};
        let launch = |shell: &mut Shell, app: usize| -> Option<Action> {
            let entry = shell.apps.entries.get(app)?;
            let cmd = apps::launch_command(entry, apps::terminal_exec());
            if shell.split.adding.is_some() {
                shell.tablet.pending_place = Some((crate::tablet::Placement::Split, Instant::now()));
            }
            shell.close_launcher();
            Some(Action::Spawn(cmd))
        };
        match event {
            DrawerEvent::None => Some(Action::Handled),
            DrawerEvent::Typing => {
                self.osk_show(crate::osk::Purpose::Text, false, None);
                Some(Action::Handled)
            }
            DrawerEvent::Close => {
                self.close_launcher();
                Some(Action::CloseLauncher)
            }
            DrawerEvent::Launch(app) | DrawerEvent::Item(MenuItem::Open, app) => launch(self, app),
            DrawerEvent::Item(MenuItem::Split, app) => {
                self.tablet.pending_place = Some((crate::tablet::Placement::Split, Instant::now()));
                launch(self, app)
            }
            DrawerEvent::Item(MenuItem::Bubble, app) => {
                self.tablet.pending_place = Some((crate::tablet::Placement::Bubble, Instant::now()));
                launch(self, app)
            }
            DrawerEvent::Item(MenuItem::Dock, app) => {
                self.toggle_dock_pin(app);
                Some(Action::Handled)
            }
            DrawerEvent::Item(item @ (MenuItem::Rename | MenuItem::Hide), app) => {
                self.app_choice(item, app);
                Some(Action::Handled)
            }
            DrawerEvent::Item(MenuItem::Uninstall, app) => {
                let id = self.apps.entries.get(app).map(|e| e.id.clone())?;
                self.launch_app("store", Some(&format!("remove {id}")));
                Some(Action::CloseLauncher)
            }
            DrawerEvent::Item(MenuItem::AddHome, app) => {
                if let Some(id) = self.apps.entries.get(app).map(|e| e.id.clone()) {
                    if self.home.add(&id) {
                        self.home.save();
                    }
                }
                // Back home, where it now is.
                self.close_launcher();
                Some(Action::CloseLauncher)
            }
            // The desktop's own rows.
            DrawerEvent::Item(_, _) => Some(Action::Handled),
        }
    }

    /// Android 16 tablet dual shade: the left half of the status bar opens
    /// the notifications, the right half quick settings.
    pub fn open_shade(&mut self, x: f32) {
        let screen = self.full_screen();
        if self.config.theme.tablet_mode && !self.config.theme.split_shade {
            self.open_cc();
            return;
        }
        if x < screen.x + screen.w * 0.5 {
            self.open_calendar();
        } else {
            self.open_cc();
        }
    }

    /// Tablet mode on its home screen: no app up, nothing over the wallpaper.
    pub fn tablet_home(&self) -> bool {
        self.config.theme.tablet_mode
            && !self.lock.open
            && !self.tablet.recents_open
            && !self.launcher.open
            && !self.cc.open
            && !self.wm.active_windows().any(|w| !w.minimized && !w.closing && !self.bubbles.has(w.id))
    }

    /// Android home: every app on this workspace goes away.
    pub fn go_home(&mut self) {
        if self.tablet.recents_open {
            self.close_recents(None);
        }
        let ids: Vec<WindowId> = self
            .wm
            .active_windows()
            .filter(|w| !w.minimized && !w.closing)
            .map(|w| w.id)
            .collect();
        for id in ids {
            self.wm.set_minimized(id, true);
        }
    }

    /// Recents opens: the current app shrinks into its card.
    pub fn open_recents(&mut self) {
        if self.tablet.recents_open {
            return;
        }
        self.tablet.recents_open = true;
        self.tablet.hide_taskbar();
        let hero = self
            .wm
            .focused()
            .and_then(|id| self.wm.window(id))
            .filter(|w| !w.minimized && !w.closing)
            .map(|w| w.id);
        self.recents.opened(hero);
    }

    /// Recents closes; `hero` (if any) grows back into its window.
    pub fn close_recents(&mut self, hero: Option<WindowId>) {
        self.tablet.recents_open = false;
        self.recents.hero = hero;
        if let Some(id) = hero {
            let _ = self.wm.set_minimized(id, false);
            self.wm.focus(id);
        }
    }

    fn recents_event(&mut self, event: crate::recents::Event) {
        match event {
            crate::recents::Event::None => {}
            crate::recents::Event::Open(id) => self.close_recents(Some(id)),
            crate::recents::Event::Close(id) => {
                // A flicked pair goes together; from the options, one app.
                self.pending_actions.push(Action::CloseWindow(id));
                if let Some(other) = self.split.partner(id).filter(|_| self.recents.flew(id)) {
                    self.pending_actions.push(Action::CloseWindow(other));
                }
            }
            crate::recents::Event::Pair(first, second) => {
                self.start_split(first, second);
                self.close_recents(Some(second));
            }
            crate::recents::Event::Bubble(id) => {
                self.close_recents(None);
                self.start_bubble(id);
            }
            crate::recents::Event::Unsplit(id) => {
                self.end_split(Some(id));
                self.close_recents(Some(id));
            }
            crate::recents::Event::AllApps(id) => {
                self.close_recents(None);
                self.go_home();
                self.open_launcher();
                self.split.adding = Some(id);
                self.tablet.pending_place = Some((crate::tablet::Placement::Split, Instant::now()));
            }
            crate::recents::Event::CloseAll(ids) => {
                for id in ids {
                    self.pending_actions.push(Action::CloseWindow(id));
                    if let Some(other) = self.split.partner(id) {
                        self.pending_actions.push(Action::CloseWindow(other));
                    }
                }
                self.close_recents(None);
                self.go_home();
            }
            crate::recents::Event::Home => {
                self.close_recents(None);
                self.go_home();
            }
        }
    }

    /// Apps in recents, newest first, and each one's entry in the app index
    /// (for its icon).
    pub fn recent_entries(&self) -> (Vec<crate::recents::Entry>, Vec<(WindowId, Option<usize>)>) {
        let active = self.wm.active_workspace();
        let mut out = Vec::new();
        let mut apps = Vec::new();
        for w in self.wm.windows().iter().rev() {
            if w.workspace != active || w.closing || w.transient || w.rect.is_empty() || self.bubbles.has(w.id) {
                continue;
            }
            let app = self.apps.entries.iter().position(|e| entry_matches(e, &w.app_id));
            let name = app
                .map(|i| self.apps.entries[i].name.clone())
                .unwrap_or_else(|| if w.title.is_empty() { w.app_id.clone() } else { w.title.clone() });
            apps.push((w.id, app));
            // Two apps in split screen are one card.
            if let Some(other) = self.split.partner(w.id).filter(|_| self.recents.picking.is_none_or(|p| !self.split.has(p))) {
                let e: &mut crate::recents::Entry = match out.iter().position(|e: &crate::recents::Entry| e.id == other) {
                    Some(i) => &mut out[i],
                    None => {
                        out.push(crate::recents::Entry { id: w.id, name: String::new(), rect: self.work_area(), parts: Vec::new() });
                        out.last_mut().unwrap()
                    }
                };
                e.name = if e.name.is_empty() { name.clone() } else { format!("{} + {name}", e.name) };
                e.parts.push((w.id, name, w.rect));
                e.parts.sort_by(|a, b| (a.2.x + a.2.y).total_cmp(&(b.2.x + b.2.y)));
                continue;
            }
            out.push(crate::recents::Entry { id: w.id, name, rect: w.rect, parts: Vec::new() });
        }
        // (A lone half: its partner is on its way out.)
        for e in out.iter_mut().filter(|e| e.parts.len() == 1) {
            e.parts.clear();
        }
        (out, apps)
    }

    /// How opaque the compositor draws the windows: they give way to their
    /// pictures while recents opens, and come back as it closes.
    pub fn windows_alpha(&self) -> f32 {
        if !self.config.theme.tablet_mode {
            return 1.0;
        }
        let t = self.tablet.recent_t();
        // A card picked: its picture grows into the app, so the windows
        // wait until it lands (they used to fade in full size behind it).
        if !self.tablet.recents_open && self.recents.hero.is_some() && t > 0.001 {
            return 0.0;
        }
        1.0 - t
    }

    /// Window pictures for the recents cards, back to front (empty when
    /// recents is closed).
    pub fn window_thumbs(&self) -> &[crate::recents::Thumb] {
        // The compositor draws them over the shell: never over the shade.
        if self.cc.sheet && self.cc.visible() {
            return &[];
        }
        &self.recent_thumbs
    }

    /// Android quick switch along the handle: `previous` brings back the app
    /// used before the current one (so two swipes go back and forth); the
    /// other way goes to the least recent one.
    pub fn quick_switch(&mut self, previous: bool) {
        // Stacking order, bottom to top; minimized apps are recent apps too.
        let active = self.wm.active_workspace();
        let order: Vec<WindowId> = self
            .wm
            .windows()
            .iter()
            .filter(|w| w.workspace == active && !w.closing && !w.transient && !self.bubbles.has(w.id))
            .map(|w| w.id)
            .collect();
        if order.len() < 2 {
            return;
        }
        let current = self.wm.focused().filter(|id| order.contains(id)).unwrap_or(*order.last().unwrap());
        let others: Vec<WindowId> = order.iter().copied().filter(|id| *id != current).collect();
        let target = if previous { *others.last().unwrap() } else { others[0] };
        self.wm.set_minimized(target, false);
        self.wm.focus(target);
        self.wm.raise(target);
    }

    /// The song popup, out of the bar's song element.
    pub fn toggle_media_pop(&mut self) {
        let open = !self.media_pop.open && !self.media.is_empty();
        self.clip_panel.close();
        self.tray_open = false;
        self.alt_tab.cancel();
        self.calendar.open = false;
        self.power.open = false;
        self.cc.open = false;
        self.search_panel.open = false;
        self.close_launcher();
        self.media_pop.close();
        self.media_pop.open = open;
    }

    pub fn open_cc(&mut self) {
        self.tray_open = false;
        self.alt_tab.cancel();
        self.calendar.open = false;
        self.cc.open = true;
        self.power.open = false;
        self.clip_panel.close();
        self.media_pop.close();
        self.notes.open = false;
        self.tasks.open = false;
        self.gallery.open = false;
        self.calc.open = false;
        self.game.open = false;
        self.files.open = false;
        self.music.open = false;
        self.settings.open = false;
        self.search_panel.open = false;
        self.close_launcher();
        self.home.leave();
        // Tablet: one sheet, the notifications under the tiles.
        if self.config.theme.tablet_mode && !self.config.theme.split_shade {
            if self.tablet.recents_open {
                self.close_recents(None);
            }
            self.cc.sheet = true;
            self.cc.set_short(true);
            self.cc.emerge_from = None;
            self.calendar.open_at(self.dt);
            self.calendar.attached = Some(cc::layout_for(self.screen, self.theme.density.scale, &self.cc, None).panel);
        }
    }

    pub fn open_search(&mut self) {
        self.alt_tab.cancel();
        self.calendar.open = false;
        self.notes.open = false;
        self.tasks.open = false;
        self.gallery.open = false;
        self.calc.open = false;
        self.game.open = false;
        self.files.open = false;
        self.search_panel.open = true;
        self.search_panel.bar = false;
        self.apps.refresh_if_stale(APP_INDEX_MAX_AGE);
        self.search_panel.query.clear();
        self.search_panel.hits.clear();
        self.search_panel.selected = 0;
        self.search_panel.opened_at = Some(Instant::now());
        self.search_panel.spring.set_target(1.0);
        self.cc.open = false;
        self.power.open = false;
        self.clip_panel.close();
        self.media_pop.close();
        self.music.open = false;
        self.settings.open = false;
        self.close_launcher();
        self.refresh_search();
    }

    pub fn close_search(&mut self) {
        self.search_panel.open = false;
        self.search_panel.spring.set_target(0.0);
        self.search_panel.selected = 0;
        self.file_generation = self.file_generation.wrapping_add(1);
        self.file_due = None;
    }

    /// Debounce a file walk. The actual scan runs on a worker thread, so
    /// typing never waits for the disk.
    fn queue_file_search(&mut self, query: &str) {
        // A search under way is let finish (its answer is then too old to
        // use); the next one starts after it.
        self.file_generation = self.file_generation.wrapping_add(1);
        if query.trim().chars().count() >= 2 {
            self.file_due = Some(Instant::now() + Duration::from_millis(220));
        } else {
            self.file_due = None;
        }
    }

    fn poll_file_search(&mut self, now: Instant) {
        if let Some(due) = self.file_due {
            if now >= due && !self.file_busy {
                self.file_due = None;
                self.file_busy = true;
                let generation = self.file_generation;
                let query = self.search_panel.query.trim().to_string();
                let (tx, rx) = std::sync::mpsc::channel();
                self.file_rx = Some(rx);
                std::thread::spawn(move || {
                    let hits = walk_files(&query);
                    let _ = tx.send(FileSearchDone {
                        generation,
                        query,
                        hits,
                    });
                });
            }
        }
        let done = self
            .file_rx
            .as_ref()
            .and_then(|rx| rx.try_recv().ok());
        let Some(done) = done else { return };
        self.file_rx = None;
        self.file_busy = false;
        if done.generation != self.file_generation
            || !self.search_panel.open
            || self.search_panel.query.trim() != done.query
            || done.query.is_empty()
        {
            return;
        }
        let mut hits = std::mem::take(&mut self.search_panel.hits);
        // Glitter: apps, windows, settings, files, then system actions.
        let insert_at = hits.iter().position(|h| matches!(h, SearchHit::Power(_) | SearchHit::Web(_))).unwrap_or(hits.len());
        let files: Vec<SearchHit> = done
            .hits
            .into_iter()
            .map(|(is_dir, path)| SearchHit::File { path, is_dir })
            .collect();
        hits.splice(insert_at..insert_at, files);
        trim_hits(&mut hits, self.search_rows());
        self.search_panel.hits = hits;
        if self.search_panel.selected >= self.search_panel.hits.len() {
            self.search_panel.selected = 0;
        }
    }

    /// Settings is a real window (`leafy-app settings`): the frame, the
    /// dock entry and the open animation every app gets.
    pub fn open_settings(&mut self) {
        self.open_settings_at(None);
    }

    pub fn open_settings_at(&mut self, section: Option<settings::Section>) {
        self.open_settings_page(section.map(|s| format!("{s:?}").to_lowercase()));
    }

    /// `page` or `page/Name of an option`.
    fn open_settings_page(&mut self, page: Option<String>) {
        self.alt_tab.cancel();
        self.cc.close();
        self.settings.open = false;
        self.launch_app("settings", page.as_deref());
    }

    /// The settings pages drawn by the shell itself (previews and tests).
    pub fn open_settings_panel(&mut self) {
        self.alt_tab.cancel();
        self.cc.open = false;
        self.power.open = false;
        self.clip_panel.close();
        self.media_pop.close();
        self.notes.open = false;
        self.tasks.open = false;
        self.gallery.open = false;
        self.calc.open = false;
        self.game.open = false;
        self.files.open = false;
        self.search_panel.open = false;
        self.settings.open = true;
        self.music.open = false;
        self.settings.section = settings::Section::Appearance;
        self.settings.selected = 0;
        self.close_launcher();
    }

    /// Keyboard entry point. Shared by every backend so the settings window and
    /// the launcher behave identically on DRM and nested.
    pub fn set_ctrl(&mut self, down: bool, shift: bool) {
        self.ctrl_down = down;
        self.shift_held = shift;
    }

    /// For shortcuts: Alt itself (not AltGr or Super), and the pressed key
    /// without Shift, in Latin letters.
    pub fn set_chord(&mut self, alt: bool, base: Option<u32>) {
        (self.chord_alt, self.base_key) = (alt, base);
    }

    /// The window of shortcuts waits for a key: the shell and the remaps
    /// leave them all to it. Not for long, should it hang.
    pub fn keys_raw(&self) -> bool {
        self.raw_until.is_some_and(|t| Instant::now() < t)
            && !self.lock.open
            && !self.auth.open
            && self.wm.focused().and_then(|id| self.wm.window(id)).is_some_and(|w| w.app_id == "leafy-settings" && !w.minimized)
    }

    /// A key went by unseen: letting go of Super must not open Start.
    pub fn key_passed(&mut self) {
        self.meta_chord = true;
    }

    pub fn key(&mut self, keysym: u32, pressed: bool) -> Key {
        // The volume, brightness and player row works everywhere, on the
        // lock screen too. Held, the first two go on.
        if let Some(key) = crate::osd::media_key(keysym) {
            use crate::osd::MediaKey;
            self.meta_chord = true;
            if pressed {
                self.press_media_key(key);
                self.media_hold = matches!(key, MediaKey::Volume(_) | MediaKey::Brightness(_)).then(|| (keysym, Instant::now() + MEDIA_DELAY));
            } else {
                self.media_hold = None;
            }
            return Key::Handled;
        }
        // An open context menu takes Escape before the app behind it.
        if pressed && keysym == 0xff1b && self.icon_menu.take().is_some() {
            return Key::Handled;
        }
        // Alt tracking for Alt+Tab must run before the release early-out:
        // letting go of Alt is what commits the AltTab overlay (Glitter
        // AltTab.qml watches Alt/Meta/AltGr release with a 50 ms timer).
        const ALT_L: u32 = 0xffe9;
        const ALT_R: u32 = 0xffea;
        const META_L: u32 = 0xffe7;
        const META_R: u32 = 0xffe8;
        // What the Windows key really sends.
        const SUPER_L: u32 = 0xffeb;
        const SUPER_R: u32 = 0xffec;
        const ALTGR: u32 = 0xfe03;
        // Super (Meta) alone opens the start menu; Super+key runs a shortcut.
        if matches!(keysym, META_L | META_R | SUPER_L | SUPER_R) {
            if pressed {
                self.meta_down = true;
                self.meta_chord = false;
                self.alt_down = true; // Super+Tab also cycles windows
                return Key::Unhandled;
            }
            self.meta_down = false;
            self.alt_down = false;
            self.alttab_last_release = Some(Instant::now());
            if self.alt_tab.open {
                let id = self.alt_tab.commit();
                if let Some(id) = id {
                    self.wm.focus(id);
                }
                return Key::Handled;
            }
            if !self.meta_chord {
                if self.launcher.open {
                    self.close_launcher();
                    return Key::Run(Action::CloseLauncher);
                }
                self.open_launcher();
                return Key::Run(Action::ToggleLauncher);
            }
            return Key::Handled;
        }
        let is_alt = matches!(keysym, ALT_L | ALT_R | ALTGR);
        if is_alt {
            if pressed {
                self.alt_down = true;
                return Key::Unhandled; // let the client see plain Alt presses
            }
            self.alt_down = false;
            self.alttab_last_release = Some(Instant::now());
            if self.alt_tab.open {
                let id = self.alt_tab.commit();
                if let Some(id) = id {
                    self.wm.focus(id);
                }
            }
            return Key::Handled;
        }
        if !pressed {
            return Key::Unhandled;
        }
        // The character this key types, if any (every text field below takes
        // it; `None` for function keys, arrows, modifiers).
        let typed = keysym_char(keysym);
        const ESCAPE: u32 = 0xff1b;
        const RETURN: u32 = 0xff0d;
        const KP_ENTER: u32 = 0xff8d;
        const SPACE: u32 = 0x0020;
        const TAB: u32 = 0xff09;
        const BACKTAB: u32 = 0xff15;
        const BACKSPACE: u32 = 0xff08;
        const UP: u32 = 0xff52;
        const DOWN: u32 = 0xff54;
        const LEFT: u32 = 0xff51;
        const RIGHT: u32 = 0xff53;
        const HOME: u32 = 0xff50;
        const END: u32 = 0xff57;
        const DELETE: u32 = 0xffff;
        const PAGEUP: u32 = 0xff55;
        const PAGEDOWN: u32 = 0xff56;

        // Lock screen is modal: nothing else gets keys while open — not the
        // shell's shortcuts and not the window behind it. Arrows, F-keys,
        // Delete and Ctrl/Alt chords used to fall through to the focused
        // client of the locked session.
        if self.lock.open {
            self.lock.activity();
            match keysym {
                RETURN | KP_ENTER => self.lock.submit(),
                BACKSPACE => self.lock.backspace(),
                ESCAPE if self.lock.is_login() && self.lock.password.is_empty() && !leafy_core::login::on() => self.close_login(),
                ESCAPE => {
                    self.lock.clear();
                    self.lock.press_beside();
                }
                LEFT | RIGHT | UP | DOWN | TAB if self.lock.is_login() => {
                    let step = |minus: u32, plus: u32| (keysym == plus) as i32 - (keysym == minus) as i32;
                    self.lock.arrow(step(LEFT, RIGHT), step(UP, DOWN), keysym == TAB);
                }
                _ => {
                    if let Some(c) = typed {
                        self.lock.push_char(c);
                    }
                }
            }
            return Key::Handled;
        }

        // The password dialog is modal too.
        if self.auth.open {
            match keysym {
                RETURN | KP_ENTER => self.auth.submit(),
                BACKSPACE => self.auth.backspace(),
                ESCAPE => self.auth_cancel(),
                _ => {
                    if let Some(c) = typed {
                        self.auth.push_char(c);
                    }
                }
            }
            return Key::Handled;
        }

        if self.home.folder_open && self.tablet_home() && self.home.key(keysym, typed) {
            if self.home.naming.is_none() {
                self.osk_hide();
            }
            return Key::Handled;
        }

        // The user's own shortcuts, before the built-in ones.
        if !self.alt_tab.open && !self.shot.picking {
            if let Some(handled) = self.run_binding(keysym, true) {
                return handled;
            }
        }

        // Print: a screenshot of the screen; Super+Print and Super+Shift+S
        // (as on Windows): of an area. While
        // the area is picked, Escape gives up.
        const PRINT: u32 = 0xff61;
        if keysym == PRINT {
            if self.meta_down {
                self.meta_chord = true;
                self.shot.start_picking();
                return Key::Handled;
            }
            return Key::Run(Action::Screenshot { region: None, delay_ms: 0 });
        }
        if self.meta_down && matches!(keysym, 0x53 | 0x73) && self.shift_held {
            self.meta_chord = true;
            self.shot.start_picking();
            return Key::Handled;
        }
        // Ctrl+Escape (with Shift too, as on Windows): the task manager.
        if self.ctrl_down && keysym == ESCAPE {
            self.launch_app("monitor", None);
            return Key::Handled;
        }
        // Super+F6 clicks, Super+F8 records, Super+F9 plays (Glitter's keys).
        const F6: u32 = 0xffc3;
        const F7: u32 = 0xffc4;
        if self.meta_down && keysym == F7 {
            self.meta_chord = true;
            self.config.access.mouse_keys = !self.config.access.mouse_keys;
            return Key::Handled;
        }
        const F8: u32 = 0xffc5;
        const F9: u32 = 0xffc6;
        if self.meta_down && matches!(keysym, F6 | F8 | F9) {
            self.meta_chord = true;
            return Key::Run(Action::Macro(if keysym == F6 { "click" } else if keysym == F8 { "record" } else { "play" }.into()));
        }
        if self.shot.picking {
            if keysym == ESCAPE {
                self.shot.cancel();
            }
            return Key::Handled;
        }

        if self.desk.focus && !self.overlay_open() && !self.meta_down {
            let out = self.desk.key(keysym, typed, self.ctrl_down, !self.ctrl_down && !self.alt_down);
            if out != crate::desk::Out::None {
                return self.desk_out(out, 0.0, 0.0).map_or(Key::Handled, Key::Run);
            }
        }
        if self.console.open && !self.meta_down {
            use crate::gamepad::Dir;
            let event = match keysym {
                UP => self.console.nav(Dir::Up),
                DOWN => self.console.nav(Dir::Down),
                LEFT => self.console.nav(Dir::Left),
                RIGHT => self.console.nav(Dir::Right),
                RETURN | KP_ENTER | SPACE => self.console.ok(Instant::now()),
                ESCAPE | BACKSPACE => self.console.back(),
                PAGEUP => {
                    self.console.step_cat(-1);
                    crate::console::Event::None
                }
                PAGEDOWN => {
                    self.console.step_cat(1);
                    crate::console::Event::None
                }
                TAB => crate::console::Event::NextLayout,
                _ => crate::console::Event::None,
            };
            return self.console_event(event).map_or(Key::Handled, Key::Run);
        }

        // AltTab overlay is modal while open (Glitter AltTab.qml).
        if self.alt_tab.open {
            return match keysym {
                TAB | RIGHT => {
                    self.alt_tab.step(&self.wm, 1);
                    Key::Handled
                }
                BACKTAB | LEFT => {
                    self.alt_tab.step(&self.wm, -1);
                    Key::Handled
                }
                ESCAPE => {
                    self.alt_tab.cancel();
                    Key::Handled
                }
                RETURN | KP_ENTER => {
                    let id = self.alt_tab.commit();
                    if let Some(id) = id {
                        self.wm.focus(id);
                    }
                    Key::Handled
                }
                _ => Key::Unhandled,
            };
        }
        // Alt held + Tab opens the overlay (first press lands on index 1).
        if self.alt_down && keysym == TAB {
            self.alt_tab.step(&self.wm, 1);
            return if self.alt_tab.open { Key::Handled } else { Key::Unhandled };
        }
        // Super shortcuts (`[keys]` defaults). The shell used to parse them
        // but never match them, so Super+D/Return did nothing.
        if self.meta_down {
            self.meta_chord = true;
            return self.run_binding(keysym, false).unwrap_or(Key::Handled);
        }
        if self.calendar.open {
            match keysym {
                ESCAPE => self.calendar.open = false,
                _ => {}
            }
            return Key::Handled;
        }
        // The power menu has no close button (Glitter popups do not):
        // Escape or a click outside closes it.
        if self.icon_menu.is_some() {
            if keysym == ESCAPE {
                self.icon_menu = None;
            }
            return Key::Handled;
        }
        if self.media_pop.open && keysym == ESCAPE {
            self.media_pop.close();
            return Key::Handled;
        }
        if self.clip_panel.open {
            return self.clip_panel_key(keysym, typed);
        }
        if self.power.open {
            if keysym == ESCAPE {
                self.power.open = false;
                self.power.armed = None;
            }
            return Key::Handled;
        }
        if self.search_panel.open {
            return match keysym {
                ESCAPE => {
                    self.close_search();
                    Key::Handled
                }
                BACKSPACE => {
                    self.search_panel.query.pop();
                    self.search_panel.selected = 0;
                    self.refresh_search();
                    Key::Handled
                }
                UP => {
                    self.search_panel.selected = self.search_panel.selected.saturating_sub(1);
                    Key::Handled
                }
                DOWN => {
                    let last = self.search_panel.hits.len().saturating_sub(1);
                    self.search_panel.selected = (self.search_panel.selected + 1).min(last);
                    Key::Handled
                }
                TAB => {
                    let count = self.search_panel.hits.len().max(1);
                    self.search_panel.selected = (self.search_panel.selected + 1) % count;
                    Key::Handled
                }
                RETURN | KP_ENTER => {
                    let Some(hit) = self.search_panel.hits.get(self.search_panel.selected).cloned() else {
                        return Key::Handled;
                    };
                    match self.activate_search(hit) {
                        Some(action) => Key::Run(action),
                        None => Key::Handled,
                    }
                }
                _ => {
                    if typed.is_some() {
                        self.search_panel.query.push(typed.unwrap_or(' '));
                        self.search_panel.selected = 0;
                        self.refresh_search();
                        Key::Handled
                    } else {
                        Key::Unhandled
                    }
                }
            };
        }
        if self.files.open {
            if self.files.renaming.is_some() {
                return match keysym {
                    ESCAPE => {
                        self.files.cancel_rename();
                        Key::Handled
                    }
                    RETURN | KP_ENTER => {
                        if let Err(e) = self.files.commit_rename() {
                            self.files.status = e;
                        }
                        Key::Handled
                    }
                    BACKSPACE => {
                        self.files.rename_backspace();
                        Key::Handled
                    }
                    _ if typed.is_some() => {
                        self.files.rename_push(typed.unwrap_or(' '));
                        Key::Handled
                    }
                    _ => Key::Handled,
                };
            }
            if pressed && self.ctrl_down {
                match keysym {
                    0x63 => self.files.copy_selected(false),
                    0x78 => self.files.copy_selected(true),
                    0x76 => {
                        if let Err(e) = self.files.paste() {
                            self.files.status = e;
                        }
                    }
                    0x65 => {
                        if let Err(e) = self.files.archive_selected() {
                            self.files.status = e;
                        }
                    }
                    _ => {}
                }
                return Key::Handled;
            }
            return match keysym {
                ESCAPE => {
                    if !self.files.query.is_empty() {
                        self.files.set_query(String::new());
                    } else {
                        self.files.open = false;
                    }
                    Key::Handled
                }
                                BACKSPACE => {
                    if self.files.query.is_empty() {
                        self.files.go_up();
                    } else {
                        let mut q = self.files.query.clone();
                        q.pop();
                        self.files.set_query(q);
                    }
                    Key::Handled
                }
                UP => { self.files.move_sel(-1); Key::Handled }
                DOWN => { self.files.move_sel(1); Key::Handled }
                PAGEUP => { self.files.move_sel(-10); Key::Handled }
                PAGEDOWN => { self.files.move_sel(10); Key::Handled }
                HOME => { self.files.selected = if self.files.visible.is_empty() { None } else { Some(0) }; Key::Handled }
                END => { self.files.selected = if self.files.visible.is_empty() { None } else { Some(self.files.visible.len() - 1) }; Key::Handled }
                DELETE => {
                    if let Err(e) = self.files.trash_selected() {
                        self.files.status = e;
                    }
                    Key::Handled
                }
                0xffbf => {
                    self.files.start_rename();
                    Key::Handled
                }
                RETURN | KP_ENTER => {
                    if let Some(path) = self.files.activate_selected() {
                        let quoted = path.display().to_string().replace('\'', "'\\''");
                        return Key::Run(Action::Spawn(format!("xdg-open '{quoted}'")));
                    }
                    Key::Handled
                }
                _ if typed.is_some() => {
                    let mut q = self.files.query.clone();
                    q.push(typed.unwrap_or(' '));
                    self.files.set_query(q);
                    Key::Handled
                }
                _ => Key::Unhandled,
            };
        }
        if self.notes.open {
            return match keysym {
                ESCAPE => { self.notes.open = false; Key::Handled }
                BACKSPACE => { self.notes.backspace(); Key::Handled }
                0xff0d => { self.notes.push_text("\n"); Key::Handled }
                _ if typed.is_some() => {
                    self.notes.push_text(&(typed.unwrap_or(' ')).to_string());
                    Key::Handled
                }
                _ => Key::Unhandled,
            };
        }
        if self.tasks.open {
            return match keysym {
                ESCAPE => {
                    self.tasks.open = false;
                    Key::Handled
                }
                BACKSPACE => {
                    self.tasks.backspace();
                    Key::Handled
                }
                RETURN | KP_ENTER => {
                    self.tasks.add();
                    Key::Handled
                }
                UP => {
                    self.tasks.move_sel(-1);
                    Key::Handled
                }
                DOWN => {
                    self.tasks.move_sel(1);
                    Key::Handled
                }
                SPACE => {
                    self.tasks.toggle_selected();
                    Key::Handled
                }
                DELETE => {
                    self.tasks.remove_selected();
                    Key::Handled
                }
                0x70 | 0x50 => {
                    self.tasks.cycle_selected_priority();
                    Key::Handled
                }
                _ if typed.is_some() => {
                    self.tasks.push_char(typed.unwrap_or(' '));
                    Key::Handled
                }
                _ => Key::Handled,
            };
        }
        if self.gallery.open {
            if self.gallery.viewer.is_some() {
                return match keysym {
                    ESCAPE => {
                        self.gallery.viewer = None;
                        Key::Handled
                    }
                    LEFT => {
                        self.gallery.selected = self.gallery.selected.saturating_sub(1);
                        self.gallery.viewer = Some(self.gallery.selected);
                        Key::Handled
                    }
                    RIGHT => {
                        if !self.gallery.images.is_empty() {
                            self.gallery.selected =
                                (self.gallery.selected + 1).min(self.gallery.images.len() - 1);
                            self.gallery.viewer = Some(self.gallery.selected);
                        }
                        Key::Handled
                    }
                    _ => Key::Handled,
                };
            }
            return match keysym {
                ESCAPE => {
                    self.gallery.open = false;
                    Key::Handled
                }
                LEFT => {
                    self.gallery.move_sel(-1, 4);
                    Key::Handled
                }
                RIGHT => {
                    self.gallery.move_sel(1, 4);
                    Key::Handled
                }
                UP => {
                    self.gallery.move_sel(-4, 4);
                    Key::Handled
                }
                DOWN => {
                    self.gallery.move_sel(4, 4);
                    Key::Handled
                }
                RETURN | KP_ENTER => {
                    if !self.gallery.images.is_empty() {
                        self.gallery.viewer = Some(self.gallery.selected);
                    }
                    Key::Handled
                }
                BACKSPACE => {
                    if let Some(parent) = self.gallery.root.parent().map(|p| p.to_path_buf()) {
                        self.gallery.root = parent;
                        self.gallery.load();
                    }
                    Key::Handled
                }
                0x6f => {
                    if let Some(path) = self.gallery.images.get(self.gallery.selected) {
                        let quoted = path.display().to_string().replace('\'', "'\\''");
                        return Key::Run(Action::Spawn(format!("xdg-open '{quoted}'")));
                    }
                    Key::Handled
                }
                _ => Key::Unhandled,
            };
        }
        if self.calc.open {
            return match keysym {
                ESCAPE => {
                    self.calc.open = false;
                    Key::Handled
                }
                BACKSPACE => {
                    self.calc.press("DEL");
                    Key::Handled
                }
                RETURN | KP_ENTER => {
                    self.calc.press("=");
                    Key::Handled
                }
                0x63 => {
                    self.calc.press("C");
                    Key::Handled
                }
                _ if typed.is_some() => {
                    if self.calc.input(typed.unwrap_or(' ')) {
                        Key::Handled
                    } else {
                        Key::Unhandled
                    }
                }
                _ => Key::Unhandled,
            };
        }
        if self.game.open {
            return match keysym {
                ESCAPE => { self.game.open = false; Key::Handled }
                _ => Key::Unhandled,
            };
        }
        if self.bared.open {
            return match keysym {
                ESCAPE => {
                    if self.bared.drag.take().is_none() {
                        self.bared.open = false;
                    }
                    Key::Handled
                }
                // Ctrl+Z.
                0x7a | 0x5a if self.ctrl_down => {
                    if self.bared.undo(&mut self.config) {
                        self.settings_changed();
                    }
                    Key::Handled
                }
                _ => Key::Unhandled,
            };
        }
        if self.cc.open {
            return match keysym {
                ESCAPE => {
                    if self.cc.editing {
                        self.cc.editing = false;
                        self.cc.drag = cc::Drag::None;
                    } else {
                        self.cc.close();
                    }
                    Key::Handled
                }
                _ => Key::Unhandled,
            };
        }
        if self.music.open {
            return match keysym {
                ESCAPE => {
                    if self.music.filter.is_empty() {
                        self.music.open = false;
                    } else {
                        self.music.set_filter(String::new());
                    }
                    Key::Handled
                }
                TAB => {
                    let next = (self.music.tab + 1) % 4;
                    self.music.set_tab(next);
                    Key::Handled
                }
                UP => {
                    self.music.move_sel(-1);
                    Key::Handled
                }
                DOWN => {
                    self.music.move_sel(1);
                    Key::Handled
                }
                RETURN | KP_ENTER => {
                    if let Some(path) = self.music.activate_selected() {
                        self.music.note_playing(&path);
                        return Key::Run(Action::Spawn(format!(
                            "mpv --no-video -- {}",
                            leafy_core::proc::quote(&path.display().to_string())
                        )));
                    }
                    Key::Handled
                }
                SPACE => Key::Run(Action::Spawn("playerctl play-pause".into())),
                LEFT => Key::Run(Action::Spawn("playerctl previous".into())),
                RIGHT => Key::Run(Action::Spawn("playerctl next".into())),
                BACKSPACE => {
                    let mut filter = self.music.filter.clone();
                    filter.pop();
                    self.music.set_filter(filter);
                    Key::Handled
                }
                _ if typed.is_some() => {
                    let mut filter = self.music.filter.clone();
                    filter.push(typed.unwrap_or(' '));
                    self.music.set_filter(filter);
                    Key::Handled
                }
                _ => Key::Unhandled,
            };
        }
        if self.settings.open {
            let visible = settings::visible_rows(&self.config, self.settings.section);
            let count = visible.len().max(1);
            match keysym {
                ESCAPE => {
                    self.settings.open = false;
                    Key::Handled
                }
                TAB => {
                    let index = settings::Section::ALL
                        .iter()
                        .position(|s| *s == self.settings.section)
                        .unwrap_or(0);
                    let next = (index + 1) % settings::Section::ALL.len();
                    self.settings.section = settings::Section::ALL[next];
                    self.settings.selected = 0;
                    Key::Handled
                }
                UP => {
                    self.settings.selected = settings::step(&visible, self.settings.selected, -1);
                    Key::Handled
                }
                DOWN => {
                    self.settings.selected = settings::step(&visible, self.settings.selected, 1);
                    Key::Handled
                }
                HOME => {
                    self.settings.selected = 0;
                    Key::Handled
                }
                END => {
                    self.settings.selected = count - 1;
                    Key::Handled
                }
                LEFT | RIGHT | RETURN | KP_ENTER | SPACE => {
                    let Some(row) = visible.get(self.settings.selected) else {
                        return Key::Handled;
                    };
                    if let Some(action) = settings::action(row.kind) {
                        return match self.run_settings_action(action) {
                            Some(action) => Key::Run(action),
                            None => Key::Handled,
                        };
                    }
                    let delta = if keysym == LEFT { -1 } else { 1 };
                    if settings::adjust(&mut self.config, row.kind, delta) {
                        self.settings_changed();
                    }
                    Key::Handled
                }
                _ => Key::Unhandled,
            }
        } else if self.launcher.open && (self.config.theme.tablet_mode || self.start_look().is_some()) {
            // These are typed into: the apps are looked through at once.
            use crate::startmenu::{Look, Out};
            let look = self.start_look();
            let pages = look == Some(Look::Pages);
            match keysym {
                _ if self.start_menu.is_naming() && keysym != ESCAPE => {
                    self.start_key(keysym_char(keysym), keysym == BACKSPACE, matches!(keysym, RETURN | KP_ENTER));
                }
                ESCAPE => {
                    if look.is_some() && self.start_menu.back() {
                    } else if !self.launcher.query.is_empty() {
                        self.launcher.query.clear();
                        self.start_menu.searched();
                        self.refresh_launcher();
                    } else {
                        self.close_launcher();
                        return Key::Run(Action::CloseLauncher);
                    }
                }
                LEFT | RIGHT if pages && self.launcher.query.is_empty() => self.start_menu.turn(if keysym == LEFT { -1 } else { 1 }),
                UP | LEFT => self.start_menu.step(-1),
                DOWN | RIGHT => self.start_menu.step(1),
                BACKSPACE => self.start_key(None, true, false),
                RETURN | KP_ENTER => {
                    if let Some(app) = self.start_choice() {
                        self.start_out(Out::Launch(app));
                    }
                }
                _ => {
                    if let Some(c) = keysym_char(keysym) {
                        self.start_key(Some(c), false, false);
                    }
                }
            }
            Key::Handled
        } else if self.launcher.open {
            match keysym {
                ESCAPE => {
                    if self.close_start_folder() {
                        Key::Handled
                    } else {
                        self.close_launcher();
                        Key::Run(Action::CloseLauncher)
                    }
                }
                TAB => Key::Handled,
                LEFT => {
                    if self.launcher.page > 0 {
                        self.launcher.page -= 1;
                    }
                    Key::Handled
                }
                RIGHT => {
                    self.launcher.page += 1;
                    Key::Handled
                }
                BACKSPACE => {
                    self.close_start_folder();
                    Key::Handled
                }
                RETURN | KP_ENTER => {
                    // Enter opens the first app of the open folder; on the
                    // category home it does nothing (no hidden search mode).
                    let Some(slot) = self.launcher.folder else {
                        return Key::Handled;
                    };
                    let category = apps::AppCategory::ALL[slot.min(apps::AppCategory::ALL.len() - 1)];
                    let first = self
                        .apps
                        .entries
                        .iter()
                        .find(|app| apps::AppCategory::of(&app.categories) == category)
                        .map(|app| apps::launch_command(app, apps::terminal_exec()));
                    if let Some(cmd) = first {
                        self.close_launcher();
                        Key::Run(Action::Spawn(cmd))
                    } else {
                        Key::Handled
                    }
                }
                // No type-to-search: it opened a separate search sheet and
                // made the whole menu feel laggy. Search stays an IPC request.
                _ => Key::Handled,
            }
        } else {
            Key::Unhandled
        }
    }

    /// Rebuild everything derived from config after a settings change, then
    /// persist. Writing a ~2 KB file on a click is cheaper than a debounce
    /// timer and guarantees the change survives a crash.
    fn run_settings_action(&mut self, action: settings::SettingsAction) -> Option<Action> {
        use settings::SettingsAction as A;
        match action {
            // The settings window asks; this panel is only for previews.
            A::Ask(_) => None,
            A::PickWallpaper => {
                self.launch_app("walls", None);
                None
            }
            A::Automations => {
                self.launch_app("auto", None);
                None
            }
            A::Update => {
                self.launch_app("store", Some("update"));
                None
            }
            A::OpenStore => {
                self.launch_app("store", None);
                None
            }
            A::ResetPage => {
                settings::reset_section(&mut self.config, self.settings.section);
                self.settings_changed();
                None
            }
            A::OpenVolumeMixer => Some(Action::Spawn("pavucontrol".into())),
            A::Shortcuts => {
                self.launch_app("keys", None);
                None
            }
            A::SoundFx => {
                self.launch_app("fx", None);
                None
            }
            A::OpenNetwork => Some(Action::Spawn("nm-connection-editor".into())),
            A::OpenPower => {
                self.settings.open = false;
                self.power.open = true;
                self.power.armed = None;
                None
            }
            A::EditBars => {
                self.settings.open = false;
                self.cc.close();
                // In tablet mode the bar on screen is the status bar.
                if self.config.theme.tablet_mode {
                    self.config.ensure_status_bar();
                    if let Some(i) = self.config.bars.iter().position(|b| b.role == Role::Status) {
                        self.bared.bar = i;
                    }
                }
                self.bared.start();
                self.bared.begin(leafy_core::paths::config_dir().join("layouts"));
                self.bared.monitors = self.screens.iter().map(|(m, _)| m.clone()).filter(|m| !m.is_empty()).collect();
                None
            }
            A::OpenStart => {
                self.settings.open = false;
                self.open_launcher();
                None
            }
            // The file manager is the shell's own panel; `leafy-files` is a
            // separate binary the installer did not even ship.
            A::Addons { new } => {
                let dir = if new { leafy_core::addons::write_example() } else { Ok(leafy_core::addons::folder()) };
                if let Ok(dir) = dir {
                    let _ = std::fs::create_dir_all(&dir);
                    self.open_files(Some(&dir));
                }
                None
            }
            A::OpenFiles => {
                self.open_files(None);
                None
            }
            A::OpenCalendar => {
                self.settings.open = false;
                self.open_calendar();
                None
            }
            A::PickCursor => {
                self.settings.open = false;
                self.open_gallery();
                None
            }
            A::Login { edit } => {
                self.settings.open = false;
                self.open_login(if edit { crate::login::Mode::Edit } else { crate::login::Mode::Preview });
                None
            }
            A::Lock => {
                self.settings.open = false;
                self.lock.lock();
                None
            }
            A::ClearNotifications => {
                self.clear_notifications();
                None
            }
        }
    }

    fn settings_changed(&mut self) {
        self.config.apply_widget_props();
        self.config.glass.squircle = 2.0 + self.config.theme.smoothing.clamp(0.0, 1.0) * 3.0;
        self.theme = theme_for(&self.config, self.auto_light);
        self.decor.sync_cfg(self.config.decor.clone());
        self.theme.frame_shadow = self.config.decor.frame_shadow;
        self.wm.set_mode(self.config.window_mode);
        self.wm.animations = self.config.theme.animations;
        self.relayout = true;
        let _ = self.config.save(&leafy_core::paths::config_file());
    }

    /// Resolve a click. Returns the compositor-side action, if any.
    /// Which scrollable bar widget is under (x, y), if any.
    fn scroll_target_at(&self, x: f32, y: f32) -> Option<crate::scroll::ScrollTarget> {
        for bar in &self.bars {
            let drawn = bar.drawn_rect();
            if !drawn.contains(x, y) {
                continue;
            }
            // Placements are stored at rest; an autohide slide shifts them
            // exactly like the painter does.
            let (ox, oy) = (drawn.x - bar.resolved.rect.x, drawn.y - bar.resolved.rect.y);
            for placed in &bar.resolved.placements {
                let rect = Rect::new(placed.rect.x + ox, placed.rect.y + oy, placed.rect.w, placed.rect.h);
                if rect.contains(x, y) {
                    if let Some(target) = crate::scroll::target_for(&placed.kind) {
                        return Some(target);
                    }
                }
            }
        }
        None
    }

    /// Wheel / touchpad scroll at (x, y); `notches` is positive when
    /// scrolling down (one per wheel click, fractions for a touchpad).
    /// Returns `true` when the shell took the event: bar widgets act on it
    /// (workspaces, track skip, volume), open overlays swallow it, and
    /// anything else is left for the client under the pointer.
    pub fn scroll(&mut self, x: f32, y: f32, notches: f32) -> bool {
        let now = Instant::now();
        if self.osk.contains(x, y) {
            self.osk.emoji.wheel(notches);
            return true;
        }
        if self.clip_panel.open && !self.lock.open && !self.auth.open {
            self.clip_panel.wheel(notches, self.screen, self.theme.density.scale);
            return true;
        }
        if self.console.open && !self.lock.open && !self.auth.open {
            let steps = self.scroll_state.accum.feed(notches, now);
            if steps != 0 {
                self.console.scroll(steps);
            }
            return true;
        }
        if self.cc.open && !self.lock.open && !self.auth.open {
            self.cc.scroll_by(self.screen, self.theme.density.scale, notches * 60.0 * self.theme.density.scale);
            return true;
        }
        if self.overlay_open() {
            if self.music.open {
                // Over the library the wheel scrolls the list.
                if self.music_layout().library.contains(x, y) {
                    self.music.scroll_rows(notches);
                }
                return true;
            }
            if let Some(look) = self.start_look().filter(|_| self.launcher.open) {
                self.start_menu.wheel(notches, look, self.theme.density.scale);
                if look == crate::startmenu::Look::Pages {
                    let steps = self.scroll_state.accum.feed(notches, now);
                    self.start_menu.turn(steps.signum());
                }
                return true;
            }
            if self.launcher.open && self.config.theme.tablet_mode {
                self.drawer.wheel(notches, self.theme.density.scale, now);
                return true;
            }
            // The start menu pages like a phone launcher; every other overlay
            // simply keeps the wheel from reaching the window behind it.
            if self.launcher.open && self.launcher.folder.is_some() {
                let steps = self.scroll_state.accum.feed(notches, now);
                if steps > 0 {
                    self.launcher.page += steps as usize;
                } else if steps < 0 {
                    self.launcher.page = self.launcher.page.saturating_sub((-steps) as usize);
                }
            }
            return true;
        }
        let Some(target) = self.scroll_target_at(x, y) else {
            return self.captures_pointer(x, y);
        };
        let steps = self.scroll_state.accum.feed(notches, now);
        if steps != 0 {
            self.apply_scroll(target, steps, now);
        }
        true
    }

    /// `steps` is positive for "down": next workspace, next track, quieter.
    fn apply_scroll(&mut self, target: crate::scroll::ScrollTarget, steps: i32, now: Instant) {
        use crate::scroll::{self, ScrollTarget};
        match target {
            ScrollTarget::Workspaces => {
                let active = self.wm.active_workspace();
                let next = scroll::next_workspace(active, self.wm.workspace_count(), steps);
                if next != active && self.wm.switch_workspace(next) {
                    self.pending_actions.push(Action::Workspace(next));
                }
            }
            ScrollTarget::Media => {
                if self.scroll_state.media_ready.is_some_and(|t| now < t) {
                    return;
                }
                if let Some(command) = scroll::media_command(steps) {
                    self.pending_actions.push(Action::Spawn(command.to_string()));
                    self.scroll_state.media_ready = Some(now + scroll::MEDIA_COOLDOWN);
                }
            }
            ScrollTarget::Volume => {
                let current = (self.shown_volume() * 100.0).round() as i32;
                // Wheel up (negative) is louder.
                let pct = scroll::next_volume(current, -steps);
                let level = pct as f32 / 100.0;
                self.volume_hint = Some((level, now + Duration::from_millis(1500)));
                self.show_osd(OsdKind::Volume, level);
                self.pending_actions
                    .retain(|a| !matches!(a, Action::Spawn(c) if scroll::is_volume_command(c)));
                self.pending_actions
                    .push(Action::Spawn(scroll::volume_command(pct, self.audio_muted())));
                self.sfx("volume");
            }
        }
    }

    /// The music panel's geometry for this screen, scale and track. Painting
    /// and hit-testing both go through here so they can never disagree.
    fn music_layout(&self) -> music::Layout {
        music::layout_for_lyrics(
            self.screen,
            self.theme.density.scale,
            !self.media.lyrics.is_empty() || !self.music.lyrics.is_empty(),
        )
    }

    /// True while any modal shell surface is open: a press or a scroll then
    /// belongs to the shell even where it lands outside the panel (the click
    /// that dismisses a panel must not also click the window behind it).
    /// Panels are drawn on this screen: the one the pointer was on when
    /// nothing was open, else the primary one; with one screen, always.
    pub fn is_active_monitor(&self, monitor: &str) -> bool {
        if monitor.is_empty() || self.screens.len() <= 1 {
            return true;
        }
        let focus = if self.screens.iter().any(|(m, _)| *m == self.focus_monitor) {
            &self.focus_monitor
        } else {
            &self.primary_monitor
        };
        focus.is_empty() || focus == monitor
    }

    pub fn overlay_open(&self) -> bool {
        self.lock.open
            || self.auth.open
            || self.tray_open
            || self.alt_tab.open
            || self.calendar.open
            || self.tablet.recents_open
            || self.tasks.open
            || self.gallery.open
            || self.calc.open
            || self.files.open
            || self.notes.open
            || self.game.open
            || self.power.open
            || self.clip_panel.open
            || self.console.open
            || self.media_pop.open
            || self.icon_menu.is_some()
            || self.bared.open
            || self.cc.open
            || self.search_panel.open
            || self.music.open
            || self.settings.open
            || self.launcher.open
    }

    /// Does the shell own the pointer at (x, y)? True over an open overlay,
    /// a bar or dock (including its gaps), any clickable shell element, or
    /// the tablet gesture strip. The compositor uses this to decide whether a
    /// press, a scroll or the pointer focus may reach the client underneath.
    /// The window edge a press at (`x`, `y`) would resize (or the one being
    /// dragged), when no panel is in the way: for the pointer's shape.
    pub fn resize_zone_at(&self, x: f32, y: f32) -> Option<crate::decor::Zone> {
        if self.overlay_open() || self.lock.open || self.config.theme.tablet_mode {
            return None;
        }
        self.decor.resize_zone(&self.wm, self.screen, x, y, self.theme.density.scale)
    }

    /// News from the polkit agent.
    pub fn auth_event(&mut self, e: crate::auth::Event) {
        let was = self.auth.open;
        if let Some(sound) = self.auth.event(e) {
            self.sfx(sound);
        }
        if self.auth.open && !was && self.config.theme.tablet_mode {
            self.osk_show(crate::osk::Purpose::Text, false, Some(""));
        } else if was && !self.auth.open && self.osk.open {
            self.osk_hide();
        }
    }

    fn auth_cancel(&mut self) {
        self.auth.cancel();
        if self.osk.open {
            self.osk_hide();
        }
    }

    fn auth_click(&mut self, x: f32, y: f32) -> Option<Action> {
        if self.osk.open && self.osk.press(-1, x, y, Instant::now()) {
            return Some(Action::Handled);
        }
        match self.auth.hit(self.screen, self.theme.density.scale, &self.text, x, y) {
            crate::auth::AuthHit::Field if self.decor.coarse || self.config.theme.tablet_mode => {
                self.osk_show(crate::osk::Purpose::Text, false, Some(""));
            }
            crate::auth::AuthHit::Send => self.auth.submit(),
            crate::auth::AuthHit::Cancel => self.auth_cancel(),
            _ => {}
        }
        Some(Action::Handled)
    }

    /// What the lock screen shows besides the password.
    fn lock_extras(&mut self, data: &BarData) -> crate::lock::Extras {
        let ctx = self.widget_ctx(data);
        let own = crate::lock::face_file();
        let face = match &self.lock.login {
            Some(l) if leafy_core::login::on() || l.login() != crate::lock::current_username() => leafy_core::login::face_of(l.login()),
            _ => Some(own),
        };
        crate::lock::Extras {
            look: self.config.lock.clone(),
            ctx,
            notifs: self.notifications.len(),
            apps: notification_apps(&self.notifications),
            caps: self.caps,
            online: data.online,
            signal: data.signal,
            percent_inside: self.config.theme.battery_style == leafy_core::config::BatteryStyle::Inside,
            weight: self.config.theme.icon_weight,
            face: face.as_deref().and_then(|f| f.to_str()).and_then(|p| self.icon_cache.get(&format!("{}{p}", crate::iconcache::PLAIN))),
            crowded: self.osk.open,
            login: self.config.login.clone(),
            layouts: self.config.input.kb_layout.clone(),
            pointer: self.pointer.filter(|_| !self.decor.coarse),
        }
    }

    /// Put to sleep: with something playing the screen goes off and the
    /// computer sleeps when it ends (`[lock] play_on`). `true` when so.
    fn sleep_playing(&mut self) -> bool {
        if !self.media.playing || !self.config.lock.play_on {
            return false;
        }
        self.lock.lock();
        self.sleep_asked = true;
        self.sleep_after = true;
        true
    }

    /// A click or tap on the lock screen: the field (the keyboard comes up
    /// for a finger), the go button, the power menu.
    fn lock_click(&mut self, x: f32, y: f32) -> Option<Action> {
        if self.osk.open && self.osk.press(-1, x, y, Instant::now()) {
            return Some(Action::Handled);
        }
        let scale = self.theme.density.scale;
        // Hidden: the first touch only brings it back.
        let was_away = self.lock.away_at.is_some();
        self.lock.activity();
        if was_away {
            return Some(Action::Handled);
        }
        match self.lock.hit(self.screen, scale, x, y) {
            crate::lock::LockHit::Login(hit) => self.login_press(hit, x, y),
            crate::lock::LockHit::Field if self.config.login.pin && (self.lock.is_login() || self.config.login.on_lock) && (self.decor.coarse || self.config.theme.tablet_mode) => {
                self.lock.menu_open = false;
                if self.lock.pad.is_none() {
                    self.lock.toggle_pad();
                }
            }
            crate::lock::LockHit::Field => {
                self.lock.menu_open = false;
                if self.decor.coarse || self.config.theme.tablet_mode {
                    self.osk_show(crate::osk::Purpose::Text, false, Some(""));
                }
            }
            crate::lock::LockHit::Go => self.lock.submit(),
            crate::lock::LockHit::Power => self.lock.toggle_menu(),
            crate::lock::LockHit::Media(hit) => {
                use crate::homewidgets::Hit;
                self.widget_pressed(hit);
                let cmd = match hit {
                    Hit::Prev => "playerctl previous",
                    Hit::Play => "playerctl play-pause",
                    Hit::Next => "playerctl next",
                    _ => return Some(Action::Handled),
                };
                return Some(Action::Spawn(cmd.into()));
            }
            crate::lock::LockHit::Menu(a) => {
                if a == crate::power::PowerAction::Suspend && self.sleep_playing() {
                    self.lock.menu_open = false;
                    return Some(Action::Handled);
                }
                // Sleep at once; restart and power off ask for a second tap.
                if a == crate::power::PowerAction::Suspend || self.lock.armed == Some(a) {
                    self.lock.menu_open = false;
                    self.lock.armed = None;
                    match self.lock.login.as_ref().map(|l| l.mode) {
                        Some(crate::login::Mode::Real) => return Some(Action::Spawn(a.command().into())),
                        Some(_) => return Some(Action::Handled),
                        None => {}
                    }
                    let sound = if a == crate::power::PowerAction::Suspend { "sleep" } else { "shutdown" };
                    return Some(Action::Spawn(self.after_sfx(sound, a.command())));
                }
                self.lock.armed = Some(a);
            }
            crate::lock::LockHit::Card => {}
            crate::lock::LockHit::None => {
                self.lock.menu_open = false;
                self.lock.armed = None;
                self.lock.press_beside();
                if self.osk.open {
                    self.osk_hide();
                }
            }
        }
        Some(Action::Handled)
    }

    fn login_press(&mut self, hit: crate::login::Hit, x: f32, y: f32) {
        use crate::login::Out;
        match self.lock.press(hit, x, y) {
            Out::Nothing => {}
            Out::Lang(code) => {
                // (Only here: the desktop keeps its own.)
                leafy_core::i18n::set(leafy_core::i18n::resolve(code));
                if leafy_core::login::on() {
                    self.config.theme.language = code.into();
                }
            }
            Out::Layout => {
                let turn = |s: &mut String| {
                    let mut v: Vec<String> = s.split(',').map(str::to_string).collect();
                    v.rotate_left(1);
                    *s = v.join(",");
                };
                let input = &mut self.config.input;
                if input.kb_variant.split(',').count() == input.kb_layout.split(',').count() {
                    turn(&mut input.kb_variant);
                }
                turn(&mut input.kb_layout);
            }
            Out::Keys if self.osk.open => self.osk_hide(),
            Out::Keys => self.osk_show(crate::osk::Purpose::Text, false, Some("")),
            Out::Close => self.close_login(),
            Out::Save(spots) => {
                self.config.login.spots = spots;
                self.close_login();
                self.settings_changed();
            }
        }
    }

    /// The login screen's copy of how this looks, when it is installed: after
    /// a change of the settings, the wallpaper or the user's picture.
    pub fn login_look(&mut self, now: Instant) {
        if leafy_core::login::on() || self.login_seen.0.is_some_and(|t| now.duration_since(t) < Duration::from_secs(4)) {
            return;
        }
        let user = crate::lock::current_username();
        if !leafy_core::login::user_dir(&user).is_dir() {
            // (It may be installed any time.)
            self.login_seen = (Some(now), String::new());
            return;
        }
        let at = |p: &std::path::Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
        let face = crate::lock::face_file();
        let key = format!("{:?} {:?} {}", at(&leafy_core::paths::config_file()), at(&face), self.config.wallpaper_image);
        let changed = self.login_seen.1 != key;
        self.login_seen = (Some(now), key);
        if changed {
            let config = self.config.clone();
            std::thread::spawn(move || leafy_core::login::sync(&config, &user, &face));
        }
    }

    /// Leafy Login itself (`leafyui --login`), its preview, or its editor.
    pub fn open_login(&mut self, mode: crate::login::Mode) {
        let login = crate::login::Login::new(mode, &crate::lock::current_username(), &self.config.login);
        if let Some(l) = login.lang().filter(|_| mode == crate::login::Mode::Real) {
            self.config.theme.language = l.into();
            leafy_core::i18n::set(leafy_core::i18n::resolve(l));
        }
        self.lock.login = Some(login);
        self.lock.lock();
    }

    /// Puts the preview or the editor away. Never the login screen itself.
    fn close_login(&mut self) {
        if leafy_core::login::on() || !self.lock.is_login() {
            return;
        }
        self.lock.unlock();
        leafy_core::i18n::set(leafy_core::i18n::resolve(&self.config.theme.language));
        self.osk_hide();
    }

    pub fn captures_pointer(&self, x: f32, y: f32) -> bool {
        if !self.lock.open && self.shot.captures(self.screen, self.theme.density.scale, x, y) {
            return true;
        }
        if self.osk.contains(x, y) {
            return true;
        }
        if self.overlay_open() || self.decor.has_press() {
            return true;
        }
        if self.osd.as_ref().is_some_and(|o| o.rect.contains(x, y)) || self.search_handle_at(x, y) {
            return true;
        }
        if self.resize_zone_at(x, y).is_some() || self.split.is_pressed() || self.split_hit(x, y).is_some() || self.bubbles.is_dragging() || self.bubble_hit(x, y).is_some() {
            return true;
        }
        if self.bars.iter().any(|b| b.drawn_rect().contains(x, y)) {
            return true;
        }
        if self.hits.iter().any(|h| h.rect.contains(x, y)) {
            return true;
        }
        self.config.theme.tablet_mode
            && crate::tablet::gesture_zone(self.screen, self.theme.density.scale).contains(x, y)
    }

    /// Pointer press. `Some(_)` means the shell consumed it and the client
    /// must not see it. Anything that lands on shell UI is consumed even when
    /// the panel handled it without producing an action — most modal panels
    /// return `None` after acting, which used to leak the click through to the
    /// window underneath (focusing/raising it and pressing its widgets).
    pub fn click(&mut self, x: f32, y: f32) -> Option<Action> {
        // Decided before the click: a press that closes a panel still landed
        // on that panel.
        let captured = self.captures_pointer(x, y);
        match self.click_inner(x, y) {
            None if captured => Some(Action::Handled),
            other => other,
        }
    }

    /// The popup of a bar that is open, and where its card is.
    fn open_pop(&self) -> Option<(crate::pop::Pop, Rect)> {
        use crate::pop::Pop;
        let (screen, scale) = (self.screen, self.theme.density.scale);
        if self.config.theme.tablet_mode {
            return None;
        }
        if self.tray_open {
            Some((Pop::Tray, self.tray_rect))
        } else if self.calendar.open {
            Some((Pop::Calendar, self.calendar_layout().panel))
        } else if self.cc.open {
            Some((Pop::ControlCenter, cc::layout_for(screen, scale, &self.cc, None).panel))
        } else if self.media_pop.open {
            Some((Pop::Media, crate::mediapop::layout_for(screen, scale).panel))
        } else if self.power.open {
            Some((Pop::Power, power::layout_for(screen, scale).panel))
        } else if self.clip_panel.open {
            Some((Pop::Clips, self.clip_panel.panel(screen, scale)))
        } else if self.search_panel.open {
            let l = search::layout_with(screen, scale, 1.0, self.search_panel.hits.len(), self.search_place());
            let (top, bottom) = (l.pill.y.min(l.results.y), l.pill.bottom().max(l.results.bottom()));
            Some((Pop::Search, Rect::new(l.pill.x, top, l.pill.w, bottom - top)))
        } else if self.launcher.open && self.start_look().is_some_and(|l| l != crate::startmenu::Look::Pages) {
            let top = self.bars.iter().filter(|b| b.spec.edge == Edge::Top).map(|b| b.drawn_rect().bottom()).fold(screen.y, f32::max);
            Some((Pop::Start, crate::startmenu::panel_rect(screen, top, scale, self.config.theme.start_tiles)))
        } else {
            None
        }
    }

    /// A press on a bar while one of its popups is open: that one goes away
    /// and the press does what it says there, at once. `true` when it was on
    /// the popup's own element, which only closes it.
    fn leave_pop(&mut self, x: f32, y: f32) -> bool {
        let Some((open, card)) = self.open_pop() else { return false };
        if card.contains(x, y) || !self.bars.iter().any(|b| b.drawn_rect().contains(x, y)) {
            return false;
        }
        let Some(hit) = self.hits.iter().rev().find(|h| h.rect.contains(x, y)) else { return false };
        let own = pop_of(&hit.action) == Some(open);
        self.tray_open = false;
        self.calendar.open = false;
        self.cc.open = false;
        self.power.open = false;
        self.media_pop.close();
        self.clip_panel.close();
        if self.search_panel.open {
            self.close_search();
        }
        self.close_launcher();
        own
    }

    fn click_inner(&mut self, x: f32, y: f32) -> Option<Action> {
        if self.lock.open {
            return self.lock_click(x, y);
        }
        if self.auth.open {
            return self.auth_click(x, y);
        }
        match self.shot.hit(self.screen, self.theme.density.scale, x, y) {
            crate::shot::ShotHit::None => {}
            crate::shot::ShotHit::Picking => return Some(Action::Handled),
            crate::shot::ShotHit::Dismiss => {
                self.shot.dismiss(Instant::now());
                return Some(Action::Handled);
            }
            crate::shot::ShotHit::Open(path) => {
                self.shot.dismiss(Instant::now());
                self.launch_app("gallery", Some(&path.to_string_lossy()));
                return Some(Action::Handled);
            }
            crate::shot::ShotHit::Folder(path) => {
                self.shot.dismiss(Instant::now());
                self.open_files(path.parent());
                return Some(Action::Handled);
            }
        }
        if self.osk.press(-1, x, y, Instant::now()) {
            return Some(Action::Handled);
        }
        if let Some(osd) = self.osd.as_mut().filter(|o| o.rect.contains(x, y)) {
            osd.drag = !osd.track.is_empty();
            if osd.drag {
                self.drag_osd(x);
            }
            return Some(Action::Handled);
        }
        if self.console.open {
            let event = self.console.press(x, y, Instant::now());
            return Some(self.console_event(event).unwrap_or(Action::Handled));
        }
        if self.icon_menu.is_none() && self.leave_pop(x, y) {
            return Some(Action::Handled);
        }
        if self.search_handle_at(x, y) {
            self.search_out = false;
            self.open_search();
            return Some(Action::Handled);
        }
        if let Some(menu) = self.icon_menu.take() {
            let picked = menu.rows.iter().find(|(r, _)| r.contains(x, y)).map(|r| r.1);
            return Some(picked.and_then(|item| self.run_icon_menu(item, menu.app)).unwrap_or(Action::Handled));
        }
        if self.pointer_btn == 0x111 && !self.config.theme.tablet_mode {
            let tile = self.hits.iter().rev().find(|h| h.rect.contains(x, y)).map(|h| h.action.clone());
            if let Some(HitAction::App(app)) = tile {
                self.open_icon_menu(app, x, y);
                return Some(Action::Handled);
            }
        }
        if self.launcher.open && self.start_look().is_some() {
            if self.pointer_btn == 0x111 {
                if let Some(app) = self.start_menu.app_at(x, y, &self.apps) {
                    self.open_icon_menu(app, x, y);
                }
                return Some(Action::Handled);
            }
            let finger = self.decor.coarse || self.config.theme.tablet_mode;
            self.start_menu.press(x, y, finger, Instant::now());
            return Some(Action::Handled);
        }
        if self.config.theme.tablet_mode && self.launcher.open {
            let event = self.drawer.press(x, y, Instant::now());
            return self.drawer_event(event);
        }
        if let Some(rotation) = self.autorotate.suggestion_visible(Instant::now()) {
            if crate::display::suggestion_rect(self.full_screen(), self.theme.density.scale).contains(x, y) {
                // Like Android: it turns, and stays locked that way.
                self.config.output.rotation = rotation;
                self.autorotate.suggestion = None;
                self.autorotate.rotated_at = Some(Instant::now());
                self.settings_changed();
                return Some(Action::Handled);
            }
        }
        if let Some(hit) = self.bubble_hit(x, y).filter(|_| !self.tablet.taskbar_open) {
            self.bubble_press(hit, x, y);
            return Some(Action::Handled);
        }
        if let Some(hit) = self.split_hit(x, y).filter(|_| !self.tablet.taskbar_open) {
            self.split.press(hit, x, y, Instant::now());
            return Some(Action::Handled);
        }
        if self.config.theme.tablet_mode && self.tablet.taskbar_open {
            if let Some(action) = self.taskbar_press(x, y) {
                return Some(action);
            }
        }
        if !self.config.theme.tablet_mode && !self.off_desk(x, y) {
            let right = self.pointer_btn == 0x111;
            self.deskw.menu = self.deskw.at_point(x, y);
            self.deskw.at = (x, y);
            let menu: &[crate::drawer::MenuItem] = {
                use crate::drawer::MenuItem as M;
                match self.deskw.menu {
                    Some(_) if right => &[M::DropWidget, M::Widgets],
                    None if right && !self.config.theme.desktop_icons => &[M::Widgets, M::Wallpaper, M::Settings],
                    _ => &[],
                }
            };
            if !menu.is_empty() {
                self.pointer_btn = 0;
                self.desk_menu(menu);
                return Some(Action::Handled);
            }
            // The spinner itself turns; the card around it moves the widget.
            if let Some(i) = self.deskw.menu.filter(|i| self.deskw.items[*i].kind == crate::homewidgets::Kind::Spinner) {
                let (cx, cy, rad) = crate::toys::spinner_at(self.deskw.rect(i));
                if (x - cx).hypot(y - cy) < rad {
                    self.toys.grab(x - cx, y - cy);
                    (self.toy_at, self.toy_tap) = (Instant::now(), true);
                    return Some(Action::Handled);
                }
            }
            if self.deskw.press(x, y) {
                return Some(Action::Handled);
            }
        }
        if self.config.theme.desktop_icons && !self.config.theme.tablet_mode && !self.off_desk(x, y) {
            let right = std::mem::take(&mut self.pointer_btn) == 0x111;
            let out = self.desk.press(x, y, right, self.ctrl_down, Instant::now());
            return Some(self.desk_out(out, x, y).unwrap_or(Action::Handled));
        }
        if self.desk.focus {
            self.desk.blur();
        }
        // Tablet home screen: a swipe up on the wallpaper opens all apps.
        if self.config.theme.tablet_mode
            && !self.overlay_open()
            && !self.bars.iter().any(|b| b.drawn_rect().contains(x, y))
            && !crate::tablet::gesture_zone(self.full_screen(), self.theme.density.scale).contains(x, y)
            && !self.wm.active_windows().any(|w| !w.minimized && !w.closing && w.rect.contains(x, y))
        {
            // The icons get it first (tap, hold, drag); a swipe up still
            // opens all apps unless an icon is being moved.
            self.home.press(x, y, Instant::now(), self.theme.density.scale);
            if !self.home.editing && self.home.menu.is_none() && !self.home.folder_open {
                self.tablet.home_swipe = Some((x, y));
            }
            return Some(Action::Handled);
        }
        // Tablet: the status bar is pulled down (or tapped) to open the
        // shade, on release or past the pull threshold, not on press.
        if self.config.theme.tablet_mode
            && !self.overlay_open()
            && self.bars.iter().any(|b| b.spec.role == Role::Status && b.drawn_rect().contains(x, y))
        {
            self.tablet.shade_pull = Some((x, y));
            return Some(Action::Handled);
        }
        if self.tray_open && !self.tray_rect.contains(x, y) {
            self.tray_open = false;
            // A click on the tray chip itself only closes the flyout.
            if self.hits.iter().rev().find(|h| h.rect.contains(x, y)).is_some_and(|h| h.action == HitAction::Tray) {
                return None;
            }
        } else if self.tray_open {
            // Inside the flyout: its icons and menu, nothing under it.
            let hit = self.hits.iter().rev().find(|h| {
                matches!(h.action, HitAction::TrayIcon(_) | HitAction::TrayMenu(_) | HitAction::TrayBack) && h.rect.contains(x, y)
            });
            return match hit.cloned() {
                Some(hit) => self.run_tray_hit(hit.action, x, y),
                None => Some(Action::Handled),
            };
        }
        if self.alt_tab.open {
            let layout = crate::alttab::layout_for(
                self.screen,
                self.theme.density.scale,
                &self.alt_tab.wins,
            );
            match crate::alttab::hit(&layout, x, y) {
                crate::alttab::AltHit::Commit(id) => {
                    self.alt_tab.cancel();
                    self.wm.focus(id);
                }
                crate::alttab::AltHit::Cancel => {
                    self.alt_tab.cancel();
                }
                crate::alttab::AltHit::None => {}
            }
            return None;
        }
        // Sheet: a press off the notifications goes on to the tiles.
        let sheet_tiles = self.calendar.attached.is_some()
            && self.calendar.open
            && calendar::hit(&self.calendar_layout(), x, y) == calendar::CalHit::Outside;
        if self.calendar.open && !sheet_tiles {
            let layout = self.calendar_layout();
            match calendar::hit(&layout, x, y) {
                calendar::CalHit::Prev => self.calendar.step(-1),
                calendar::CalHit::Next => self.calendar.step(1),
                // Glitter: the rows fly out one by one, the popup stays.
                calendar::CalHit::Clear => self.calendar.list.clear_all(),
                // Rows act on release (`calendar_button`): a press may
                // still turn into a swipe.
                calendar::CalHit::Row(_) => {}
                calendar::CalHit::Outside => self.calendar.open = false,
                calendar::CalHit::Chrome => {}
            }
            return None;
        }
        if self.tablet.recents_open {
            // Acts on release: the press may turn into a scroll or a flick.
            self.recents.press(x, y, Instant::now());
            return Some(Action::Handled);
        }
        if self.config.theme.tablet_mode && crate::tablet::gesture_zone(self.screen, self.theme.density.scale).contains(x, y) && self.tablet.gesture.is_none() {
            self.tablet.gesture = Some(crate::tablet::Gesture::new(x, y, Instant::now()));
            return Some(Action::Handled);
        }
        if self.tasks.open {
            let layout = leafy_apps::tasks::layout_for(self.app_area(self.screen), self.theme.density.scale);
            match leafy_apps::tasks::hit(&self.tasks, &layout, x, y) {
                leafy_apps::TasksHit::Close | leafy_apps::TasksHit::Outside => {
                    self.tasks.open = false;
                }
                leafy_apps::TasksHit::Input => {}
                leafy_apps::TasksHit::Row(_index) => {}
                leafy_apps::TasksHit::Check(index) => self.tasks.toggle(index),
                leafy_apps::TasksHit::Priority(index) => self.tasks.cycle_priority(index),
                leafy_apps::TasksHit::Delete(index) => self.tasks.remove(index),
                leafy_apps::TasksHit::Chrome => {}
            }
            return None;
        }
        if self.gallery.open {
            let layout = leafy_apps::gallery::layout_for(self.app_area(self.screen), self.theme.density.scale);
            match leafy_apps::gallery::hit(&self.gallery, &layout, x, y) {
                leafy_apps::GalleryHit::Close | leafy_apps::GalleryHit::Outside => {
                    if self.gallery.viewer.is_some() {
                        self.gallery.viewer = None;
                    } else {
                        self.gallery.open = false;
                    }
                }
                leafy_apps::GalleryHit::Viewer => {}
                leafy_apps::GalleryHit::SetWallpaper => {
                    if let Some(path) = self.gallery.viewer_path() {
                        self.config.wallpaper_image = path.to_string_lossy().into_owned();
                        self.settings_changed();
                    }
                }
                leafy_apps::GalleryHit::SetCursor => {
                    if let Some(path) = self.gallery.viewer_path() {
                        self.config.cursor_image = path.to_string_lossy().into_owned();
                        self.config.cursor_system = false;
                        self.settings_changed();
                    }
                }
                leafy_apps::GalleryHit::Back => {
                    if let Some(parent) = self.gallery.root.parent().map(|p| p.to_path_buf()) {
                        self.gallery.root = parent;
                        self.gallery.load();
                    }
                }
                leafy_apps::GalleryHit::Cell(index) => {
                    if self.gallery.selected == index {
                        self.gallery.viewer = Some(index);
                    } else {
                        self.gallery.selected = index;
                    }
                }
                leafy_apps::GalleryHit::Chrome => {}
            }
            return None;
        }
        if self.calc.open {
            let layout = leafy_apps::calc::layout_for(&self.calc, self.app_area(self.screen), self.theme.density.scale);
            match leafy_apps::calc::hit(&layout, x, y) {
                leafy_apps::CalcHit::Close | leafy_apps::CalcHit::Outside => {
                    self.calc.open = false;
                }
                leafy_apps::CalcHit::Mode(mode) => self.calc.set_mode(mode),
                leafy_apps::CalcHit::SciKey(index) => {
                    if let Some((_, label)) = layout.sci_keys.get(index) {
                        let label = label.clone();
                        self.calc.press(&label);
                    }
                }
                leafy_apps::CalcHit::ConvCat(index) => self.calc.set_category(index),
                leafy_apps::CalcHit::ConvFrom(index) => self.calc.set_from(index),
                leafy_apps::CalcHit::ConvTo(index) => self.calc.set_to(index),
                leafy_apps::CalcHit::Key(index) => {
                    if let Some((_, label)) = layout.keys.get(index) {
                        let label = label.clone();
                        self.calc.press(&label);
                    }
                }
                leafy_apps::CalcHit::Chrome => {}
            }
            return None;
        }
        if self.files.open {
            let layout = leafy_apps::layout_for(self.app_area(self.screen), self.theme.density.scale);
            match leafy_apps::hit(&self.files, &layout, x, y) {
                leafy_apps::FilesHit::Close | leafy_apps::FilesHit::Outside => self.files.open = false,
                leafy_apps::FilesHit::Back => self.files.go_back(),
                leafy_apps::FilesHit::Fwd => self.files.go_forward(),
                leafy_apps::FilesHit::Up => { self.files.go_up(); }
                leafy_apps::FilesHit::New => {
                    if let Err(e) = self.files.new_folder() {
                        self.files.status = e;
                    }
                }
                leafy_apps::FilesHit::Rename => {
                    self.files.start_rename();
                }
                leafy_apps::FilesHit::Trash => {
                    if let Err(e) = self.files.trash_selected() {
                        self.files.status = e;
                    }
                }
                leafy_apps::FilesHit::Copy => self.files.copy_selected(false),
                leafy_apps::FilesHit::Cut => self.files.copy_selected(true),
                leafy_apps::FilesHit::Paste => {
                    if let Err(e) = self.files.paste() {
                        self.files.status = e;
                    }
                }
                leafy_apps::FilesHit::Archive => {
                    if let Err(e) = self.files.archive_selected() {
                        self.files.status = e;
                    }
                }
                leafy_apps::FilesHit::Search => { self.files.selected = None; }
                leafy_apps::FilesHit::Sort => self.files.cycle_sort(),
                leafy_apps::FilesHit::View => self.files.toggle_view(),
                leafy_apps::FilesHit::Hidden => self.files.toggle_hidden(),
                // The old panel lists no drives (the Files window does).
                leafy_apps::FilesHit::Drive(_) | leafy_apps::FilesHit::Eject(_) => {}
                leafy_apps::FilesHit::Place(index) => {
                    if let Some(place) = leafy_apps::files::places().get(index) {
                        let path = place.path.clone();
                        if path.exists() {
                            self.files.open_path(&path);
                        } else {
                            self.files.status = format!("Missing: {}", path.display());
                        }
                    }
                }
                leafy_apps::FilesHit::Entry(vi) => {
                    if let Some(path) = self.files.click(vi) {
                        let quoted = path.display().to_string().replace('\'', "'\\''");
                        return Some(Action::Spawn(format!("xdg-open '{quoted}'")));
                    }
                }
                leafy_apps::FilesHit::Chrome => {}
            }
            return None;
        }
        if self.notes.open {
            let layout = leafy_apps::notes::layout_for(self.app_area(self.screen), self.theme.density.scale);
            match leafy_apps::notes::hit(&self.notes, &layout, x, y) {
                leafy_apps::notes::NotesHit::Close | leafy_apps::notes::NotesHit::Outside => {
                    if self.notes.dirty {
                        let _ = self.notes.save();
                    }
                    self.notes.open = false;
                }
                leafy_apps::notes::NotesHit::New => self.notes.new_note(),
                leafy_apps::notes::NotesHit::Save => {
                    if let Err(e) = self.notes.save() {
                        self.notify(leafy_core::i18n::t("Notes"), &e);
                    }
                }
                leafy_apps::notes::NotesHit::Delete => {
                    if let Err(e) = self.notes.delete_selected() {
                        self.notify(leafy_core::i18n::t("Notes"), &e);
                    }
                }
                leafy_apps::notes::NotesHit::Row(i) => self.notes.select(i),
                leafy_apps::notes::NotesHit::Editor | leafy_apps::notes::NotesHit::Chrome => {}
            }
            return None;
        }
        if self.game.open {
            let layout = leafy_apps::game::layout_for(self.app_area(self.screen), self.theme.density.scale);
            match leafy_apps::game::hit(&layout, x, y) {
                leafy_apps::game::GameHit::Close | leafy_apps::game::GameHit::Outside => self.game.open = false,
                leafy_apps::game::GameHit::Restart => {
                    let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs();
                    self.game.restart(seed);
                }
                leafy_apps::game::GameHit::Cell(i) => self.game.flip(i),
                leafy_apps::game::GameHit::Chrome => {}
            }
            return None;
        }
        if self.media_pop.open {
            use crate::mediapop::MediaHit;
            let layout = crate::mediapop::layout_for(self.screen, self.theme.density.scale);
            let hit = crate::mediapop::hit(&layout, x, y);
            self.media_pop.pressed(hit);
            let command = match hit {
                MediaHit::Shuffle => {
                    self.media.shuffle = !self.media.shuffle;
                    "playerctl shuffle toggle"
                }
                MediaHit::Previous => "playerctl previous",
                MediaHit::PlayPause => {
                    // Shown at once; the player's own word follows.
                    self.media.playing = !self.media.playing;
                    "playerctl play-pause"
                }
                MediaHit::Next => "playerctl next",
                MediaHit::Repeat => {
                    use leafy_core::media::Repeat;
                    let (next, command) = match self.media.repeat {
                        Repeat::Off => (Repeat::All, "playerctl loop Playlist"),
                        Repeat::All => (Repeat::One, "playerctl loop Track"),
                        Repeat::One => (Repeat::Off, "playerctl loop None"),
                    };
                    self.media.repeat = next;
                    command
                }
                MediaHit::Seek(at) => {
                    self.media_pop.scrub = Some(at);
                    return None;
                }
                MediaHit::Open => {
                    self.media_pop.close();
                    self.open_music();
                    return None;
                }
                MediaHit::Outside => {
                    self.media_pop.close();
                    return None;
                }
                MediaHit::Chrome => return None,
            };
            return Some(Action::Spawn(command.into()));
        }
        if self.clip_panel.open {
            match self.clip_panel.hit(self.screen, self.theme.density.scale, x, y) {
                crate::clipboard::Hit::Outside => self.clip_panel.close(),
                hit => self.clip_panel.press(hit, x, y, Instant::now()),
            }
            return None;
        }
        if self.power.open {
            let layout = power::layout_for(self.screen, self.theme.density.scale);
            match power::hit(&layout, x, y) {
                power::PowerHit::Action(action) => {
                    if action.dangerous() && self.power.armed != Some(action) {
                        self.power.armed = Some(action);
                        return None;
                    }
                    self.power.open = false;
                    self.power.armed = None;
                    return self.run_power(action);
                }
                power::PowerHit::Outside => { self.power.open = false; self.power.armed = None; }
                power::PowerHit::Chrome => {}
            }
            return None;
        }
        if self.bared.open {
            let built = bared::build(&self.config, &self.bared, self.screen, self.theme.density.scale);
            let Some(act) = bared::hit(&built, x, y) else {
                self.bared.drag = bared::grab(&live_bars(&self.bars, &self.config, &self.focus_monitor), x, y);
                return None;
            };
            if let bared::Act::Add(kind) = act {
                // Added when let go (a tap), or dropped where it is dragged.
                self.bared.drag = Some(bared::Drag { grab: bared::Grab::New(kind), from: (x, y), at: (x, y), live: false });
            } else {
                if bared::apply(&mut self.config, &mut self.bared, act) {
                    self.settings_changed();
                }
            }
            return None;
        }
        if self.cc.open {
            self.cc_click(x, y);
            return None;
        }
        if self.search_panel.open {
            let layout = search::layout_with(
                self.screen,
                self.theme.density.scale,
                self.search_panel.spring.position,
                self.search_panel.hits.len(),
                self.search_place(),
            );
            if !layout.pill.contains(x, y) && !layout.results.contains(x, y) {
                self.close_search();
                return None;
            }
            if let Some(index) = layout.row_at(x, y) {
                self.search_panel.selected = index;
                if let Some(hit) = self.search_panel.hits.get(index).cloned() {
                    return self.activate_search(hit);
                }
            }
            return None;
        }
        if self.music.open {
            let layout = self.music_layout();
            let command = match music::hit(&self.music, &layout, x, y) {
                music::MusicHit::Tab(tab) => {
                    self.music.set_tab(tab);
                    return None;
                }
                music::MusicHit::Search => return None,
                music::MusicHit::Row(index) => {
                    if let Some(path) = self.music.click_row(index) {
                        self.music.note_playing(&path);
                        return Some(Action::Spawn(format!(
                            "mpv --no-video -- {}",
                            leafy_core::proc::quote(&path.display().to_string())
                        )));
                    }
                    return None;
                }
                music::MusicHit::Fav => {
                    if let Some(path) = self.music.fav_target(&self.media) {
                        self.music.toggle_fav(&path);
                    }
                    return None;
                }
                music::MusicHit::Shuffle => Some("playerctl shuffle toggle"),
                // Only a window has the slider.
                music::MusicHit::Volume(_) | music::MusicHit::Output | music::MusicHit::Page(_) => None,
                music::MusicHit::Repeat => Some("playerctl loop Playlist"),
                music::MusicHit::Previous => Some("playerctl previous"),
                music::MusicHit::PlayPause => Some("playerctl play-pause"),
                music::MusicHit::Next => Some("playerctl next"),
                music::MusicHit::Seek(frac) => {
                    // Drag-scrub: press starts the drag, release (pointer_button)
                    // emits the seek. A plain click is a zero-length drag and
                    // still seeks on release.
                    self.music.scrubbing = true;
                    self.music.scrub_value = frac;
                    return None;
                }
                music::MusicHit::Lyrics => {
                    self.music.lyrics_open = !self.music.lyrics_open;
                    return None;
                }
                music::MusicHit::LyricLine(line) => {
                    let at = self.music.view.start_of(line)?;
                    return Some(Action::Spawn(seek_command(at)));
                }
                music::MusicHit::Outside => {
                    self.music.open = false;
                    return None;
                }
                music::MusicHit::Chrome => None,
            };
            return command.map(|cmd| Action::Spawn(cmd.to_string()));
        }
        if self.settings.open {
            let scale = self.theme.density.scale;
            let layout =
                settings::layout_for(self.app_area(self.screen), &self.config, &self.settings, scale);
            match settings::hit(&layout, x, y) {
                settings::Hit::Section(section) => {
                    self.settings.section = section;
                    self.settings.selected = 0;
                }
                settings::Hit::Row(kind) => {
                    let rows = settings::visible_rows(&self.config, self.settings.section);
                    if let Some(index) = rows.iter().position(|row| row.kind == kind) {
                        self.settings.selected = index;
                    }
                    if let Some(action) = settings::action(kind) {
                        return self.run_settings_action(action);
                    }
                    let control = rows.iter().find(|row| row.kind == kind).map(|r| r.control);
                    let rect = layout
                        .rows
                        .iter()
                        .find(|(k, _)| *k == kind)
                        .map(|(_, r)| *r);
                    // A switch flips from anywhere; a slider or a choice steps
                    // in the direction of the half that was clicked.
                    let delta = match control {
                        Some(settings::Control::Switch) => 1,
                        _ => {
                            let left = rect.map_or(true, |r| x < r.x + r.w * 0.6);
                            if left {
                                -1
                            } else {
                                1
                            }
                        }
                    };
                    if control == Some(settings::Control::Slider) {
                        // Click anywhere on the row to jump the slider there.
                        if let Some(r) = rect {
                            let track = settings::slider_track(r, scale);
                            if x >= track.x - 12.0 * scale {
                                let f = ((x - track.x) / track.w).clamp(0.0, 1.0);
                                if settings::set_fraction(&mut self.config, kind, f) {
                                    self.settings_changed();
                                }
                                return None;
                            }
                        }
                    }
                    if settings::adjust(&mut self.config, kind, delta) {
                        self.settings_changed();
                    }
                }
                settings::Hit::Close | settings::Hit::Outside => self.settings.open = false,
                settings::Hit::Chrome => {}
            }
            return None;
        }
        if self.launcher.open {
            // Topmost hit wins: app icons are pushed after their folder card.
            if let Some(hit) = self.hits.iter().rev().find(|h| h.rect.contains(x, y)).cloned() {
                if let HitAction::App(index) = hit.action {
                    let entry = self.apps.entries.get(index)?;
                    let cmd = apps::launch_command(entry, apps::terminal_exec());
                    self.close_launcher();
                    return Some(Action::Spawn(cmd));
                }
                if let HitAction::Power = hit.action {
                    // Power lives in the start menu footer now; the bar keeps
                    // no separate power chip next to the tray.
                    self.close_launcher();
                    self.power.open = true;
                    self.power.armed = None;
                    return None;
                }
                if let HitAction::Notification(_) = hit.action {
                    // Handled on release (tap, swipe), see `pointer_button`.
                    return None;
                }
                if let HitAction::Launcher = hit.action {
                    self.close_launcher();
                    return Some(Action::CloseLauncher);
                }
                if let HitAction::StartFolder(slot) = hit.action {
                    // Out of the whole tile (also from its mini-icon preview,
                    // a 58 px square a round card would cover).
                    let tile = self
                        .hits
                        .iter()
                        .find(|h| h.action == HitAction::StartFolder(slot) && h.id.starts_with("start-folder:"))
                        .map_or(hit.rect, |h| Rect::new(h.rect.x, h.rect.y, h.rect.w, h.rect.w));
                    self.open_start_folder(slot, tile);
                    return None;
                }
                if let HitAction::StartBack = hit.action {
                    self.close_start_folder();
                    return None;
                }
                if let HitAction::StartPage(p) = hit.action {
                    self.launcher.page = p;
                    return None;
                }
            }
            // Inside a folder, a click on the empty sheet goes back to the
            // category grid; from the grid it closes the menu.
            if self.close_start_folder() {
                return None;
            }
            self.close_launcher();
            return Some(Action::CloseLauncher);
        }

        // Window Decor press (Glitter103 DecorScreen): after every modal
        // panel above, before bar hits. Consuming the press stops the
        // compositor forwarding it to the client under the title bar.
        if !self.launcher.open {
            let scale = self.theme.density.scale;
            let screen = self.screen;
            if self.decor.pointer_press(&mut self.wm, screen, x, y, scale, Instant::now()).is_some() {
                return Some(Action::Handled);
            }
        }
        let hit = self.hits.iter().rev().find(|h| h.rect.contains(x, y)).cloned()?;
        if let Some(pop) = pop_of(&hit.action) {
            self.bar_taps[pop as usize] = Some((x, y));
        }
        match hit.action {
            HitAction::Launcher => {
                if self.launcher.open {
                    self.close_launcher();
                    Some(Action::CloseLauncher)
                } else {
                    self.open_launcher();
                    Some(Action::ToggleLauncher)
                }
            }
            HitAction::Clock => {
                self.launch_app("clock", None);
                None
            }
            HitAction::Clips => {
                self.toggle_clips();
                self.clip_panel.bar |= self.clip_panel.open;
                None
            }
            HitAction::Addon(id) => self.addon_tap(id),
            HitAction::Ai => {
                self.toggle_ai();
                None
            }
            HitAction::Recorder => {
                self.launch_app("record", None);
                None
            }
            HitAction::Media => {
                self.toggle_media_pop();
                None
            }
            HitAction::Power => {
                self.power.open = !self.power.open;
                if self.power.open {
                    self.alt_tab.cancel();
                    self.cc.open = false;
                    self.search_panel.open = false;
                    self.music.open = false;
                    self.settings.open = false;
                    self.close_launcher();
                }
                None
            }
            HitAction::ControlCenter => {
                if self.cc.open {
                    self.cc.open = false;
                } else {
                    self.open_cc();
                }
                None
            }
            HitAction::Calendar => {
                if self.calendar.open {
                    self.calendar.open = false;
                } else {
                    self.open_calendar();
                }
                None
            }
            HitAction::Search => {
                self.open_search();
                self.search_panel.bar = true;
                None
            }
            // The dock: opened on release, unless the icon is moved.
            HitAction::App(index) if hit.id.starts_with("app:") => {
                let screen = self.screens.iter().map(|s| s.1).find(|r| r.contains(x, y)).unwrap_or(self.screen);
                let tiles: Vec<(usize, Rect)> = self
                    .hits
                    .iter()
                    .filter(|h| h.id.starts_with("app:") && screen.contains(h.rect.x + h.rect.w * 0.5, h.rect.y + h.rect.h * 0.5))
                    .filter_map(|h| if let HitAction::App(a) = h.action { Some((a, h.rect)) } else { None })
                    .collect();
                let vertical = tiles.len() > 1 && tiles[0].1.x == tiles[1].1.x;
                self.dock_drag.press(index, &tiles, vertical, x, y);
                Some(Action::Handled)
            }
            HitAction::App(index) => {
                let entry = self.apps.entries.get(index)?;
                Some(Action::Spawn(apps::launch_command(entry, apps::terminal_exec())))
            }
            HitAction::Workspace(ws) => {
                self.wm.switch_workspace(ws);
                Some(Action::Workspace(ws))
            }
            HitAction::ShowDesktop => {
                self.show_desktop();
                None
            }
            HitAction::StartFolder(_) | HitAction::StartBack | HitAction::StartPage(_) => None,
            HitAction::Notification(_) => None,
            HitAction::Tray => {
                self.tray_open = !self.tray_open;
                if self.tray_open {
                    self.cc.open = false;
                    self.calendar.open = false;
                    self.power.open = false;
                    self.media_pop.close();
                }
                None
            }
            HitAction::TrayIcon(_) | HitAction::TrayMenu(_) | HitAction::TrayBack => self.run_tray_hit(hit.action, x, y),
            HitAction::AltTab(id) => {
                self.tray_open = false;
                self.alt_tab.cancel();
                self.wm.focus(id);
                None
            }
            HitAction::WinCtl(id, k) => {
                match k {
                    0 => self.pending_actions.push(Action::CloseWindow(id)),
                    1 => {
                        self.decor.snapped.retain(|s| *s != id);
                        let work = self.work_area_of(id);
                        self.wm.toggle_maximize(id, work);
                        self.wm.focus(id);
                    }
                    _ => {
                        self.wm.set_minimized(id, true);
                    }
                }
                Some(Action::Handled)
            }
        }
    }

    /// A click on the tray flyout: an icon (left: the app, right: its
    /// menu, middle: its secondary action) or a menu row.
    fn run_tray_hit(&mut self, action: HitAction, x: f32, y: f32) -> Option<Action> {
        match action {
            HitAction::TrayIcon(index) => {
                let item = self.tray.items.get(index)?.clone();
                let (px, py) = self.pointer.unwrap_or((x, y));
                let (cx, cy) = (px.round() as i32, py.round() as i32);
                match self.pointer_btn {
                    0x112 => self.tray.requests.push(crate::tray::Request::Secondary { key: item.key.clone(), x: cx, y: cy }),
                    0x111 => self.tray.toggle_menu(index),
                    _ if item.item_is_menu && item.has_menu => self.tray.toggle_menu(index),
                    _ => {
                        // Like Glitter: an app that already has a window
                        // comes forward; otherwise the icon's own action.
                        let id = item.id.to_lowercase();
                        let window = (!id.is_empty())
                            .then(|| self.wm.windows().iter().rev().find(|w| w.app_id.to_lowercase() == id || w.app_id.to_lowercase().ends_with(&format!(".{id}"))).map(|w| w.id))
                            .flatten();
                        match window {
                            Some(w) => {
                                self.wm.set_minimized(w, false);
                                self.wm.focus(w);
                            }
                            None => self.tray.requests.push(crate::tray::Request::Activate { key: item.key.clone(), x: cx, y: cy }),
                        }
                        self.tray_open = false;
                    }
                }
                Some(Action::Handled)
            }
            HitAction::TrayMenu(id) => {
                if self.tray.pick(id) {
                    self.tray_open = false;
                }
                Some(Action::Handled)
            }
            HitAction::TrayBack => {
                self.tray.back();
                Some(Action::Handled)
            }
            _ => None,
        }
    }

    /// One start-menu category opens as a card grown out of `from` (its
    /// tile; empty: out of the middle).
    fn open_start_folder(&mut self, slot: usize, from: Rect) {
        self.launcher.folder = Some(slot);
        self.launcher.folder_closing = None;
        self.launcher.page = 0;
        self.launcher.folder_morph = self.config.theme.animations.then(|| crate::morph::Morph::open(from));
    }

    /// The open category's card shrinks back into its tile. `true` when a
    /// category was open.
    fn close_start_folder(&mut self) -> bool {
        let Some(slot) = self.launcher.folder.take() else { return false };
        self.launcher.page = 0;
        let from = self.launcher.folder_morph.map(|m| m.from).unwrap_or_default();
        if self.config.theme.animations {
            self.launcher.folder_closing = Some(slot);
            self.launcher.folder_morph = Some(crate::morph::Morph::close(from));
        }
        true
    }

    /// The start menu (or tablet drawer) `startmenu` draws, when it is one.
    pub fn start_look(&self) -> Option<crate::startmenu::Look> {
        look_of(&self.config.theme)
    }

    /// The app Enter starts.
    fn start_choice(&self) -> Option<usize> {
        let first = self.launcher.results.first().copied().filter(|_| !self.launcher.query.is_empty());
        self.start_menu.chosen().or(first)
    }

    /// Typed while the start menu is open: a folder's name or the search.
    fn start_key(&mut self, c: Option<char>, backspace: bool, enter: bool) {
        if self.start_menu.is_naming() {
            self.start_menu.name_key(c, backspace, enter);
            return;
        }
        self.start_menu.searched();
        match c {
            Some(' ') if self.launcher.query.is_empty() => {}
            Some(c) => self.launcher_type(c),
            None if backspace => self.launcher_backspace(),
            None => {}
        }
    }

    /// Act on what the start menu reported (outside a press).
    fn start_out(&mut self, out: crate::startmenu::Out) {
        use crate::startmenu::Out;
        match out {
            Out::None => {}
            Out::Launch(app) => {
                if let Some(cmd) = self.apps.entries.get(app).map(|e| apps::launch_command(e, apps::terminal_exec())) {
                    self.close_launcher();
                    self.pending_actions.push(Action::Spawn(cmd));
                }
            }
            Out::Menu(app, x, y) => self.open_icon_menu(app, x, y),
            Out::Typing => {
                if self.config.theme.tablet_mode {
                    self.osk_show(crate::osk::Purpose::Text, false, None);
                }
            }
            Out::Files => {
                self.close_launcher();
                self.open_files(None);
            }
            Out::Settings => {
                self.close_launcher();
                self.open_settings_at(None);
            }
            Out::Power => {
                self.close_launcher();
                self.power.open = true;
                self.power.armed = None;
            }
            Out::Close => self.close_launcher(),
        }
    }

    pub fn open_launcher(&mut self) {
        self.icon_menu = None;
        self.tray_open = false;
        self.calendar.open = false;
        self.close_search();
        self.launcher.page = 0;
        self.launcher.folder = None;
        self.launcher.open = true;
        self.drawer.reset();
        self.start_menu.reset();
        self.launcher.opened_at = Some(Instant::now());
        self.power.open = false;
        self.clip_panel.close();
        self.media_pop.close();
        self.launcher.closed_at = None;
        self.apps.ensure_scanned();
        self.apps.refresh_if_stale(APP_INDEX_MAX_AGE);
        self.refresh_launcher();
        self.launcher.open_spring.set_target(1.0);
    }

    pub fn close_launcher(&mut self) {
        if self.launcher.open {
            self.launcher.open = false;
            self.launcher.folder = None;
            self.launcher.page = 0;
            self.launcher.query.clear();
            self.launcher.results.clear();
            self.launcher.closed_at = Some(Instant::now());
            self.launcher.open_spring.set_target(0.0);
            self.drawer.press = None;
            self.drawer.menu = None;
            if self.config.theme.tablet_mode {
                self.osk_hide();
            }
        }
    }

    pub fn launcher_type(&mut self, ch: char) {
        if !self.launcher.open {
            self.open_launcher();
        }
        if self.launcher.query.len() < 128 {
            self.launcher.query.push(ch);
            self.drawer.scroll = 0.0;
            self.refresh_launcher();
        }
    }

    pub fn launcher_backspace(&mut self) {
        self.launcher.query.pop();
        self.drawer.scroll = 0.0;
        self.refresh_launcher();
    }

    /// Rebuild the Glitter result list: calculator first, then apps, open
    /// windows, settings pages, system actions and the web fallback.
    pub fn refresh_search(&mut self) {
        self.apps.ensure_scanned();
        let raw = self.search_panel.query.trim().to_string();
        let mut hits = Vec::with_capacity(search::MAX_ROWS);
        if raw.is_empty() {
            let mut apps = Vec::new();
            self.apps.search("", 5, &mut apps);
            hits.extend(apps.into_iter().map(SearchHit::App));
        } else if let Some(command) = raw.strip_prefix('>') {
            self.queue_file_search("");
            let command = command.trim();
            if !command.is_empty() {
                hits.push(SearchHit::Command(command.to_string()));
            }
        } else if let Some(colours) = search::color_rows(&raw) {
            // Glitter returns only colour notations for a colour query.
            hits = colours;
            self.queue_file_search("");
        } else {
            if let Some(s) = search::timer(&raw) {
                if s > 0 {
                    hits.push(SearchHit::Timer(s));
                }
                if !self.clock.timers.is_empty() {
                    hits.push(SearchHit::Timer(0));
                }
            }
            let units = leafy_apps::units::answer(&raw);
            self.rates_wait = units == Some(leafy_apps::units::Answer::Rates);
            match units {
                Some(leafy_apps::units::Answer::Is(value)) => hits.push(SearchHit::Calc {
                    title: format!("= {value}"),
                    sub: format!("{raw}  ·  {}", leafy_core::i18n::t("Enter copies the result")),
                    copy: value,
                }),
                Some(_) => hits.push(SearchHit::Calc { title: leafy_core::i18n::t("Fetching exchange rates…").into(), sub: raw.clone(), copy: String::new() }),
                None => {}
            }
            if let Some(value) = search::arithmetic(&raw) {
                hits.push(SearchHit::Calc {
                    title: format!("= {value}"),
                    sub: format!("{raw}  ·  {}", leafy_core::i18n::t("Enter copies the result")),
                    copy: value,
                });
            }
            let mut apps = Vec::new();
            self.apps.search(&raw, 6, &mut apps);
            hits.extend(apps.into_iter().map(SearchHit::App));

            let q = raw.to_lowercase();
            if q.chars().count() >= 2 {
                for window in self.wm.windows().iter().rev() {
                    if hits.len() >= search::MAX_ROWS {
                        break;
                    }
                    let name = format!("{} {}", window.title, window.app_id).to_lowercase();
                    if name.contains(&q) {
                        hits.push(SearchHit::Window {
                            id: window.id,
                            title: if window.title.is_empty() {
                                window.app_id.clone()
                            } else {
                                window.title.clone()
                            },
                            sub: format!("{} · {}", leafy_core::i18n::t("Window is open"), window.app_id),
                        });
                    }
                }
                for section in settings::Section::ALL {
                    if hits.len() >= search::MAX_ROWS {
                        break;
                    }
                    let hay = format!("{} {}", section.name(), section.hint()).to_lowercase();
                    if hay.contains(&q) {
                        hits.push(SearchHit::Settings(section));
                    }
                }
                if q.chars().count() >= 3 {
                    hits.extend(settings::find_options(&q, 4).into_iter().map(|(label, section)| SearchHit::Setting(label, section)));
                }
                // Power actions, found by their English or Polish name. The
                // lock hit used to run `loginctl lock-session`, which nothing
                // in a LeafyUI session listens to.
                for &action in power::ACTIONS {
                    if hits.len() < search::MAX_ROWS && q.chars().count() >= 2 && action.keywords().iter().any(|k| k.starts_with(q.as_str()) || q.starts_with(k)) {
                        hits.push(SearchHit::Power(action));
                    }
                }
            }
            hits.push(SearchHit::Web(raw.clone()));
            self.queue_file_search(&raw);
        }
        trim_hits(&mut hits, self.search_rows());
        self.search_panel.hits = hits;
        if self.search_panel.selected >= self.search_panel.hits.len() {
            self.search_panel.selected = 0;
        }
    }

    fn activate_search(&mut self, hit: SearchHit) -> Option<Action> {
        self.close_search();
        match hit {
            SearchHit::App(index) => {
                let entry = self.apps.entries.get(index)?;
                Some(Action::Spawn(apps::launch_command(entry, apps::terminal_exec())))
            }
            SearchHit::Timer(s) => {
                if s > 0 {
                    self.clock.start_timer(s, "", leafy_core::clock::now_ms());
                } else {
                    self.clock.timers.clear();
                }
                self.save_clock();
                None
            }
            SearchHit::Calc { copy, .. } | SearchHit::Color { copy, .. } => Some(Action::Spawn(
                format!("printf %s {} | wl-copy", leafy_core::proc::quote(&copy)),
            )),
            SearchHit::File { path, is_dir } => {
                if is_dir {
                    self.open_files(Some(std::path::Path::new(&path)));
                    None
                } else {
                    Some(Action::Spawn(format!("xdg-open {}", leafy_core::proc::quote(&path))))
                }
            }
            SearchHit::Window { id, .. } => {
                self.wm.focus(id);
                None
            }
            SearchHit::Settings(section) => {
                self.open_settings_at(Some(section));
                None
            }
            SearchHit::Setting(label, section) => {
                self.open_settings_page(Some(format!("{section:?}/{label}")));
                None
            }
            SearchHit::Power(action) => self.run_power(action),
            SearchHit::Command(cmd) => Some(Action::Spawn(cmd)),
            SearchHit::Web(query) => Some(Action::Spawn(format!(
                "xdg-open '{}'",
                web_url(&query)
            ))),
        }
    }

    pub fn refresh_launcher(&mut self) {
        self.apps.ensure_scanned();
        let mut results = std::mem::take(&mut self.launcher.results);
        // The category grid reads the whole index; `results` stays populated
        // for callers that still ask for the flat list.
        self.apps.search(&self.launcher.query, usize::MAX, &mut results);
        self.launcher.results = results;
    }

    /// Play system sound `id` (`sounds::CATALOG`, Glitter `Sfx.play`) when
    /// the settings let it, the same one at most every 60 ms (130 ms for
    /// the volume tick, so a drag ticks rather than buzzes).
    pub fn sfx(&mut self, id: &'static str) {
        if !self.config.sounds.plays(id) || cfg!(test) {
            return;
        }
        let now = Instant::now();
        let gap = Duration::from_millis(if id == "volume" { 130 } else { 60 });
        if self.sfx_last.iter().any(|(k, at)| *k == id && now.duration_since(*at) < gap) {
            return;
        }
        self.sfx_last.retain(|(k, _)| *k != id);
        self.sfx_last.push((id, now));
        if let Some(cmd) = leafy_core::sounds::command(&self.config.sounds.theme, id, self.config.sounds.volume) {
            self.pending_actions.push(Action::Spawn(cmd));
        }
    }

    /// `cmd` after system sound `id` has played (sleep, power off), or
    /// `cmd` alone when that sound is off.
    fn after_sfx(&self, id: &str, cmd: &str) -> String {
        match (self.config.sounds.plays(id) && !cfg!(test)).then(|| leafy_core::sounds::command(&self.config.sounds.theme, id, self.config.sounds.volume)).flatten() {
            Some(sound) => format!("{sound}; {cmd}"),
            None => cmd.to_string(),
        }
    }

    /// The Clock app's file, once a second: what the bar shows, what rings.
    fn tick_timer(&mut self, now: Instant) -> bool {
        use leafy_core::clock::{digits, now_ms, Clock, Event, Phase};
        if let Some((id, since, last)) = self.ringing {
            if !self.toast.as_ref().is_some_and(|t| t.id == id) || now.duration_since(since) > Duration::from_secs(60) {
                self.ringing = None;
            } else if now.duration_since(last) > Duration::from_secs(2) {
                self.ringing = Some((id, since, now));
                self.sfx("alarm");
            }
        }
        if !cfg!(test) && self.clock_seen.1.is_none_or(|t| now.duration_since(t) >= Duration::from_secs(1)) {
            self.clock_seen.1 = Some(now);
            let at = std::fs::metadata(leafy_core::clock::file()).and_then(|m| m.modified()).ok();
            if at != self.clock_seen.0 {
                self.clock_seen.0 = at;
                self.clock = Clock::load();
            }
        }
        let ms = now_ms();
        // An alarm of the minute the session began in has passed.
        let minute = self.dt.hour * 60 + self.dt.minute;
        let begun = self.clock_seen.2.replace(minute).is_some_and(|m| m != minute).then_some((self.dt.weekday, minute));
        self.look_for_update(ms);
        let events = self.clock.due(ms, begun);
        if !events.is_empty() {
            self.save_clock();
        }
        for e in events {
            let t = leafy_core::i18n::t;
            let (title, body, long) = match e {
                Event::Timer(name) => (t("Time is up"), if name.is_empty() { t("The timer has ended.").to_string() } else { name }, true),
                Event::Alarm(name) => (t("Alarm"), if name.is_empty() { format!("{:02}:{:02}", self.dt.hour, self.dt.minute) } else { name }, true),
                Event::Phase(Phase::Work) => (t("Back to work"), t("The break is over.").to_string(), false),
                Event::Phase(p) => (t(p.label()), t("Time to rest.").to_string(), false),
            };
            let id = self.next_internal_id;
            self.next_internal_id = id.wrapping_add(1).max(crate::notify::INTERNAL_ID_BASE);
            let mut n = Notification { icon: "preferences-system-time".into(), app: t("Clock").into(), urgency: 2, ..Notification::internal(id, title, &body) };
            if long {
                // Until dismissed, over "do not disturb" too.
                n.ttl = None;
                n.actions = vec![("snooze".into(), t("5 more minutes").into())];
                self.ringing = Some((id, now, now));
            }
            self.push_notification(n);
            self.sfx("alarm");
        }
        let pomo = self.clock.pomo.map(|(_, run)| (digits(((run.left(ms) + 999) / 1000) as u32), !run.paused()));
        let day = self.dt.weekday;
        let tiles = pomo != self.cc.pomo || self.cc.osk != self.osk.open;
        (self.cc.pomo, self.cc.osk) = (pomo, self.osk.open);
        if tiles || begun.is_some() || self.cc.open {
            self.cc.alarm = self.clock.next_alarm(day, minute).map_or(String::new(), |m| format!("{:02}:{:02}", m / 60, m % 60));
        }
        let shown = self.clock.shown(ms);
        let key = |s: &Option<leafy_core::clock::Shown>| s.map(|s| (s.secs, s.paused, format!("{:?}", s.what)));
        let moved = key(&shown) != key(&self.timer);
        if moved {
            self.timer = shown;
            self.cc.timer = shown.map(|s| (digits(s.secs), !s.paused));
        }
        moved || tiles && self.cc.open
    }

    fn save_clock(&mut self) {
        if !cfg!(test) {
            self.clock.save();
            self.clock_seen.0 = std::fs::metadata(leafy_core::clock::file()).and_then(|m| m.modified()).ok();
        }
    }

    /// The battery saver on or off, by hand.
    pub fn set_saver(&mut self, on: bool) {
        self.saver_refused = !on;
        if on != self.config.saver.on {
            leafy_core::saver::set(&mut self.config, on);
            self.settings_changed();
        }
        self.follow_saver();
    }

    /// The saver by the battery (`draining`: none without one): on at the
    /// chosen charge, off when the charger comes.
    fn tick_saver(&mut self, draining: Option<bool>) {
        let was = std::mem::replace(&mut self.saver_drained, draining);
        if draining == Some(false) {
            self.saver_refused = false;
            if was == Some(true) && self.config.saver.on {
                self.set_saver(false);
                self.saver_refused = false;
            }
        }
        let at = self.config.saver.auto_at;
        if draining == Some(true) && at > 0 && !self.config.saver.on && !self.saver_refused {
            let level = self.modules.snapshot(sources::BATTERY).and_then(|s| s.get("capacity").and_then(|p| p.trim().parse::<f32>().ok()));
            if level.is_some_and(|l| l <= at as f32) {
                self.set_saver(true);
                self.notify(leafy_core::i18n::t("Battery saver"), leafy_core::i18n::t("On until the charger is connected."));
            }
        }
        self.follow_saver();
    }

    /// The parts of the saver outside the config, whoever switched it (the
    /// settings window does it through the file).
    fn follow_saver(&mut self) {
        let s = &self.config.saver;
        self.cc.saver = s.on;
        let (cpu, dim) = (s.on && s.cpu, if s.on { s.dim } else { 0 });
        if cpu != self.saver_now.0 {
            self.saver_now.0 = cpu;
            // Back to the profile there was before.
            let kept = leafy_core::proc::quote(&leafy_core::paths::runtime_dir().join("leafy-profile").to_string_lossy());
            self.pending_actions.push(Action::Spawn(if cpu {
                format!("command -v powerprofilesctl >/dev/null && {{ p=$(powerprofilesctl get); [ \"$p\" = power-saver ] || echo \"$p\" > {kept}; powerprofilesctl set power-saver; }}")
            } else {
                format!("command -v powerprofilesctl >/dev/null && powerprofilesctl set \"$(cat {kept} 2>/dev/null || echo balanced)\"")
            }));
        }
        if dim != self.saver_now.1 {
            self.saver_now.1 = dim;
            let (now, most) = (crate::display::brightness(), dim as f32 / 100.0);
            // Turned up or down by hand since: left as it is.
            if let Some((old, set)) = self.saver_bright.take() {
                if (now - set).abs() < 0.04 && (dim == 0 || old <= most) {
                    self.brightness_to(old);
                } else if dim > 0 {
                    self.saver_bright = Some((old, most));
                    self.brightness_to(most);
                }
            } else if dim > 0 && now > most {
                self.saver_bright = Some((now, most));
                self.brightness_to(most);
            }
        }
    }

    /// Seconds without input after which the screen goes off; 0: never.
    pub fn screen_off_after(&self) -> u32 {
        let (s, usual) = (&self.config.saver, self.config.output.screen_off_s);
        match s.screen_off_s {
            most if s.on && most > 0 => if usual == 0 { most } else { usual.min(most) },
            _ => usual,
        }
    }

    /// Once at the chosen level and once more at a third of it.
    fn warn_battery(&mut self, draining: bool) {
        let at = self.config.output.low_battery;
        let level = self.modules.snapshot(sources::BATTERY).and_then(|s| s.get("capacity").and_then(|p| p.trim().parse::<f32>().ok()));
        let Some(level) = level.filter(|_| draining && at > 0).map(|l| l.round() as u32) else {
            self.warned = None;
            return;
        };
        let step = if level <= at / 3 { at / 3 } else if level <= at { at } else { return };
        if self.warned.is_none_or(|w| step < w) {
            self.warned = Some(step);
            let body = format!("{level}%. {}", leafy_core::i18n::t("Connect the charger."));
            self.notify(leafy_core::i18n::t("Low battery"), &body);
        }
    }

    /// Raise a notification from the shell itself.
    pub fn notify(&mut self, title: &str, body: &str) {
        let id = self.next_internal_id;
        self.next_internal_id = self.next_internal_id.wrapping_add(1).max(crate::notify::INTERNAL_ID_BASE);
        self.push_notification(Notification::internal(id, title, body));
    }

    /// A notification arrived (from the daemon or the shell). Returns
    /// `false` when it was dropped because its app is muted in settings.
    pub fn push_notification(&mut self, mut n: Notification) -> bool {
        n.body = crate::notify::plain_text(&n.body);
        let app = n.app.trim().to_string();
        if !app.is_empty() && !self.notif_apps.iter().any(|a| a == &app) {
            self.notif_apps.push(app.clone());
            crate::sysstate::save_notification_apps(&self.notif_apps);
        }
        if !app.is_empty() && self.config.theme.notif_blocked.iter().any(|b| b.eq_ignore_ascii_case(&app)) {
            self.pending_actions.push(Action::NotificationClosed { id: n.id, reason: crate::notify::CLOSED_DISMISSED });
            return false;
        }
        // `replaces_id`: update in place and move to the top of the list.
        self.notifications.retain(|old| old.id != n.id);
        let now = Instant::now();
        let replacing_toast = self.toast.as_ref().is_some_and(|t| t.id == n.id);
        if !self.config.theme.dnd || n.urgency >= 2 {
            if replacing_toast {
                if let Some(t) = self.toast.as_mut() {
                    t.until = Some(crate::notify::Toast::until(&n, now));
                }
            } else {
                self.toast = Some(crate::notify::Toast::new(&n, now));
                self.sfx("notify");
            }
        }
        self.notifications.push(n);
        if self.notifications.len() > crate::notify::HISTORY_MAX {
            self.notifications.remove(0);
        }
        true
    }

    /// Remove a notification; `reason` goes to the app (`notify::CLOSED_*`).
    /// The daemon's own `CloseNotification` passes `CLOSED_BY_CALL` and
    /// expects the signal too.
    pub fn close_notification(&mut self, id: u32, reason: u32) {
        let before = self.notifications.len();
        self.notifications.retain(|n| n.id != id);
        if self.toast.as_ref().is_some_and(|t| t.id == id) {
            self.toast = None;
        }
        if self.notifications.len() != before && id < crate::notify::INTERNAL_ID_BASE {
            self.pending_actions.push(Action::NotificationClosed { id, reason });
        }
    }

    /// One short question a day, on a thread that ends with it.
    fn look_for_update(&mut self, ms: i64) {
        if self.update_at.is_some_and(|at| ms >= at) {
            self.update_at = Some(ms + leafy_core::update::DAY.as_millis() as i64 + 60_000);
            if self.config.update_check {
                let (tx, rx) = std::sync::mpsc::channel();
                std::thread::spawn(move || {
                    if let Some(new) = leafy_core::update::daily() {
                        let _ = tx.send(new);
                    }
                });
                self.update_rx = Some(rx);
            }
        }
        use std::sync::mpsc::TryRecvError;
        match self.update_rx.as_ref().map(|rx| rx.try_recv()) {
            Some(Ok(new)) => {
                self.update_rx = None;
                let t = leafy_core::i18n::t;
                let id = self.next_internal_id;
                self.next_internal_id = id.wrapping_add(1).max(crate::notify::INTERNAL_ID_BASE);
                self.push_notification(Notification { icon: "leafyui".into(), app: "LeafyUI".into(), actions: vec![("default".into(), t("Open").into()), ("update".into(), t("Update").into())], ..Notification::internal(id, t("New version of LeafyUI"), &new.about) });
            }
            Some(Err(TryRecvError::Disconnected)) => self.update_rx = None,
            _ => {}
        }
    }

    /// Run a notification's action (clicking a card runs `default`).
    pub fn invoke_notification(&mut self, id: u32, key: &str) {
        let Some(n) = self.notifications.iter().find(|n| n.id == id) else { return };
        let resident = n.resident;
        let update = n.app == "LeafyUI" && n.actions.iter().any(|a| a.0 == "update");
        if id >= crate::notify::INTERNAL_ID_BASE && key == "snooze" {
            let name = if n.body == leafy_core::i18n::t("The timer has ended.") { String::new() } else { n.body.clone() };
            self.clock.start_timer(300, &name, leafy_core::clock::now_ms());
            self.save_clock();
        }
        if id >= crate::notify::INTERNAL_ID_BASE && update {
            self.launch_app("store", Some("update"));
        }
        if id < crate::notify::INTERNAL_ID_BASE {
            self.pending_actions.push(Action::NotificationAction { id, key: key.to_string() });
        }
        if resident {
            if self.toast.as_ref().is_some_and(|t| t.id == id) {
                self.toast = None;
            }
        } else {
            self.close_notification(id, crate::notify::CLOSED_DISMISSED);
        }
    }

    /// Remove every notification ("Clear" in the clock popup).
    pub fn clear_notifications(&mut self) {
        let ids: Vec<u32> = self.notifications.iter().map(|n| n.id).collect();
        for id in ids {
            self.close_notification(id, crate::notify::CLOSED_DISMISSED);
        }
        self.toast = None;
    }

    pub fn show_osd(&mut self, kind: OsdKind, value: f32) {
        self.osd = Some(Osd::new(kind, value, self.osd.take()));
    }

    /// Caps Lock, as the keyboard says after every key.
    pub fn set_caps(&mut self, on: bool) {
        if std::mem::replace(&mut self.caps, on) != on {
            self.show_osd(OsdKind::Caps, on as u8 as f32);
        }
    }

    /// A key of the volume, brightness and player row.
    fn press_media_key(&mut self, key: crate::osd::MediaKey) {
        use crate::osd::MediaKey::*;
        match key {
            Volume(n) => self.apply_scroll(crate::scroll::ScrollTarget::Volume, -n, Instant::now()),
            Brightness(n) => {
                let level = ((crate::display::brightness() * 20.0).round() as i32 + n).clamp(0, 20) as f32 / 20.0;
                self.brightness_to(level);
                self.show_osd(OsdKind::Brightness, level);
            }
            Mute => {
                let muted = !self.muted_now();
                self.mute_hint = Some((muted, Instant::now() + Duration::from_millis(1500)));
                self.pending_actions.push(Action::Spawn(format!("wpctl set-mute @DEFAULT_AUDIO_SINK@ {}", muted as u8)));
                self.show_osd(OsdKind::Volume, if muted { 0.0 } else { self.shown_volume() });
            }
            MicMute => {
                // Nothing on the bar follows the microphone: asked now.
                let muted = !crate::sysstate::mic_muted();
                self.pending_actions.push(Action::Spawn(format!("wpctl set-mute @DEFAULT_AUDIO_SOURCE@ {}", muted as u8)));
                self.show_osd(OsdKind::Mic, !muted as u8 as f32);
            }
            Player(what) => self.pending_actions.push(Action::Spawn(format!("playerctl {what}"))),
        }
    }

    fn muted_now(&self) -> bool {
        match self.mute_hint {
            Some((m, until)) if Instant::now() < until => m,
            _ => self.audio_muted(),
        }
    }

    fn brightness_to(&mut self, v: f32) {
        self.cc.bright = v;
        // The backlight file directly; `brightnessctl` when it is not
        // writable (Android's HLG curve either way).
        if let Some(cmd) = crate::display::set_brightness(v) {
            self.pending_actions.retain(|a| !matches!(a, Action::Spawn(c) if c.starts_with("brightnessctl")));
            self.pending_actions.push(Action::Spawn(cmd));
        }
    }

    /// The card's own slider, dragged to `x`.
    fn drag_osd(&mut self, x: f32) {
        let Some(osd) = &mut self.osd else { return };
        let (kind, v) = (osd.kind, (osd.value_at(x) * 100.0).round() / 100.0);
        if v == osd.value {
            return;
        }
        osd.value = v;
        if kind == OsdKind::Brightness {
            return self.brightness_to(v);
        }
        self.volume_hint = Some((v, Instant::now() + Duration::from_millis(1500)));
        self.pending_actions.retain(|a| !matches!(a, Action::Spawn(c) if crate::scroll::is_volume_command(c)));
        self.pending_actions.push(Action::Spawn(crate::scroll::volume_command((v * 100.0).round() as i32, self.muted_now())));
        self.mute_hint = None;
    }

    /// Control-socket handler. Pure state manipulation plus an optional action.
    pub fn handle(&mut self, request: &Request) -> (Reply, Option<Action>) {
        let ok = |value: J| (Reply::ok(value), None);
        match request {
            Request::Ping => ok(J::obj_from([("pong", J::Bool(true))])),
            Request::Version => ok(J::obj_from([("version", J::s(leafy_core::VERSION))])),
            Request::Reload => (
                Reply::ok(J::obj_from([("reload", J::Bool(true))])),
                Some(Action::Reload),
            ),
            Request::Quit => (
                Reply::ok(J::obj_from([("quit", J::Bool(true))])),
                Some(Action::Quit),
            ),
            Request::Stats => {
                let stats = self.modules.stats();
                ok(J::obj_from([
                    ("bars", J::Num(self.bars.len() as f64)),
                    ("modules_loaded", J::Num(stats.loaded as f64)),
                    ("module_heap", J::Num(stats.heap_bytes as f64)),
                    ("apps", J::Num(self.apps.len() as f64)),
                    ("apps_heap", J::Num(self.apps.heap_bytes() as f64)),
                    ("glyphs", J::Num(self.text.cached_glyphs() as f64)),
                    ("text_heap", J::Num(self.text.heap_bytes() as f64)),
                    ("windows", J::Num(self.wm.windows().len() as f64)),
                    ("launcher_open", J::Bool(self.launcher.open)),
                ]))
            }
            Request::ThemeGet => {
                let t = &self.theme;
                ok(J::obj_from([
                    ("seed", J::s(self.config.theme.seed.to_hex())),
                    (
                        "mode",
                        J::s(if t.mode == Mode::Light {
                            "light"
                        } else {
                            "dark"
                        }),
                    ),
                    (
                        "variant",
                        J::s(t.variant.name()),
                    ),
                    ("primary", J::s(t.roles.primary.to_hex())),
                    ("surface", J::s(t.roles.surface.to_hex())),
                    ("dynamic", J::Bool(self.config.theme.dynamic)),
                ]))
            }
            Request::ThemeSeed(seed) => match Color::from_hex(seed) {
                Some(c) => {
                    self.set_theme_seed(c);
                    ok(J::obj_from([("seed", J::s(c.to_hex()))]))
                }
                None => (Reply::error(format!("invalid colour `{seed}`")), None),
            },
            Request::ThemeMode(mode) => {
                let parsed = match mode.as_str() {
                    "light" => Some(leafy_core::config::ModeSetting::Light),
                    "dark" => Some(leafy_core::config::ModeSetting::Dark),
                    "auto" => Some(leafy_core::config::ModeSetting::Auto),
                    _ => None,
                };
                match parsed {
                    Some(m) => {
                        self.config.theme.mode = m;
                        crate::accent::fit_mode(&mut self.config);
                        self.theme = theme_for(&self.config, self.auto_light);
                        ok(J::obj_from([("mode", J::s(mode.clone()))]))
                    }
                    None => (Reply::error("mode must be light, dark or auto"), None),
                }
            }
            Request::ThemeVariant(variant) => {
                let Some(scheme) = Variant::parse(variant) else {
                    return (Reply::error(format!("unknown variant `{variant}`")), None);
                };
                self.config.theme.scheme = scheme;
                self.theme = theme_for(&self.config, self.auto_light);
                ok(J::obj_from([("variant", J::s(variant.clone()))]))
            }
            Request::ThemeDynamic(enabled) => {
                self.config.theme.dynamic = *enabled;
                self.theme = theme_for(&self.config, self.auto_light);
                ok(J::obj_from([("dynamic", J::Bool(*enabled))]))
            }
            Request::GlassGet => ok(glass_json(&self.config.glass)),
            Request::GlassSet { key, value } => {
                match set_glass(&mut self.config.glass, key, *value) {
                    Ok(()) => ok(glass_json(&self.config.glass)),
                    Err(e) => (Reply::error(e), None),
                }
            }
            Request::BarGet(bar) if bar.is_empty() => ok(J::Obj(vec![(
                "bars".into(),
                J::Arr(
                    self.config
                        .bars
                        .iter()
                        .map(|b| {
                            J::obj_from([
                                ("id", J::s(b.id.clone())),
                                ("role", J::s(b.role.name())),
                                ("edge", J::s(b.edge.name())),
                                ("monitor", J::s(b.monitor.clone().unwrap_or_default())),
                            ])
                        })
                        .collect(),
                ),
            )])),
            Request::BarGet(bar) => {
                let Some(spec) = self.config.bar(bar) else {
                    return (Reply::error(format!("no bar `{bar}`")), None);
                };
                ok(J::obj_from([
                    ("id", J::s(spec.id.clone())),
                    ("edge", J::s(spec.edge.name())),
                    ("depth", J::Num(spec.thickness as f64)),
                    ("align", J::s(spec.align.name())),
                    ("floating", J::Bool(spec.floating)),
                    ("autohide", J::Bool(spec.autohide)),
                    ("gap", J::Num(spec.gap as f64)),
                    ("start", widgets_json(&spec.start.widgets)),
                    ("center", widgets_json(&spec.center.widgets)),
                    ("end", widgets_json(&spec.end.widgets)),
                ]))
            }
            Request::BarSet { bar, key, value } => {
                match apply_bar_set(&mut self.config, bar, key, value) {
                    Ok(()) => {
                        self.layout_all_cached();
                        ok(J::obj_from([
                            ("bar", J::s(bar.clone())),
                            ("key", J::s(key.clone())),
                        ]))
                    }
                    Err(e) => (Reply::error(e), None),
                }
            }
            Request::LayoutGet => {
                let bars = self
                    .config
                    .bars
                    .iter()
                    .map(|b| {
                        J::obj_from([
                            ("id", J::s(b.id.clone())),
                            ("role", J::s(b.role.name())),
                            ("edge", J::s(b.edge.name())),
                            ("depth", J::Num(b.thickness as f64)),
                            ("floating", J::Bool(b.floating)),
                            ("autohide", J::Bool(b.autohide)),
                            ("start", widgets_json(&b.start.widgets)),
                            ("center", widgets_json(&b.center.widgets)),
                            ("end", widgets_json(&b.end.widgets)),
                        ])
                    })
                    .collect();
                ok(J::obj_from([
                    ("window_mode", J::s(self.config.window_mode.name())),
                    ("bars", J::Arr(bars)),
                ]))
            }
            Request::LayoutPreset(name) => {
                if !self.config.apply_preset(name) {
                    return (
                        Reply::error(format!(
                            "unknown preset `{name}` (leafy, gnome, taskbar, minimal)"
                        )),
                        None,
                    );
                }
                self.wm.set_mode(self.config.window_mode);
                self.relayout = true;
                ok(J::obj_from([
                    ("preset", J::s(name.clone())),
                    ("window_mode", J::s(self.config.window_mode.name())),
                ]))
            }
            Request::Settings(value) => {
                let action = value.as_deref().unwrap_or("toggle");
                let window = self.wm.windows().iter().rev().find(|w| w.app_id == "leafy-settings" && !w.closing).map(|w| w.id);
                let open = if action == "toggle" {
                    window.is_none()
                } else {
                    !matches!(action, "close" | "off" | "false")
                };
                self.settings.open = false;
                if open {
                    self.open_settings();
                } else if let Some(id) = window {
                    return (Reply::ok(J::obj_from([("settings", J::Bool(false))])), Some(Action::CloseWindow(id)));
                }
                if open {
                    self.close_launcher();
                }
                ok(J::obj_from([("settings", J::Bool(open))]))
            }
            Request::Files(value) => {
                let action = value.as_deref().unwrap_or("toggle");
                let mut parts = action.splitn(2, ' ');
                let verb = parts.next().unwrap_or("toggle");
                let open = !matches!(verb, "close" | "off" | "false");
                if open {
                    let path = parts.next().map(|t| t.trim()).filter(|t| !t.is_empty());
                    self.open_files(path.map(std::path::Path::new));
                }
                ok(J::obj_from([("files", J::Bool(open))]))
            }
            // Notes (with its Tasks tab) and the calculator are windows of
            // `leafy-app`; one Notes window takes every launch.
            Request::Notes(value) => {
                let close = matches!(value.as_deref(), Some("close" | "off" | "false"));
                if !close {
                    self.launch_app("notes", None);
                }
                ok(J::obj_from([("notes", J::Bool(!close))]))
            }
            Request::Calc(value) => {
                let close = matches!(value.as_deref(), Some("close" | "off" | "false"));
                if !close {
                    self.launch_app("calc", None);
                }
                ok(J::obj_from([("calc", J::Bool(!close))]))
            }
            Request::Tasks(value) => {
                let close = matches!(value.as_deref(), Some("close" | "off" | "false"));
                if !close {
                    // `leafy-app tasks` hands over to an open Notes window.
                    self.launch_app("tasks", None);
                }
                ok(J::obj_from([("tasks", J::Bool(!close))]))
            }
            Request::Gallery(value) => {
                let open = !matches!(value.as_deref(), Some("close" | "off" | "false"));
                self.gallery.open = false;
                if open {
                    self.open_gallery();
                }
                ok(J::obj_from([("gallery", J::Bool(open))]))
            }
            Request::Game(value) => {
                let action = value.as_deref().unwrap_or("toggle");
                let open = if action == "toggle" { !self.game.open } else { !matches!(action, "close" | "off" | "false") };
                self.game.open = open;
                if open { self.files.open = false; self.notes.open = false; self.tasks.open = false; self.calc.open = false; self.settings.open = false; self.music.open = false; self.cc.open = false; self.power.open = false; self.close_launcher(); }
                ok(J::obj_from([("game", J::Bool(open)), ("moves", J::Num(self.game.moves as f64))]))
            }
            Request::Drag => {
                let files = leafy_apps::files::Clip::dragged().paths;
                self.pending_actions.push(Action::DragFiles(files));
                ok(J::obj_from([("drag", J::Bool(true))]))
            }
            Request::Dropped(files) => {
                self.pending_actions.push(Action::Dropped(files.clone()));
                ok(J::Null)
            }
            Request::Lock => {
                self.lock.lock();
                ok(J::obj_from([("lock", J::Bool(true))]))
            }
            Request::Recording(word) => {
                self.rec = match word.as_str() {
                    "on" => 2,
                    "paused" => 1,
                    _ => 0,
                };
                ok(J::obj_from([("recording", J::s(word.clone()))]))
            }
            Request::Osd(kind, value) => match OsdKind::parse(kind) {
                Some(k) => {
                    self.show_osd(k, *value);
                    ok(J::obj_from([("osd", J::s(kind.clone()))]))
                }
                None => (Reply::error("osd volume|brightness|caps|mic 0..100"), None),
            },
            Request::Macro(line) if line == "status" => {
                let m = self.macro_state;
                ok(J::obj_from([
                    ("clicking", J::Bool(m.clicking)),
                    ("recording", J::Bool(m.recording)),
                    ("playing", J::Bool(m.playing)),
                    ("events", J::Num(m.events as f64)),
                    ("x", J::Num(self.pointer.map_or(0.0, |p| p.0 as f64).round())),
                    ("y", J::Num(self.pointer.map_or(0.0, |p| p.1 as f64).round())),
                ]))
            }
            Request::Macro(line) => (Reply::ok(J::obj_from([("macro", J::s(line.clone()))])), Some(Action::Macro(line.clone()))),
            Request::KeysRaw(on) => {
                self.raw_until = on.then(|| Instant::now() + Duration::from_secs(20));
                ok(J::obj_from([("raw", J::Bool(*on))]))
            }
            Request::Auto(name) => {
                let ran = self.run_automation(name);
                ok(J::obj_from([("ran", J::Bool(ran))]))
            }
            // (Built in, or a program from the Store.)
            Request::App(name, _) if name == "picker" && leafy_core::extras::have("picker") => {
                self.shot.start_color();
                ok(J::obj_from([("app", J::s("picker"))]))
            }
            Request::App(name, arg) => {
                self.launch_app(name, arg.as_deref());
                ok(J::obj_from([("app", J::s(name.clone()))]))
            }
            Request::Music(value) => {
                let action = value.as_deref().unwrap_or("open");
                let open = !matches!(action, "close" | "off" | "false");
                self.music.open = false;
                if open {
                    self.open_music();
                }
                ok(J::obj_from([("music", J::Bool(open))]))
            }
            Request::Search(value) => {
                let action = value.as_deref().unwrap_or("toggle");
                // Anything else than a switch is what to look for.
                let query = Some(action).filter(|a| !matches!(*a, "toggle" | "open" | "on" | "true" | "close" | "off" | "false"));
                let open = if action == "toggle" {
                    !self.search_panel.open
                } else {
                    !matches!(action, "close" | "off" | "false")
                };
                if open {
                    self.open_search();
                    if let Some(q) = query {
                        self.search_panel.query = q.to_string();
                        self.refresh_search();
                    }
                } else {
                    self.close_search();
                }
                ok(J::obj_from([("search", J::Bool(open))]))
            }
            Request::Cc(value) => {
                let action = value.as_deref().unwrap_or("toggle");
                let open = if action == "toggle" {
                    !self.cc.open
                } else {
                    !matches!(action, "close" | "off" | "false")
                };
                if open {
                    self.open_cc();
                } else {
                    self.cc.open = false;
                }
                ok(J::obj_from([("control_center", J::Bool(open))]))
            }
            Request::Tray(value) => {
                let action = value.as_deref().unwrap_or("toggle");
                let mut words = action.split_whitespace();
                match (words.next().unwrap_or("toggle"), words.next().and_then(|n| n.parse::<i32>().ok())) {
                    ("menu", Some(n)) => {
                        self.tray_open = true;
                        self.tray.toggle_menu(n.max(0) as usize);
                    }
                    ("pick", Some(id)) => {
                        if self.tray.pick(id) {
                            self.tray_open = false;
                        }
                    }
                    ("back", _) => self.tray.back(),
                    ("toggle", _) => self.tray_open = !self.tray_open,
                    (verb, _) => self.tray_open = !matches!(verb, "close" | "off" | "false"),
                }
                if self.tray_open {
                    self.cc.open = false;
                    self.calendar.open = false;
                    self.power.open = false;
                    self.media_pop.close();
                }
                let items: Vec<J> = self.tray.items.iter().map(|i| J::Str(format!("{} ({})", i.title, i.id))).collect();
                ok(J::obj_from([("tray", J::Bool(self.tray_open)), ("items", J::Arr(items))]))
            }
            Request::AltTab(action) => {
                let action = action.as_deref().unwrap_or("next");
                match action {
                    "next" | "1" => {
                        self.alt_tab.step(&self.wm, 1);
                    }
                    "prev" | "-1" | "back" => {
                        self.alt_tab.step(&self.wm, -1);
                    }
                    "commit" | "enter" => {
                        if let Some(id) = self.alt_tab.commit() {
                            self.wm.focus(id);
                        }
                    }
                    "cancel" | "close" | "off" => {
                        self.alt_tab.cancel();
                    }
                    _ => {
                        self.alt_tab.step(&self.wm, 1);
                    }
                }
                ok(J::obj_from([
                    ("alttab", J::Bool(self.alt_tab.open)),
                    ("count", J::Num(self.alt_tab.wins.len() as f64)),
                    ("index", J::Num(self.alt_tab.idx as f64)),
                ]))
            }
            Request::DecorCfg { key, value } => {
                if !key.is_empty() {
                    let d = &mut self.config.decor;
                    let bad = |k: &str| Reply::error(format!("decor key `{k}` needs a value"));
                    let parsed = (|| -> Result<(), String> {
                        match key.as_str() {
                            "mode" => {
                                if matches!(value.as_str(), "quickshell" | "hyprbars" | "off") { d.mode = value.clone(); } else { return Err("decor mode must be quickshell, hyprbars or off".into()); }
                            }
                            "side" => { if matches!(value.as_str(), "left" | "right") { d.side = value.clone(); } else { return Err("decor side must be left or right".into()); } }
                            "style" => { if matches!(value.as_str(), "dots" | "dotsx" | "icons") { d.style = value.clone(); } else { return Err("decor style must be dots, dotsx or icons".into()); } }
                            "compact" => { d.compact = value.parse().map_err(|_| "decor compact must be 0, 1, 3 or 5".to_string())?; }
                            "tiled_bars" => { d.tiled_bars = matches!(value.as_str(), "on" | "true" | "1" | "yes"); if !matches!(value.as_str(), "on" | "off" | "true" | "false" | "1" | "0" | "yes" | "no") { return Err("decor tiled_bars needs on/off".into()); } }
                            "autohide" => { d.autohide = matches!(value.as_str(), "on" | "true" | "1" | "yes"); if !matches!(value.as_str(), "on" | "off" | "true" | "false" | "1" | "0" | "yes" | "no") { return Err("decor autohide needs on/off".into()); } }
                            "border" => { d.border = value.parse().map_err(|_| "decor border needs a number".to_string())?; }
                            "rounding" => { d.rounding = value.parse().map_err(|_| "decor rounding needs a number".to_string())?; }
                            "dim_inactive" => { d.dim_inactive = matches!(value.as_str(), "on" | "true" | "1" | "yes"); if !matches!(value.as_str(), "on" | "off" | "true" | "false" | "1" | "0" | "yes" | "no") { return Err("decor dim_inactive needs on/off".into()); } }
                            "dim_strength" => { d.dim_strength = value.parse().map_err(|_| "decor dim_strength needs a number".to_string())?; }
                            "inactive_opacity" => { d.inact_opacity = value.parse().map_err(|_| "decor inactive_opacity needs a number".to_string())?; }
                            "frame_shadow" => { d.frame_shadow = matches!(value.as_str(), "on" | "true" | "1" | "yes"); if !matches!(value.as_str(), "on" | "off" | "true" | "false" | "1" | "0" | "yes" | "no") { return Err("decor frame_shadow needs on/off".into()); } }
                            _ => return Err(format!("unknown decor key `{key}`")),
                        }
                        Ok(())
                    })();
                    match parsed {
                        Ok(()) => {
                            let clean = self.config.decor.clone().sanitized();
                            self.config.decor = clean.clone();
                            self.decor.sync_cfg(clean);
                            self.theme.frame_shadow = self.config.decor.frame_shadow;
                        }
                        Err(e) => {
                            let _ = bad(key);
                            return (Reply::error(e), None);
                        }
                    }
                }
                let d = &self.config.decor;
                ok(decor_json(d))
            }
            Request::FrameShadow(on) => {
                // `frameshadow` / `frameshadow get` parse as FrameShadow(false);
                // to_line() round-trips `frameshadow on/off` only, so a bare
                // get is indistinguishable. Treat false-at-default as get:
                // only apply when changing state AND value was explicit is
                // impossible here; safest: report current state, and apply
                // the requested value (explicit `off` and get both report,
                // get with shadow on mistakenly turning it off is avoided by
                // only turning off when currently on via explicit off — same
                // value). Apply value, then report.
                self.config.decor.frame_shadow = *on;
                let clean = self.config.decor.clone().sanitized();
                self.config.decor = clean;
                self.decor.sync_cfg(self.config.decor.clone());
                self.theme.frame_shadow = self.config.decor.frame_shadow;
                ok(J::obj_from([("frame_shadow", J::Bool(self.config.decor.frame_shadow))]))
            }
            Request::Decorkick => ok(J::obj_from([("decorkick", J::Bool(true))])),
            Request::Window(action) => {
                let id = match action.as_str() {
                    "minimize" => self.wm.focused().filter(|id| self.wm.set_minimized(*id, true)),
                    "restore" => {
                        let ws = self.wm.active_workspace();
                        let last = self.wm.windows().iter().filter(|w| w.workspace == ws && w.minimized && !w.closing).map(|w| w.id).last();
                        last.filter(|id| self.wm.set_minimized(*id, false)).inspect(|id| { self.wm.focus(*id); })
                    }
                    "maximize" => self.wm.focused().filter(|id| {
                        let work = self.work_area_of(*id);
                        self.wm.toggle_maximize(*id, work)
                    }),
                    "close" => self.wm.focused().inspect(|id| self.pending_actions.push(Action::CloseWindow(*id))),
                    // An app raising its own window (a second launch handed
                    // its file to the running one).
                    a if a.starts_with("focus:") => {
                        let app = &a["focus:".len()..];
                        let w = self.wm.windows().iter().rev().find(|w| w.app_id == app && !w.closing).map(|w| w.id);
                        w.inspect(|id| {
                            self.wm.set_minimized(*id, false);
                            self.wm.focus(*id);
                        })
                    }
                    _ => return (Reply::error("window minimize|restore|maximize|close|focus:APP_ID"), None),
                };
                ok(J::obj_from([("window", J::Num(id.map_or(-1.0, |id| id as f64)))]))
            }
            Request::Open(what) => {
                use settings::SettingsAction as A;
                if what == "recents" {
                    // Tablet overview (tests, scripts, a key binding).
                    self.open_recents();
                    return (Reply::ok(J::obj_from([("open", J::s(what))])), None);
                }
                if what == "clips" || what == "emoji" {
                    if what == "clips" { self.toggle_clips() } else { self.toggle_emoji() }
                    return (Reply::ok(J::obj_from([("open", J::s(what))])), None);
                }
                if what == "song" {
                    self.toggle_media_pop();
                    return (Reply::ok(J::obj_from([("open", J::s(what))])), None);
                }
                if let Some(layout) = what.strip_prefix("console") {
                    // `open console` or `open console-wii`.
                    self.open_console();
                    if let Some(l) = layout.strip_prefix('-').filter(|l| crate::console::LAYOUTS.iter().any(|(n, _)| n == l)) {
                        self.console.set_shape(crate::console::Shape::parse(l));
                    }
                    return (Reply::ok(J::obj_from([("open", J::s(what))])), None);
                }
                if what == "cc" {
                    self.open_cc();
                    return (Reply::ok(J::obj_from([("open", J::s(what))])), None);
                }
                let action = match what.as_str() {
                    "power" => A::OpenPower,
                    "calendar" => A::OpenCalendar,
                    "bars" => A::EditBars,
                    "start" => A::OpenStart,
                    "cursor" => A::PickCursor,
                    "lock" => A::Lock,
                    "login" | "login-edit" => A::Login { edit: what == "login-edit" },
                    "clear-notifications" => A::ClearNotifications,
                    _ => return (Reply::error("open power|calendar|bars|start|cursor|lock|login|login-edit|clear-notifications|recents|cc|song|console"), None),
                };
                let act = self.run_settings_action(action);
                (Reply::ok(J::obj_from([("open", J::s(what))])), act)
            }
            Request::WindowMode(mode) => match WindowMode::parse(mode) {
                Some(mode) => {
                    self.config.window_mode = mode;
                    self.wm.set_mode(mode);
                    self.relayout = true;
                    ok(J::obj_from([("window_mode", J::s(mode.name()))]))
                }
                None => (
                    Reply::error("mode must be floating, tiling or scrolling"),
                    None,
                ),
            },
            Request::Modules => {
                let mut list = Vec::new();
                for (kind, loaded, subscribers) in self.modules.slots() {
                    list.push(J::obj_from([
                        ("kind", J::s(kind)),
                        ("loaded", J::Bool(loaded)),
                        ("subscribers", J::Num(subscribers as f64)),
                    ]));
                }
                ok(J::Obj(vec![("modules".into(), J::Arr(list))]))
            }
            Request::ModuleSet { kind, enabled } => {
                if let Some(module) = self.config.modules.iter_mut().find(|m| &m.kind == kind) {
                    module.enabled = *enabled;
                } else {
                    let mut module = leafy_core::config::ModuleConfig::new(kind);
                    module.enabled = *enabled;
                    self.config.modules.push(module);
                }
                if *enabled && !self.modules.is_registered(kind) {
                    let cfg = self.config.module(kind);
                    sources::register(&mut self.modules, &cfg, kind);
                }
                ok(J::obj_from([
                    ("kind", J::s(kind.clone())),
                    ("enabled", J::Bool(*enabled)),
                ]))
            }
            Request::Workspace(ws) => {
                self.wm.switch_workspace(*ws);
                (
                    Reply::ok(J::obj_from([("workspace", J::Num(*ws as f64))])),
                    Some(Action::Workspace(*ws)),
                )
            }
            Request::Screenshot(mode) => {
                if mode.as_deref() == Some("area") {
                    self.shot.start_picking();
                    (Reply::ok(J::obj_from([("screenshot", J::s("area"))])), None)
                } else {
                    (
                        Reply::ok(J::obj_from([("screenshot", J::s("screen"))])),
                        Some(Action::Screenshot { region: None, delay_ms: 0 }),
                    )
                }
            }
            Request::Spawn(command) => (
                Reply::ok(J::obj_from([("spawn", J::s(command.clone()))])),
                Some(Action::Spawn(command.clone())),
            ),
            Request::Launcher(arg) => {
                if matches!(arg.as_deref(), Some("close" | "off" | "false")) {
                    self.close_launcher();
                    return (Reply::ok(J::obj_from([("launcher", J::Bool(false))])), Some(Action::CloseLauncher));
                }
                self.open_launcher();
                // `leafyctl launcher folder:N`: straight into category N.
                if let Some(n) = arg.as_deref().and_then(|a| a.strip_prefix("folder:")).and_then(|n| n.parse::<usize>().ok()) {
                    self.open_start_folder(n.min(apps::AppCategory::ALL.len() - 1), Rect::default());
                }
                (
                    Reply::ok(J::obj_from([("launcher", J::Bool(true))])),
                    Some(Action::ToggleLauncher),
                )
            }
            Request::Notify { title, body } => {
                self.notify(title, body);
                ok(J::obj_from([("shown", J::Bool(true))]))
            }
        }
    }

    fn layout_all_cached(&mut self) {
        // Drop geometry so the compositor rebuilds it with the real output
        // size; a bar rect is not a screen rect.
        self.relayout = true;
    }
}

fn widgets_json(widgets: &[WidgetSpec]) -> J {
    J::Arr(
        widgets
            .iter()
            .map(|w| J::obj_from([("kind", J::s(w.kind.clone())), ("id", J::s(w.id.clone()))]))
            .collect(),
    )
}

fn decor_json(d: &leafy_core::config::DecorConfig) -> J {
    J::obj_from([
        ("mode", J::s(d.mode.clone())),
        ("side", J::s(d.side.clone())),
        ("style", J::s(d.style.clone())),
        ("compact", J::Num(d.compact as f64)),
        ("autohide", J::Bool(d.autohide)),
        ("border", J::Num(d.border as f64)),
        ("rounding", J::Num(d.rounding as f64)),
        ("dim_inactive", J::Bool(d.dim_inactive)),
        ("dim_strength", J::Num(d.dim_strength as f64)),
        ("inactive_opacity", J::Num(d.inact_opacity as f64)),
        ("frame_shadow", J::Bool(d.frame_shadow)),
    ])
}

fn glass_json(glass: &Glass) -> J {
    J::obj_from([
        ("blur_radius", J::Num(glass.blur_radius as f64)),
        ("blur_passes", J::Num(glass.blur_passes as f64)),
        ("refraction", J::Num(glass.refraction as f64)),
        ("dispersion", J::Num(glass.dispersion as f64)),
        ("thickness", J::Num(glass.thickness as f64)),
        ("tint_strength", J::Num(glass.tint_strength as f64)),
        ("opacity", J::Num(glass.opacity as f64)),
        ("saturation", J::Num(glass.saturation as f64)),
        ("brightness", J::Num(glass.brightness as f64)),
        ("contrast", J::Num(glass.contrast as f64)),
        ("noise", J::Num(glass.noise as f64)),
        ("edge_softness", J::Num(glass.edge_softness as f64)),
        ("squircle", J::Num(glass.squircle as f64)),
    ])
}

fn set_glass(glass: &mut Glass, key: &str, value: f32) -> Result<(), String> {
    match key {
        "blur_radius" => glass.blur_radius = value,
        "blur_passes" => glass.blur_passes = value.round().max(1.0) as u8,
        "refraction" => glass.refraction = value,
        "dispersion" => glass.dispersion = value,
        "thickness" => glass.thickness = value,
        "tint_strength" => glass.tint_strength = value,
        "opacity" => glass.opacity = value,
        "saturation" => glass.saturation = value,
        "brightness" => glass.brightness = value,
        "contrast" => glass.contrast = value,
        "noise" => glass.noise = value,
        "edge_softness" => glass.edge_softness = value,
        "squircle" => glass.squircle = value,
        other => return Err(format!("unknown glass key `{other}`")),
    }
    *glass = glass.sanitized();
    Ok(())
}

fn parse_widget_move(value: &str) -> Result<(&str, Align), String> {
    let mut parts = value.split_whitespace();
    let a = parts.next().ok_or("needs <id> <zone>")?;
    let b = parts.next().ok_or("needs <id> <zone>")?;
    Ok(if let Some(zone) = Align::parse(a) {
        (b, zone)
    } else {
        (
            a,
            Align::parse(b).ok_or("zone must be start, center or end")?,
        )
    })
}

fn split_zone_widget(value: &str) -> Result<(Align, &str), String> {
    let mut parts = value.splitn(2, char::is_whitespace);
    let zone = parts.next().ok_or("needs <zone> <widget>")?;
    let widget = parts.next().ok_or("needs <zone> <widget>")?;
    let align = Align::parse(zone).ok_or("zone must be start, center or end")?;
    if widget.trim().is_empty() {
        return Err("needs <zone> <widget>".into());
    }
    Ok((align, widget.trim()))
}

fn apply_bar_set(config: &mut Config, bar: &str, key: &str, value: &str) -> Result<(), String> {
    let spec = config
        .bars
        .iter_mut()
        .find(|b| b.id == bar)
        .ok_or_else(|| format!("no bar `{bar}`"))?;
    match key {
        "edge" => spec.edge = Edge::from_name(value).ok_or("edge must be top/bottom/left/right")?,
        "depth" | "thickness" => {
            spec.thickness = value.parse::<f32>().map_err(|_| "depth needs a number")?
        }
        // One token aligns the bar itself; two tokens align a widget, so the
        // same verb covers both KDE-style controls.
        "align" => {
            if value.split_whitespace().count() == 2 {
                let (id, zone) = parse_widget_move(value)?;
                if !spec.move_widget(id, zone) {
                    return Err(format!("no widget `{id}`"));
                }
            } else {
                spec.align = Align::parse(value).ok_or("align must be start/center/end")?;
            }
        }
        "length" => spec.length = Length::parse(value).ok_or("length must be full/fit/px")?,
        "floating" => spec.floating = matches!(value, "1" | "true" | "on" | "yes"),
        "autohide" => spec.autohide = matches!(value, "1" | "true" | "on" | "yes"),
        "autohide_overlap" => spec.autohide_overlap = matches!(value, "1" | "true" | "on" | "yes"),
        "autohide_timeout_ms" => {
            spec.autohide_timeout_ms = value.parse().map_err(|_| "timeout needs milliseconds")?
        }
        "autohide_delay_ms" => {
            spec.autohide_delay_ms = value.parse().map_err(|_| "delay needs milliseconds")?
        }
        "reserve_space" => spec.reserve_space = matches!(value, "1" | "true" | "on" | "yes"),
        "offset" => spec.offset = value.parse().map_err(|_| "offset needs a number")?,
        "add" => {
            let (zone, entry) = split_zone_widget(value)?;
            spec.add_widget(zone, leafy_core::config::widget_from_str(entry));
        }
        "remove" => {
            let id = value.split_whitespace().last().unwrap_or("");
            if id.is_empty() || !spec.remove_widget(id) {
                return Err(format!("no widget `{id}`"));
            }
        }
        "move" => {
            let (id, zone) = parse_widget_move(value)?;
            if !spec.move_widget(id, zone) {
                return Err(format!("no widget `{id}`"));
            }
        }
        "reverse" => spec.reverse = matches!(value, "1" | "true" | "on" | "yes"),
        "gap" => spec.gap = value.parse().map_err(|_| "gap needs a number")?,
        "glass" => spec.glass = value.to_string(),
        "monitor" => {
            spec.monitor = if value.is_empty() || value == "*" {
                None
            } else {
                Some(value.to_string())
            }
        }
        other => return Err(format!("unknown bar key `{other}`")),
    }
    Ok(())
}

/// App ids of the open windows, sorted and without duplicates: the dock
/// order of running apps that are not pinned stays put when focus changes.
/// A held volume key: the wait, then the pace.
const MEDIA_DELAY: Duration = Duration::from_millis(380);
const MEDIA_REPEAT: Duration = Duration::from_millis(70);

/// How many copied texts are kept.
const CLIPS: usize = 30;

fn running_apps(wm: &Wm) -> Vec<String> {
    let mut running: Vec<String> = wm
        .windows()
        .iter()
        .filter(|w| !w.closing && !w.app_id.is_empty())
        .map(|w| w.app_id.clone())
        .collect();
    running.sort();
    running.dedup();
    running
}

/// Which app entries the dock shows, for one app-index generation, pin list
/// and set of running apps. Matching pins against every entry used to run on
/// every frame and allocate thousands of lowercase strings each time.
struct DockCache {
    generation: u64,
    pinned: String,
    shows: String,
    running: Vec<String>,
    indices: Vec<usize>,
}

fn dock_indices_cached(cache: &mut Option<DockCache>, apps: &AppIndex, running: &[String], dock_widget: &WidgetSpec) -> Vec<usize> {
    let (pinned, shows) = (dock_widget.get("pinned").unwrap_or(""), dock_widget.get("apps").unwrap_or(""));
    if let Some(c) = cache.as_ref() {
        if c.generation == apps.generation() && c.pinned == pinned && c.shows == shows && c.running == running {
            return c.indices.clone();
        }
    }
    let indices = dock_entry_indices(apps, running, dock_widget);
    *cache = Some(DockCache {
        generation: apps.generation(),
        pinned: pinned.to_string(),
        shows: shows.to_string(),
        running: running.to_vec(),
        indices: indices.clone(),
    });
    indices
}

/// The entry a pin names exactly: desktop id, name or executable.
fn find_pin_exact(apps: &AppIndex, pin: &str) -> Option<usize> {
    let exe = |e: &crate::apps::AppEntry| {
        let first = e.exec.split_whitespace().next().unwrap_or("");
        first.rsplit('/').next().unwrap_or(first).to_ascii_lowercase()
    };
    apps.entries
        .iter()
        .position(|e| e.id.eq_ignore_ascii_case(pin) || e.name.eq_ignore_ascii_case(pin) || exe(e) == pin)
}

/// Hand-written configs: a pin that is part of an app's name or command.
fn find_pin_loose(apps: &AppIndex, pin: &str) -> Option<usize> {
    apps.entries
        .iter()
        .position(|e| e.name.to_ascii_lowercase().contains(pin) || e.exec.to_ascii_lowercase().contains(pin))
}

fn dock_entry_indices(apps: &AppIndex, running: &[String], dock_widget: &WidgetSpec) -> Vec<usize> {
    // Dock shows pinned apps only (config `pinned = firefox,files,...` on
    // the dock widget), plus any running app that is not pinned yet — the
    // preview8 bug was showing the first 10 scanned apps at random.
    //
    // A pin may list alternatives separated by `|`: the first one installed
    // is used. The default pins are "a browser | a file manager | a
    // terminal", so a machine with two terminals no longer gets two
    // identical terminal tiles.
    let pinned_raw = dock_widget.get("pinned").unwrap_or("");
    let mut out: Vec<usize> = Vec::new();
    for pin in pinned_raw.split(',') {
        let alts: Vec<String> = pin
            .split('|')
            .map(|alt| alt.trim().to_ascii_lowercase())
            .filter(|alt| !alt.is_empty())
            .collect();
        // Every alternative is tried exactly before any loosely, so "zen"
        // matching some command by accident never beats an installed
        // "librewolf" further down the list.
        let found = alts
            .iter()
            .find_map(|alt| find_pin_exact(apps, alt))
            .or_else(|| alts.iter().find_map(|alt| find_pin_loose(apps, alt)));
        if let Some(i) = found {
            if !out.contains(&i) {
                out.push(i);
            }
        }
    }
    let pins = out.len();
    for run in running {
        if let Some(i) = apps.entries.iter().position(|e| entry_matches(e, run)) {
            if !out.contains(&i) {
                out.push(i);
            }
        }
    }
    match dock_widget.get("apps") {
        Some("open") => out.retain(|i| running.iter().any(|r| entry_matches(&apps.entries[*i], r))),
        Some("pinned") => out.truncate(pins),
        _ => {}
    }
    out
}

fn paint_dock(
    rect: Rect,
    apps: &mut AppIndex,
    dock_cache: &mut Option<DockCache>,
    drag: &crate::dockdrag::DockDrag,
    dock_widget: &WidgetSpec,
    icon_cache: &mut IconCache,
    env: &mut Env,
    theme: &Theme,
    scene: &mut Scene,
    hits: &mut Vec<Hit>,
    running: &[String],
    scale: f32,
    pointer: Option<(f32, f32)>,
    tile_fx: &crate::segfx::TileFxMap,
    spec: &BarSpec,
) {
    apps.ensure_scanned();
    let edge = spec.edge;
    let vertical = edge.is_vertical();
    let has_leaf = dock_has_leaf(spec);
    let tile = dock_tile(spec, scale);
    let gap = dock_space(spec, tile, scale);
    let mut indices = dock_indices_cached(dock_cache, apps, running, dock_widget);
    if let Some(order) = drag.order().filter(|o| o.len() == indices.len() && indices.iter().all(|i| o.contains(i))) {
        indices = order.to_vec();
    }
    let count = indices.len();
    let start_w = if !has_leaf { 0.0 } else if count > 0 { (36.0 * scale).round() } else { tile };
    // A little bigger than the marks on the app tiles: it has no tile.
    let leaf = (29.0 * scale).round();
    let start_gap = if count > 0 && has_leaf { (10.0 * scale).round() } else { 0.0 };
    let lens = dock_lens(spec, apps, &indices, running, tile, scale);
    let apps_total = lens.iter().sum::<f32>() + (count as f32 - 1.0).max(0.0) * gap;
    let total = apps_total + start_w + start_gap;
    // Along the bar, and the line the tiles stand on across it.
    let mut at = if vertical { rect.y + (rect.h - total) * 0.5 } else { rect.x + (rect.w - total) * 0.5 };
    let across = if vertical { rect.x + (rect.w - tile) * 0.5 } else { rect.y + (rect.h - tile) * 0.5 };
    let slot = |at: f32, len: f32| if vertical { Rect::new(across, at, tile, len) } else { Rect::new(at, across, len, tile) };
    // Tiles grow away from the screen edge (Glitter's transformOrigin), so a
    // hovered icon rises out of a bottom dock instead of spilling over it.
    let scaled = |area: Rect, s: f32, w: f32, h: f32| -> Rect {
        let (dw, dh) = (w * s, h * s);
        let cx = area.x + area.w * 0.5;
        let cy = area.y + area.h * 0.5;
        match edge {
            Edge::Bottom => Rect::new(cx - dw * 0.5, area.bottom() - (area.h - h) * 0.5 - dh, dw, dh),
            Edge::Top => Rect::new(cx - dw * 0.5, area.y + (area.h - h) * 0.5, dw, dh),
            Edge::Left => Rect::new(area.x + (area.w - w) * 0.5, cy - dh * 0.5, dw, dh),
            Edge::Right => Rect::new(area.right() - (area.w - w) * 0.5 - dw, cy - dh * 0.5, dw, dh),
        }
    };

    // The moved icon is drawn last, over the others.
    let mut places: Vec<(usize, f32, f32)> = Vec::with_capacity(count);
    for (e, len) in indices.iter().zip(&lens) {
        places.push((*e, at, *len));
        at += len + gap;
    }
    places.sort_by_key(|p| drag.lifted() == Some(p.0));
    let mark_style = dock_widget.get("mark").unwrap_or("");
    for (entry_idx, place, len) in places {
        let Some(entry) = apps.entries.get(entry_idx) else { continue };
        let rest = slot(place, len);
        let area = slot(place + drag.offset(entry_idx), tile);
        let whole = slot(place + drag.offset(entry_idx), len);
        let id = format!("app:{entry_idx}");
        let hovered = pointer.is_some_and(|(px, py)| whole.contains(px, py));
        let is_running = running.iter().any(|a| entry_matches(entry, a));
        let named = len > tile + 0.5;
        if (is_running && mark_style == "plate") || (named && hovered) {
            let out = (3.0 * scale).min(gap * 0.5);
            let plate = Rect::new(whole.x - out, whole.y - out, whole.w + out * 2.0, whole.h + out * 2.0);
            scene.push_solid(plate, plate.h.min(plate.w) * 0.3, theme.roles.on_surface.with_alpha(if hovered { 0.16 } else { 0.10 }));
        }
        let small = if named { tile * 0.8 } else { tile };
        let draw = scaled(area, tile_fx.scale(&id), small, small);
        // The plate the settings choose (solid, blurred glass or none), as
        // on the home screen and the tablet dock.
        paint_app_icon(draw, entry, icon_cache, theme, env.text, scene);
        if named {
            let px = 13.0 * scale;
            let name = widgets::fit_text(env.text, &entry.name, crate::fonts::MEDIUM, px, len - tile - 10.0 * scale);
            env.quads.clear();
            env.text.layout(&name, crate::fonts::MEDIUM, px, whole.x + tile + 2.0 * scale, whole.y + whole.h * 0.5 + px * 0.36, theme.roles.on_surface, env.quads);
            scene.push_text(env.quads, Some(whole));
            env.quads.clear();
        }
        if hovered && !named {
            scene.push_solid(draw, draw.w * 0.5, theme.roles.on_surface.with_alpha(0.08));
        }
        if is_running && !matches!(mark_style, "none" | "plate") {
            // Glitter Dock.qml: 9×4 accent dash 3px under the tile; a
            // minimised app would be a 5×5 dot, but the model has no
            // per-app minimised flag here, so open always draws the dash.
            let (dot_w, dot_h) = match mark_style {
                "dot" => (5.0 * scale, 5.0 * scale),
                "line" => (if vertical { tile } else { len } * 0.8, 3.0 * scale),
                _ => (9.0 * scale, 4.0 * scale),
            };
            let area = whole;
            // Between the tile and the bar's edge; on a thin taskbar, on it.
            let p = spec.padding;
            let room = match edge { Edge::Left => p.left, Edge::Right => p.right, _ => p.bottom };
            let off = (3.0 * scale).min(room - dot_h);
            let mark = match edge {
                Edge::Left => Rect::new(area.x - off - dot_h, area.y + (area.h - dot_w) * 0.5, dot_h, dot_w),
                Edge::Right => Rect::new(area.right() + off, area.y + (area.h - dot_w) * 0.5, dot_h, dot_w),
                _ => Rect::new(area.x + (area.w - dot_w) * 0.5, area.bottom() + off, dot_w, dot_h),
            };
            scene.push_solid(mark, dot_h * 0.5, theme.roles.primary);
        }
        hits.push(Hit { id, rect: rest, action: HitAction::App(entry_idx) });
    }

    // Start/launcher button goes LAST, after the pinned apps.
    if !has_leaf {
        return;
    }
    if count > 0 { at += start_gap - gap; }
    let start_rect = slot(at, start_w);
    let draw = scaled(start_rect, tile_fx.scale("launcher"), leaf, leaf);
    icons::start_star(scene, env.text, draw, theme.roles.primary, env.icon_weight);
    hits.push(Hit { id: "launcher".into(), rect: start_rect, action: HitAction::Launcher });
}

/// Fullscreen start menu home, laid out like Glitter's `StartMenu.qml`:
/// a centred 4×3 grid of 156×156 category cards. Every card is a 2×2 app
/// grid; the fourth slot becomes a 2×2 mini preview once the folder holds
/// more than four apps. Card background, title and preview open the folder.
fn paint_start_categories(
    rect: Rect,
    launcher: &mut Launcher,
    apps: &mut AppIndex,
    icon_cache: &mut IconCache,
    theme: &Theme,
    text: &mut TextEngine,
    quads: &mut Vec<TextQuad>,
    scene: &mut Scene,
    hits: &mut Vec<Hit>,
    scale: f32,
    animations: bool,
) {
    // Group once per frame; only non-empty categories get a card.
    let mut buckets: [Vec<usize>; 10] = Default::default();
    for (index, app) in apps.shown() {
        let slot = apps::AppCategory::ALL
            .iter()
            .position(|c| *c == apps::AppCategory::of(&app.categories))
            .unwrap_or(9);
        buckets[slot].push(index);
    }
    let groups: Vec<(usize, &apps::AppCategory, &Vec<usize>)> = apps::AppCategory::ALL
        .iter()
        .enumerate()
        .filter(|(slot, _)| !buckets[*slot].is_empty())
        .map(|(slot, category)| (slot, category, &buckets[slot]))
        .collect();

    let card_w = 156.0 * scale;
    let card_h = 156.0 * scale;
    let label_h = 36.0 * scale;
    let gap_x = 22.0 * scale;
    let gap_y = 14.0 * scale;
    // Four side by side, fewer on a screen held upright.
    let cols = (((rect.w - 32.0 * scale + gap_x) / (card_w + gap_x)) as usize).clamp(1, 4);
    let rows = ((groups.len() + cols - 1) / cols).max(1);
    let grid_w = cols as f32 * card_w + (cols as f32 - 1.0) * gap_x;
    let grid_h = rows as f32 * (card_h + label_h) + (rows as f32 - 1.0) * gap_y;
    let x0 = rect.x + ((rect.w - grid_w) * 0.5).max(16.0 * scale);
    let y0 = rect.y + ((rect.h - grid_h) * 0.5).max(16.0 * scale);
    let elapsed = launcher
        .opened_at
        .map(|t| Instant::now().saturating_duration_since(t).as_secs_f32())
        .unwrap_or(1.0);

    for (order, (slot, category, entries)) in groups.iter().enumerate() {
        let col = order % cols;
        let row = order / cols;
        let x = x0 + col as f32 * (card_w + gap_x);
        // Cards rise on a staggered spring-like ease (Glitter shows them
        // 120 + index*30 ms apart). The whole card moves, so the app icons
        // stay crisp instead of fading as separate images.
        let (rise, card_alpha) = if animations {
            let delay = 0.120 + order as f32 * 0.030;
            let t = (elapsed - delay).clamp(0.0, 0.420) / 0.420;
            let settled = theme.ease_decel.eval(t);
            ((1.0 - settled) * 40.0 * scale, settled)
        } else {
            (0.0, 1.0)
        };
        let card_start = scene.cmds.len();
        let y = y0 + row as f32 * (card_h + label_h + gap_y) + rise;
        let card = Rect::new(x, y, card_w, card_h);
        hits.push(Hit {
            id: format!("start-folder:{}", category.label()),
            rect: Rect::new(x, y, card_w, card_h + label_h),
            action: HitAction::StartFolder(*slot),
        });
        // Each category gets its own card so the 2×2 icon grids read as
        // separate tiles on the sheet: the see-through tint and glass rim of
        // the other inner cards (settings rows, widgets), not a near-opaque
        // grey slab that sat on the glass like a foreign surface.
        let card_r = (theme.panel_radius() * scale).max(18.0 * scale);
        scene.push_solid(card, card_r, theme.roles.container_low.with_alpha(START_CARD_ALPHA));
        crate::rim(scene, theme, card, leafy_render::Corners::uniform(card_r), 1.0);

        // 2×2 app grid: 58 px icons, 8 px gutter, 16 px inset (Glitter).
        let icon = 58.0 * scale;
        let inset = 16.0 * scale;
        let gap = 8.0 * scale;
        let folder = entries.len() > 4;
        let big_count = if folder { 3 } else { entries.len().min(4) };
        for slot_index in 0..4 {
            let sx = x + inset + (slot_index % 2) as f32 * (icon + gap);
            let sy = y + inset + (slot_index / 2) as f32 * (icon + gap);
            let area = Rect::new(sx, sy, icon, icon);
            if slot_index < big_count {
                let Some(&index) = entries.get(slot_index) else { continue };
                let Some(app) = apps.entries.get(index) else { continue };
                paint_app_icon(area, app, icon_cache, theme, text, scene);
                hits.push(Hit {
                    id: format!("app-start:{index}"),
                    rect: area,
                    action: HitAction::App(index),
                });
            } else if slot_index == 3 && folder {
                // Folder preview: four 27 px mini icons in a 58 px tile.
                let mini = 27.0 * scale;
                let mini_gap = 4.0 * scale;
                let mini_x = sx + (icon - (mini * 2.0 + mini_gap)) * 0.5;
                let mini_y = sy + (icon - (mini * 2.0 + mini_gap)) * 0.5;
                for m in 0..4 {
                    let Some(&index) = entries.get(3 + m) else { continue };
                    let Some(app) = apps.entries.get(index) else { continue };
                    let rect = Rect::new(
                        mini_x + (m % 2) as f32 * (mini + mini_gap),
                        mini_y + (m / 2) as f32 * (mini + mini_gap),
                        mini,
                        mini,
                    );
                    paint_app_icon(rect, app, icon_cache, theme, text, scene);
                }
                hits.push(Hit {
                    id: format!("start-folder-preview:{}", category.label()),
                    rect: area,
                    action: HitAction::StartFolder(*slot),
                });
            }
        }

        quads.clear();
        let name = fit_line(text, leafy_core::i18n::t(category.label()), 1, 14.0 * scale, card_w + 8.0 * scale);
        let tw = text.measure(&name, 1, 14.0 * scale);
        text.layout(
            &name,
            1,
            14.0 * scale,
            x + (card_w - tw) * 0.5,
            card.bottom() + 22.0 * scale,
            theme.roles.on_surface,
            quads,
        );
        scene.push_text(quads, Some(rect));
        // Cards also fade in on their own stagger, so they cascade instead
        // of sliding in at full strength.
        scene.fade_from(card_start, card_alpha);
    }
}

/// Look of the full-screen start menu content while it opens or closes, from
/// the open spring's position (0 closed … 1 open; a little overshoot is
/// allowed): `(opacity, scale, downward offset in px)`. Opacity is complete by
/// the time the sheet is about 2/3 of the way, so the content is readable
/// before it lands; the scale and offset keep following the spring.
fn start_menu_transition(position: f32, scale: f32) -> (f32, f32, f32) {
    let p = position.clamp(-0.05, 1.05);
    let t = ((p - 0.05) / 0.6).clamp(0.0, 1.0);
    let alpha = t * t * (3.0 - 2.0 * t);
    (alpha, 0.94 + 0.06 * p, (1.0 - p) * 64.0 * scale)
}

/// Between the pills of two windows.
const CTL_GAP: f32 = 8.0;

/// The pill of each of `n` windows in `rect`.
fn winctl_pills(rect: Rect, n: usize, scale: f32) -> impl Iterator<Item = Rect> {
    let gap = CTL_GAP * scale;
    let w = ((rect.w + gap) / n.max(1) as f32 - gap).max(0.0);
    (0..n).map(move |i| Rect::new(rect.x + i as f32 * (w + gap), rect.y, w, rect.h))
}

/// Width of the window-buttons segment for `n` windows (Glitter: icon 18,
/// three 14 px lights, 10 apart, 13 of padding a side).
fn winctl_width(n: usize, scale: f32) -> f32 {
    if n == 0 {
        return 0.0;
    }
    let one = (18.0 + 3.0 * 14.0 + 3.0 * 10.0 + 26.0) * scale;
    n as f32 * one + (n as f32 - 1.0) * CTL_GAP * scale
}

/// Glitter `Bar.qml` window buttons: per maximized or snapped window its
/// app icon and three lights (close, maximize/restore, minimize) that grow
/// on hover and squash when pressed, on a spring.
#[allow(clippy::too_many_arguments)]
fn paint_winctl(
    rect: Rect,
    ctl: &[(leafy_core::state::WindowId, Option<usize>, String)],
    apps: &crate::apps::AppIndex,
    icon_cache: &mut IconCache,
    theme: &Theme,
    text: &mut TextEngine,
    scene: &mut Scene,
    hits: &mut Vec<Hit>,
    fx: &crate::segfx::TileFxMap,
    scale: f32,
) {
    let cy = rect.y + rect.h * 0.5;
    let icon = 18.0 * scale;
    let light = 14.0 * scale;
    let gap = 10.0 * scale;
    let accent = theme.roles.primary;
    for ((id, app, app_id), pill) in ctl.iter().zip(winctl_pills(rect, ctl.len(), scale)) {
        let mut x = pill.x + 13.0 * scale;
        let ir = Rect::new(x, cy - icon * 0.5, icon, icon);
        match app.and_then(|i| apps.entries.get(i)) {
            Some(app) => paint_app_icon_bare(ir, app, icon_cache, theme, text, scene),
            None => match icon_cache.get(app_id) {
                Some(img) => {
                    scene.push_image(ir, ir.w * 0.24, img);
                }
                None => scene.push_solid(ir, icon * 0.5, theme.roles.on_surface_variant.with_alpha(0.5)),
            },
        }
        x += icon + gap;
        for k in 0..3u8 {
            let key = format!("ctl:{id}:{k}");
            let s = fx.scale(&key);
            let hovered = (s - 1.0).abs() > 0.01;
            let color = match k {
                0 if hovered => accent.mix(theme.roles.error, 0.6),
                2 if hovered => accent.mix(theme.roles.on_surface, 0.55),
                _ => accent,
            };
            let d = light * s;
            let r = Rect::new(x + (light - d) * 0.5, cy - d * 0.5, d, d);
            scene.push_solid(r, d * 0.5, color);
            // Glitter's MouseArea reaches 5 px past the light.
            let hit = Rect::new(x - 5.0 * scale, cy - light * 0.5 - 5.0 * scale, light + 10.0 * scale, light + 10.0 * scale);
            hits.push(Hit { id: key, rect: hit, action: HitAction::WinCtl(*id, k) });
            x += light + gap;
        }
    }
}

pub(crate) fn paint_app_icon(
    rect: Rect,
    app: &crate::apps::AppEntry,
    icon_cache: &mut IconCache,
    theme: &Theme,
    text: &mut TextEngine,
    scene: &mut Scene,
) {
    // As the desktop dock (Glitter's Dock.qml): the icon at 28/46 on a
    // round plate, so tablet and desktop icons look the same. The plate is
    // solid, see-through blurred glass, or none (the sign alone, larger).
    paint_plate(rect, theme, scene);
    if let Some(img) = icon_cache.get(&app.icon) {
        let inner = rect.w * icon_fill();
        let ir = Rect::new(rect.x + (rect.w - inner) * 0.5, rect.y + (rect.h - inner) * 0.5, inner, inner);
        scene.push_image(ir, ir.w * 0.5, img);
        return;
    }
    // No icon file: the app's glyph, as the dock draws it.
    let kind = icons::app_glyph_kind(&app.icon, &app.name);
    icons::app_glyph(scene, text, rect, kind, icon_color(theme), leafy_core::config::IconWeight::Fill);
}

/// What is under an app's icon.
pub(crate) fn paint_plate(rect: Rect, theme: &Theme, scene: &mut Scene) {
    use leafy_core::config::IconPlate;
    let radius = rect.w.min(rect.h) * 0.5;
    match icon_plate() {
        IconPlate::Solid => scene.push_solid(rect, radius, plate_color(theme)),
        IconPlate::Glass => scene.push_glass(rect, radius, plate_glass(theme)),
        IconPlate::None => {}
    }
}

/// How app icons look now (set from the config each tick, like
/// `iconfont::set_style`): the plate, the colours by their place in
/// `ICON_COLORS`, how much of the plate the icon takes.
static ICON_LOOK: std::sync::Mutex<(leafy_core::config::IconPlate, usize, usize, f32)> = std::sync::Mutex::new((leafy_core::config::IconPlate::Solid, 1, 0, leafy_core::config::ICON_FILL));

fn icon_look() -> (leafy_core::config::IconPlate, usize, usize, f32) {
    *ICON_LOOK.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn set_icon_plate(t: &leafy_core::config::ThemeConfig) {
    let at = |name: &str| leafy_core::config::ICON_COLORS.iter().position(|c| c.0 == name).unwrap_or(0);
    *ICON_LOOK.lock().unwrap_or_else(|e| e.into_inner()) = (t.icon_plate, at(&t.icon_color), at(&t.plate_color), t.icon_fill);
}

pub(crate) fn icon_plate() -> leafy_core::config::IconPlate {
    icon_look().0
}

/// Changes with anything about the plate.
pub fn icon_key() -> (u8, usize, usize, u32) {
    let (p, a, b, f) = icon_look();
    (p as u8, a, b, f.to_bits())
}

/// The icon's part of its place; without a plate it is larger.
pub(crate) fn icon_fill() -> f32 {
    let (plate, _, _, fill) = icon_look();
    if plate == leafy_core::config::IconPlate::None { (fill * 1.41).min(1.0) } else { fill }
}

/// The glass of an app icon's plate.
fn plate_glass(theme: &Theme) -> leafy_core::glass::Glass {
    // The same glass as every panel (blur, refraction, rim and all come from
    // the glass sliders), a darker tone than the dock's glass behind it, so a
    // plate reads as a pane set into it.
    let tone = match theme.mode {
        _ if plate_named() => plate_color(theme),
        leafy_core::color::Mode::Dark => theme.roles.container_lowest.mix(Color::rgb(0, 0, 0), 0.45),
        _ => theme.roles.container_highest.mix(Color::rgb(0, 0, 0), 0.12),
    };
    let mut g = crate::panel_glass(theme, tone, 0.96);
    g.tint_strength = (g.tint_strength * 1.15).min(1.0);
    g
}

fn widget_card(config: &Config, theme: &Theme) -> crate::homewidgets::Card {
    use crate::homewidgets::Card;
    use leafy_core::config::IconPlate;
    match (config.theme.widget_bg.as_str(), icon_plate()) {
        ("glass", _) => Card::Glass(theme.panel_glass(theme.roles.container, 0.96)),
        ("icons", IconPlate::Solid) => Card::Tone(plate_color(theme)),
        ("icons", IconPlate::Glass) => Card::Glass(plate_glass(theme)),
        ("icons", IconPlate::None) => Card::Bare,
        _ => Card::Solid,
    }
}

fn plate_named() -> bool {
    icon_look().2 > 0
}

pub(crate) fn plate_color(theme: &Theme) -> Color {
    crate::widgets::named_color(leafy_core::config::ICON_COLORS[icon_look().2].0, theme).unwrap_or(theme.roles.surface_variant.mix(theme.roles.primary, 0.10))
}

/// The icons' colour; one that would not be seen on the plate gives way to
/// the text's or the background's.
pub(crate) fn icon_color(theme: &Theme) -> Color {
    let (r, look) = (&theme.roles, icon_look());
    let c = crate::widgets::named_color(leafy_core::config::ICON_COLORS[look.1].0, theme).unwrap_or(r.primary);
    if look.0 == leafy_core::config::IconPlate::None {
        return c;
    }
    let bg = plate_color(theme).luminance() + 0.05;
    let seen = |c: Color| (c.luminance() + 0.05).max(bg) / (c.luminance() + 0.05).min(bg);
    if seen(c) >= 1.8 {
        c
    } else if seen(r.on_surface) > seen(r.surface) {
        r.on_surface
    } else {
        r.surface
    }
}

/// The bare icon (title-bar chips): no plate, a squircle-ish corner.
pub(crate) fn paint_app_icon_bare(
    rect: Rect,
    app: &crate::apps::AppEntry,
    icon_cache: &mut IconCache,
    theme: &Theme,
    text: &mut TextEngine,
    scene: &mut Scene,
) {
    if let Some(img) = icon_cache.get(&app.icon) {
        scene.push_image(rect, rect.w * 0.24, img);
        return;
    }
    let bg = theme.roles.container_high.mix(theme.roles.primary, 0.22);
    let fg = theme.roles.primary.mix(theme.roles.on_surface, 0.12);
    // No icon file: the letter on a disc (`app_tile` draws only the letter).
    scene.push_solid(rect, rect.w.min(rect.h) * 0.5, bg);
    icons::app_tile(scene, rect, bg, first_letter(&app.name), text, fg);
}

/// One category opened like Glitter's `cardWin`: a 640×480 glass card in the
/// middle of the screen, four columns of 66 px icons, paged in groups of 12.
#[allow(clippy::too_many_arguments)]
fn paint_start_folder(
    rect: Rect,
    launcher: &mut Launcher,
    slot: usize,
    morph: Option<(Rect, f32)>,
    apps: &mut AppIndex,
    icon_cache: &mut IconCache,
    theme: &Theme,
    text: &mut TextEngine,
    quads: &mut Vec<TextQuad>,
    scene: &mut Scene,
    hits: &mut Vec<Hit>,
    scale: f32,
) {
    let category = apps::AppCategory::ALL[slot.min(apps::AppCategory::ALL.len() - 1)];
    let card_w = (640.0 * scale).min(rect.w - 32.0 * scale);
    let card_h = (480.0 * scale).min(rect.h - 32.0 * scale);
    let card = Rect::new(
        rect.x + (rect.w - card_w) * 0.5,
        rect.y + (rect.h - card_h) * 0.5,
        card_w,
        card_h,
    );
    // Grows out of its tile (container transform); an empty `from` (opened
    // by keyboard or IPC) grows out of the middle.
    let card_r = (36.0 * scale).max(10.0);
    let (from, t) = match morph {
        Some((from, t)) if !from.is_empty() => (from, t),
        Some((_, t)) => {
            let (w, h) = (card.w * 0.85, card.h * 0.85);
            (Rect::new(card.x + (card.w - w) * 0.5, card.y + (card.h - h) * 0.5, w, h), t)
        }
        None => (card, 1.0),
    };
    let bg = crate::morph::rect(from, card, t);
    let bg_r = crate::morph::radius((theme.panel_radius() * scale).max(18.0 * scale), card_r, t);
    // The tile itself grown: the same fill as the closed category cards, so
    // opening one reads as that card expanding, not a new surface. Near the
    // tile it melts into it: a card left lying on the tile while the close
    // spring settled covered its icons, the category looked dimmed.
    let near = (t / 0.3).clamp(0.0, 1.0);
    let melt = near * near * (3.0 - 2.0 * near);
    let card_start = scene.cmds.len();
    // From the closed card's tint to a denser one that hides the grid behind.
    scene.push_solid(bg, bg_r, theme.roles.container_low.with_alpha(START_CARD_ALPHA + (0.9 - START_CARD_ALPHA) * t));
    crate::rim(scene, theme, bg, leafy_render::Corners::uniform(bg_r), 1.0);
    let content_start = scene.cmds.len();

    let back = Rect::new(card.x + 22.0 * scale, card.y + 20.0 * scale, 38.0 * scale, 38.0 * scale);
    scene.push_solid(back, back.w * 0.5, theme.roles.surface.with_alpha(0.75));
    leafy_apps::icon::draw(scene, text, quads, back, leafy_apps::icon::CARET_LEFT, 18.0 * scale, theme.roles.on_surface, "<");
    hits.push(Hit {
        id: "start-back".into(),
        rect: back,
        action: HitAction::StartBack,
    });

    quads.clear();
    text.layout(leafy_core::i18n::t(category.label()), 1, 21.0 * scale, back.right() + 14.0 * scale, card.y + 44.0 * scale, theme.roles.on_surface, quads);
    scene.push_text(quads, Some(card));

    let entries: Vec<usize> = apps
        .entries
        .iter()
        .enumerate()
        .filter(|(_, app)| apps::AppCategory::of(&app.categories) == category)
        .map(|(index, _)| index)
        .collect();
    let cols = 4usize;
    let margin = 26.0 * scale;
    let cell_w = (card.w - margin * 2.0) / cols as f32;
    let cell_h = 112.0 * scale;
    let top = card.y + 70.0 * scale;
    let rows = (((card.bottom() - margin - 18.0 * scale - top) / cell_h).floor() as usize).max(1);
    let per_page = (cols * rows).max(1);
    let pages = ((entries.len() + per_page - 1) / per_page).max(1);
    if launcher.page >= pages {
        launcher.page = pages - 1;
    }
    let page_start = launcher.page * per_page;
    for (local, &index) in entries.iter().skip(page_start).take(per_page).enumerate() {
        let Some(app) = apps.entries.get(index) else { continue };
        let col = local % cols;
        let row = local / cols;
        let cell = Rect::new(card.x + margin + col as f32 * cell_w, top + row as f32 * cell_h, cell_w, cell_h);
        let icon_sz = 66.0 * scale;
        let icon = Rect::new(cell.x + (cell.w - icon_sz) * 0.5, cell.y + 2.0 * scale, icon_sz, icon_sz);
        paint_app_icon(icon, app, icon_cache, theme, text, scene);
        quads.clear();
        let name = fit_line(text, &app.name, 0, 12.0 * scale, cell.w - 16.0 * scale);
        let tw = text.measure(&name, 0, 12.0 * scale);
        text.layout(&name, 0, 12.0 * scale, cell.x + (cell.w - tw) * 0.5, cell.y + 80.0 * scale, theme.roles.on_surface, quads);
        scene.push_text(quads, Some(card));
        hits.push(Hit {
            id: format!("app-folder:{index}"),
            rect: cell,
            action: HitAction::App(index),
        });
    }
    if entries.is_empty() {
        quads.clear();
        text.layout(leafy_core::i18n::t("No apps in this folder"), 0, 13.0 * scale, card.x + margin, top + 20.0 * scale, theme.roles.on_surface_variant, quads);
        scene.push_text(quads, Some(card));
    }
    paint_start_pager(card, launcher.page, pages, theme, scene, hits, scale);
    if t < 0.999 || t > 1.001 {
        crate::morph::apply_content(scene, content_start, from, card, t);
    }
    if melt < 0.999 {
        scene.fade_from(card_start, melt);
    }
}

fn paint_start_pager(
    rect: Rect,
    page: usize,
    pages: usize,
    theme: &Theme,
    scene: &mut Scene,
    hits: &mut Vec<Hit>,
    scale: f32,
) {
    if pages <= 1 {
        return;
    }
    let dot_gap = 6.0 * scale;
    let active_w = 22.0 * scale;
    let idle_w = 9.0 * scale;
    let total_w = active_w + (pages - 1) as f32 * (idle_w + dot_gap) - dot_gap;
    let mut x = rect.x + (rect.w - total_w) * 0.5;
    let py = rect.bottom() - 22.0 * scale;
    for p in 0..pages {
        let active = p == page;
        let w = if active { active_w } else { idle_w };
        let dot = Rect::new(x, py, w, 9.0 * scale);
        scene.push_solid(dot, 4.5 * scale, if active { theme.roles.primary } else { theme.roles.on_surface_variant.with_alpha(0.45) });
        hits.push(Hit { id: format!("start-page:{p}"), rect: Rect::new(x - 3.0, py - 6.0, w + 6.0, 21.0 * scale), action: HitAction::StartPage(p) });
        x += w + dot_gap;
    }
}

fn first_letter(name: &str) -> char {
    name.chars().find(|c| c.is_alphanumeric()).unwrap_or('?')
}

/// Single-quote a value for `sh -c`.
/// Bounded home-directory walk for the search panel. Hidden directories and
/// build/vendor trees are skipped, and the worker gives up after 24 matches.
fn walk_files(query: &str) -> Vec<(bool, String)> {
    let needle = query.to_lowercase();
    if needle.is_empty() {
        return Vec::new();
    }
    let root = std::env::var_os("HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_default();
    // Level by level: what lies close by is found first, and a huge folder
    // deep down cannot use up the time.
    let started = Instant::now();
    let mut queue = std::collections::VecDeque::from([(root, 0u8)]);
    let mut hits = Vec::new();
    while let Some((dir, depth)) = queue.pop_front() {
        if hits.len() >= 80 || started.elapsed() > Duration::from_secs(2) {
            break;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with('.') {
                continue;
            }
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            let is_dir = file_type.is_dir();
            let low = name.to_lowercase();
            if low.contains(&needle) {
                hits.push((!low.starts_with(&needle), is_dir, entry.path().display().to_string()));
            }
            if is_dir && depth < 6 && !matches!(name.as_str(), "target" | "node_modules" | "build" | "dist" | "vendor" | "__pycache__" | "site-packages") {
                queue.push_back((entry.path(), depth + 1));
            }
        }
    }
    // A name that starts so, then the shortest path; three folders, five files.
    hits.sort_by(|a, b| (a.0, a.2.len(), &a.2).cmp(&(b.0, b.2.len(), &b.2)));
    let pick = |dirs: bool, n: usize| hits.iter().filter(move |h| h.1 == dirs).take(n).map(|h| (h.1, h.2.clone())).collect::<Vec<_>>();
    [pick(true, 3), pick(false, 5)].concat()
}

/// At most `n` hits; the way out to the web stays the last of them.
fn trim_hits(hits: &mut Vec<SearchHit>, n: usize) {
    if hits.len() > n {
        let web = hits.pop().filter(|h| matches!(h, SearchHit::Web(_)));
        hits.truncate(n - web.is_some() as usize);
        hits.extend(web);
    }
}

/// DuckDuckGo URL for a plain query (percent-encoded, no form encoding).
fn web_url(query: &str) -> String {
    let mut out = String::from("https://duckduckgo.com/?q=");
    for byte in query.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// Window `app_id` belongs to desktop entry `e`: its desktop file name
/// (Wayland app ids are meant to be that, e.g. `org.pulseaudio.pavucontrol`),
/// or the name / command (`app_matches`).
fn entry_matches(e: &crate::apps::AppEntry, app_id: &str) -> bool {
    if app_id.is_empty() {
        return false;
    }
    let (id, want) = (e.id.to_ascii_lowercase(), app_id.to_ascii_lowercase());
    id == want || id.rsplit('.').next() == Some(want.as_str()) || app_matches(&e.name, &e.exec, app_id)
}

fn app_matches(name: &str, exec: &str, app_id: &str) -> bool {
    let id = app_id.to_ascii_lowercase();
    if id.is_empty() {
        return false;
    }
    let name_l = name.to_ascii_lowercase();
    let exec_l = exec.to_ascii_lowercase();
    name_l == id || exec_l.contains(&id) || id.contains(&name_l)
}

/// What `startmenu` is to draw in this mode, if it does.
fn look_of(t: &leafy_core::config::ThemeConfig) -> Option<crate::startmenu::Look> {
    use crate::startmenu::Look;
    use leafy_core::config::{DrawerStyle as D, StartStyle as S};
    match (t.tablet_mode, t.drawer_style, t.start_style) {
        (true, D::Letters, _) | (false, _, S::Letters) => Some(Look::Letters),
        (true, D::Groups, _) | (false, _, S::Groups) => Some(Look::Groups),
        (true, D::Pages, _) | (false, _, S::Pages) => Some(Look::Pages),
        _ => None,
    }
}

fn paint_launcher(
    rect: Rect,
    launcher: &mut Launcher,
    apps: &mut AppIndex,
    icon_cache: &mut IconCache,
    theme: &Theme,
    text: &mut TextEngine,
    quads: &mut Vec<TextQuad>,
    scene: &mut Scene,
    hits: &mut Vec<Hit>,
    scale: f32,
    weight: leafy_core::config::IconWeight,
    animations: bool,
) {
    let now = Instant::now();
    if launcher.folder_morph.is_some_and(|m| m.closed(now)) {
        launcher.folder_morph = None;
        launcher.folder_closing = None;
    }
    let morph = launcher.folder_morph;
    let t = morph.map_or(1.0, |m| m.progress(now));
    match launcher.folder {
        Some(slot) => {
            // The grid stays under the card while it grows (its hits do not:
            // a click beside the card goes back).
            if t < 0.999 {
                let (n, start) = (hits.len(), scene.cmds.len());
                paint_start_categories(rect, launcher, apps, icon_cache, theme, text, quads, scene, hits, scale, animations);
                hits.truncate(n);
                scene.fade_from(start, (1.0 - t).clamp(0.0, 1.0));
            }
            paint_start_folder(rect, launcher, slot, morph.map(|m| (m.from, t)), apps, icon_cache, theme, text, quads, scene, hits, scale);
        }
        None => {
            paint_start_categories(rect, launcher, apps, icon_cache, theme, text, quads, scene, hits, scale, animations);
            if let (Some(slot), Some(m)) = (launcher.folder_closing, morph) {
                let n = hits.len();
                paint_start_folder(rect, launcher, slot, Some((m.from, t)), apps, icon_cache, theme, text, quads, scene, hits, scale);
                hits.truncate(n);
            }
        }
    }
    let _ = weight;
}

fn fit_line(text: &TextEngine, value: &str, font: u8, px: f32, max_width: f32) -> String {
    if text.measure(value, font, px) <= max_width {
        return value.to_string();
    }
    let mut out = String::new();
    let mut best = "...".to_string();
    for word in value.split_whitespace() {
        let candidate = if out.is_empty() {
            word.to_string()
        } else {
            format!("{out} {word}")
        };
        if text.measure(&format!("{candidate}..."), font, px) > max_width {
            break;
        }
        out = candidate;
        best = format!("{out}...");
    }
    best
}


/// Glitter `Corner.qml`: 22×22 black screen corner, drawn on top of the
/// full-screen layer (not a mask). Hidden when `Theme.sharp`.
fn paint_corners(screen: Rect, theme: &Theme, scene: &mut Scene, scale: f32) {
    if theme.sharp {
        return;
    }
    // Glitter Corner.qml: the black screen corners, as one true ring (screen
    // rectangle minus a rounded rectangle) instead of stepped strips.
    let r = (22.0 * scale).round().max(1.0);
    // Past the screen's end: its last row of pixels is black too, not half.
    let past = Rect::new(screen.x - 4.0, screen.y - 4.0, screen.w + 8.0, screen.h + 8.0);
    scene.push_ring_corners(past, Corners::uniform(0.0), screen, Corners::uniform(r), Color::BLACK);
}

/// Apps with a notification, newest first and each once (status bar icons).
/// The inset of the elements of a floating top (or bottom) bar on `screen`
/// from its left edge: the gap maximized windows keep. 0 in tablet mode
/// (apps fill the screen) and with no floating bar.
fn window_gap(bars: &[BarView], tablet: bool, screen: Rect) -> f32 {
    if tablet {
        return 0.0;
    }
    bars.iter()
        .filter(|b| b.spec.role == Role::Bar && b.spec.floating && matches!(b.spec.edge, Edge::Top | Edge::Bottom))
        .filter(|b| {
            let r = b.resolved.rect;
            screen.is_empty() || screen.contains(r.x + r.w * 0.5, r.y + r.h * 0.5)
        })
        .find_map(|b| {
            let left = b.resolved.placements.iter().map(|p| p.rect.x).reduce(f32::min)?;
            Some((left - screen.x).clamp(0.0, 48.0))
        })
        .unwrap_or(0.0)
}

/// `work` less `gap` on every side that reaches the edge of `screen` (a
/// side a bar reserves keeps the bar's margin instead).
pub fn with_gap(work: Rect, screen: Rect, gap: f32) -> Rect {
    if gap <= 0.0 || work.is_empty() {
        return work;
    }
    let edge = |a: f32, b: f32| if (a - b).abs() < 0.5 { gap } else { 0.0 };
    let (l, t) = (edge(work.x, screen.x), edge(work.y, screen.y));
    let (r, b) = (edge(work.right(), screen.right()), edge(work.bottom(), screen.bottom()));
    Rect::new(work.x + l, work.y + t, (work.w - l - r).max(1.0), (work.h - t - b).max(1.0))
}

/// Tint of a Start category card (`container_low`, as the settings rows).
const START_CARD_ALPHA: f32 = 0.6;

/// `CLOCK_BOOTTIME`: like the monotonic clock, but it counts suspend too.
fn boottime() -> Duration {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: `ts` is a valid, writable timespec.
    let ok = unsafe { libc::clock_gettime(libc::CLOCK_BOOTTIME, &mut ts) } == 0;
    if !ok {
        return Duration::ZERO;
    }
    Duration::new(ts.tv_sec.max(0) as u64, ts.tv_nsec.clamp(0, 999_999_999) as u32)
}

fn notification_apps(list: &[Notification]) -> Vec<String> {
    let mut sorted: Vec<&Notification> = list.iter().collect();
    sorted.sort_by(|a, b| b.created.cmp(&a.created));
    let mut apps: Vec<String> = Vec::new();
    for n in sorted {
        let app = if n.app.is_empty() { n.icon.clone() } else { n.app.clone() };
        if !apps.contains(&app) {
            apps.push(app);
        }
    }
    apps
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shell() -> Shell {
        let mut config = Config::default();
        // Keep tests hermetic: no module probing of host hardware.
        config.modules.clear();
        let mut s = Shell::new(config);
        // …and no icon theme of the host: a background loader still busy with
        // real icons kept `is_animating()` true and failed the cadence tests
        // on machines with large themes.
        s.icon_cache = IconCache::with_dirs("hicolor", Vec::new());
        s
    }

    fn screen() -> Rect {
        Rect::new(0.0, 0.0, 1920.0, 1080.0)
    }

    fn tablet_shell() -> Shell {
        let mut s = shell();
        s.config.theme.tablet_mode = true;
        s.layout("DP-1", screen());
        s
    }

    /// Frame cost per state (`cargo test --profile fast -p leafy-shell
    /// frame_cost -- --ignored --nocapture`). A frame at 60 Hz has 16.6 ms
    /// for everything; the shell should take a small part of it.
    #[test]
    #[ignore]
    fn frame_cost() {
        let screen = Rect::new(0.0, 0.0, 1824.0 / 1.5, 2736.0 / 1.5);
        let states: Vec<(&str, Box<dyn Fn(&mut Shell)>)> = vec![
            ("desktop", Box::new(|_s: &mut Shell| {})),
            ("cc", Box::new(|s: &mut Shell| s.open_cc())),
            ("launcher", Box::new(|s: &mut Shell| s.open_launcher())),
            ("settings", Box::new(|s: &mut Shell| s.open_settings_panel())),
            ("music", Box::new(|s: &mut Shell| s.music.open = true)),
            ("tablet", Box::new(|s: &mut Shell| s.config.theme.tablet_mode = true)),
            ("drawer", Box::new(|s: &mut Shell| {
                s.config.theme.tablet_mode = true;
                s.open_launcher();
            })),
        ];
        for (name, setup) in states {
            let mut s = shell();
            s.layout("bench", screen);
            setup(&mut s);
            let mut scene = Scene::new();
            let mut t = Instant::now();
            // Let the opening animation finish, then measure steady frames.
            for _ in 0..90 {
                t += Duration::from_millis(16);
                s.tick(t, 0.016);
                scene.clear(screen.w, screen.h);
                s.draw(screen, &mut scene);
            }
            let n = 120;
            let mut worst = Duration::ZERO;
            let started = Instant::now();
            for _ in 0..n {
                let f = Instant::now();
                t += Duration::from_millis(16);
                s.tick(t, 0.016);
                scene.clear(screen.w, screen.h);
                s.draw(screen, &mut scene);
                worst = worst.max(f.elapsed());
            }
            let avg = started.elapsed() / n;
            println!(
                "{name:>9}: avg {:>6.2} ms  worst {:>6.2} ms  cmds {:>5}  verts {:>6}",
                avg.as_secs_f64() * 1e3,
                worst.as_secs_f64() * 1e3,
                scene.cmds.len(),
                scene.vertices.len()
            );
        }
    }

    #[test]
    fn two_screens_side_by_side_each_paint_their_own_part_of_the_desktop() {
        let mut s = shell();
        let left = Rect::new(0.0, 0.0, 1600.0, 900.0);
        let right = Rect::new(1600.0, 0.0, 1920.0, 1080.0);
        s.layout("eDP-1", left);
        s.layout("HDMI-A-1", right);
        let paint = |s: &mut Shell, monitor: &str, r: Rect| {
            let mut scene = Scene::new();
            scene.clear(r.w, r.h);
            s.draw_on(monitor, r, &mut scene);
            scene
        };
        // Bars of each screen inside that screen.
        for (m, r) in [("eDP-1", left), ("HDMI-A-1", right)] {
            let scene = paint(&mut s, m, r);
            assert!(!scene.cmds.is_empty(), "{m} paints its bars");
            for c in &scene.cmds {
                let b = c.rect();
                assert!(b.x >= r.x - 40.0 && b.right() <= r.right() + 40.0, "{m}: {b:?} outside {r:?}");
            }
        }
        // Panels open on the screen the pointer is on, and only there.
        s.pointer_move(2400.0, 500.0);
        assert!(s.is_active_monitor("HDMI-A-1") && !s.is_active_monitor("eDP-1"));
        s.open_settings_panel();
        let on_left = paint(&mut s, "eDP-1", left).cmds.len();
        let on_right = paint(&mut s, "HDMI-A-1", right);
        let settings = settings::layout_for(right, &s.config, &s.settings, s.theme.density.scale).panel;
        assert!(right.contains(settings.x + 1.0, settings.y + 1.0));
        assert!(on_right.cmds.iter().any(|c| c.rect() == settings), "settings on the pointer's screen");
        s.pointer_move(300.0, 300.0);
        assert!(s.is_active_monitor("HDMI-A-1"), "an open panel stays where it opened");
        let left_again = paint(&mut s, "eDP-1", left).cmds.len();
        assert_eq!(on_left, left_again);
        // The monitor is unplugged: its bars go.
        s.retain_outputs(&["eDP-1".to_string()]);
        assert!(s.bars.iter().all(|b| b.monitor == "eDP-1"));
        assert!(s.is_active_monitor("eDP-1"));
    }

    #[test]
    fn the_locked_screen_shows_nothing_of_the_session() {
        let paint = |windows: &[&str]| {
            let mut s = shell();
            s.layout("DP-1", screen());
            for title in windows {
                s.wm.open("app", title);
            }
            s.lock.open = true;
            let mut scene = Scene::new();
            scene.clear(screen().w, screen().h);
            s.draw(screen(), &mut scene);
            (scene.cmds.len(), scene.vertices.len())
        };
        // No title bar, bar or dock under the lock: the same picture with or
        // without windows open.
        assert_eq!(paint(&[]), paint(&["Bank — przelew", "Poczta: list od szefa"]));
    }

    #[test]
    fn an_app_moves_and_resizes_itself_from_its_own_frame_and_slides_when_flung() {
        let mut s = shell();
        s.layout("DP-1", screen());
        s.config.window_mode = leafy_core::state::WindowMode::Floating;
        s.wm.set_mode(leafy_core::state::WindowMode::Floating);
        let id = s.wm.open("app", "Okno");
        s.place_window(id, Some((640.0, 400.0)));
        let r0 = s.wm.window(id).unwrap().rect;
        // Move from its own title bar: follows the pointer, release ends it.
        let (gx, gy) = (r0.x + 100.0, r0.y + 10.0);
        s.pointer_move(gx, gy);
        s.begin_client_drag(id, None, gx, gy);
        assert!(s.captures_pointer(gx, gy), "the shell has the pointer while dragging");
        s.pointer_move(gx + 50.0, gy + 30.0);
        let r1 = s.wm.window(id).unwrap().rect;
        assert_eq!((r1.x - r0.x, r1.y - r0.y), (50.0, 30.0));
        // Slow release: no slide.
        std::thread::sleep(std::time::Duration::from_millis(120));
        s.pointer_button(gx + 50.0, gy + 30.0, false);
        assert!(!s.decor.is_gliding(id));
        // Resize from the bottom-right edge.
        let r1 = s.wm.window(id).unwrap().rect;
        s.begin_client_drag(id, Some(crate::decor::Zone::Br), r1.right(), r1.bottom());
        s.pointer_move(r1.right() + 40.0, r1.bottom() + 20.0);
        s.pointer_button(r1.right() + 40.0, r1.bottom() + 20.0, false);
        let r2 = s.wm.window(id).unwrap().rect;
        assert_eq!((r2.x, r2.y, r2.w - r1.w, r2.h - r1.h), (r1.x, r1.y, 40.0, 20.0));
        // A fling: moving fast when let go, it slides on and stops.
        s.config.window_glide = 0.6;
        s.tick(Instant::now(), 0.016);
        let (gx, gy) = (r2.x + 100.0, r2.y + 10.0);
        s.begin_client_drag(id, None, gx, gy);
        for i in 1..=6 {
            std::thread::sleep(std::time::Duration::from_millis(8));
            s.pointer_move(gx + i as f32 * 20.0, gy);
        }
        s.pointer_button(gx + 120.0, gy, false);
        assert!(s.decor.is_gliding(id), "flung");
        let let_go = s.wm.window(id).unwrap().rect.x;
        for _ in 0..120 {
            s.tick(Instant::now(), 0.016);
        }
        let end = s.wm.window(id).unwrap().rect.x;
        assert!(end > let_go + 20.0, "slid on: {let_go} → {end}");
        assert!(!s.decor.is_gliding(id), "and stopped");
    }

    #[test]
    fn tablet_mode_fills_the_screen_with_apps_and_gives_their_size_back() {
        let mut s = shell();
        s.layout("DP-1", screen());
        let id = s.wm.open("app", "Okno");
        s.place_window(id, Some((640.0, 400.0)));
        let before = s.wm.window(id).unwrap().rect;
        s.config.theme.tablet_mode = true;
        s.layout("DP-1", screen());
        let w = s.wm.window(id).unwrap();
        assert!(w.maximized, "tablet mode maximizes");
        assert_eq!(w.rect, s.work_area());
        // A window opened in tablet mode fills the screen too.
        let id2 = s.wm.open("app2", "Drugie");
        s.place_window(id2, Some((500.0, 300.0)));
        assert!(s.wm.window(id2).unwrap().maximized);
        s.config.theme.tablet_mode = false;
        s.layout("DP-1", screen());
        let w = s.wm.window(id).unwrap();
        assert!(!w.maximized);
        assert_eq!(w.rect, before, "back to its desktop size");
    }

    #[test]
    fn tablet_mode_shows_only_the_android_status_bar() {
        let s = tablet_shell();
        assert_eq!(s.bars.len(), 1, "no dock and no desktop bar: {:?}", s.bars.iter().map(|b| &b.spec.id).collect::<Vec<_>>());
        let bar = &s.bars[0];
        assert_eq!(bar.spec.role, Role::Status);
        let r = bar.drawn_rect();
        assert_eq!((r.x, r.y, r.w, r.h), (0.0, 0.0, 1920.0, 24.0), "full width, AOSP 24dp, no margin");
        let kinds: Vec<&str> = bar.resolved.placements.iter().map(|p| p.kind.as_str()).collect();
        assert_eq!(kinds, ["clock", "notifications", "volume", "network", "battery"]);
        let work = s.work_area();
        assert_eq!(work.y, 24.0, "windows start under the status bar");
        assert_eq!(work.bottom(), 1080.0 - 32.0, "and end above the handle strip");
    }

    #[test]
    fn the_status_bar_is_one_editable_bar_of_the_config() {
        let mut s = tablet_shell();
        let n = s.config.bars.iter().filter(|b| b.role == Role::Status).count();
        assert_eq!(n, 1, "added once");
        // Edited like any bar: a date next to the clock shows up.
        let i = s.config.bars.iter().position(|b| b.role == Role::Status).unwrap();
        s.config.bars[i].start.widgets.push(leafy_core::layout::WidgetSpec::new("date"));
        s.layout("DP-1", screen());
        assert!(s.bars[0].resolved.placements.iter().any(|p| p.kind == "date"));
        s.layout("DP-1", screen());
        assert_eq!(s.config.bars.iter().filter(|b| b.role == Role::Status).count(), 1, "not added again");
        // Leaving tablet mode brings the desktop bars back, without it.
        s.config.theme.tablet_mode = false;
        s.layout("DP-1", screen());
        assert!(s.bars.iter().all(|b| b.spec.role != Role::Status));
        assert!(s.bars.iter().any(|b| b.spec.role == Role::Dock), "the dock is back");
    }

    #[test]
    fn status_icons_are_android_sized_and_volume_shows_only_when_muted() {
        let mut s = tablet_shell();
        let width = |s: &Shell, kind: &str| {
            s.bars[0].resolved.placements.iter().find(|p| p.kind == kind).map(|p| p.rect.w).unwrap()
        };
        assert!((width(&s, "battery") - 24.5).abs() < 0.01, "the 26.5×13 Android 17 frame at 12sp");
        assert!((width(&s, "network") - 21.0).abs() < 0.01, "15sp icon + 6dp before the battery");
        assert_eq!(width(&s, "notifications"), 0.0, "no notifications, no icons");
        s.volume_hint = Some((0.0, Instant::now() + Duration::from_secs(5)));
        s.layout("DP-1", screen());
        assert!((width(&s, "volume") - 19.0).abs() < 0.01, "muted: one 15sp icon");
    }

    #[test]
    fn a_swipe_down_on_the_home_screen_brings_the_shade() {
        let mut s = tablet_shell();
        let mut scene = Scene::new();
        s.draw_on("DP-1", screen(), &mut scene);
        let (sx, sy) = (900.0, 420.0);
        let swipe = |s: &mut Shell, x: f32| {
            s.pointer_move(x, sy);
            s.pointer_button(x, sy, true);
            s.click(x, sy);
            for y in [440.0, 500.0, 760.0] {
                s.pointer_move(x, y);
            }
        };
        swipe(&mut s, sx);
        assert!(s.cc.open && s.cc.sheet && s.cc.pull.is_some_and(|p| p > 0.33), "{:?}", s.cc.pull);
        s.pointer_button(sx, 700.0, false);
        assert!(s.cc.open && s.cc.pull.is_none(), "stays when let go");
        s.cc.close();
        for i in 0..90 {
            s.tick(Instant::now() + Duration::from_millis(i * 16), 1.0 / 60.0);
        }
        // Apart: the right half brings the panel, the left the notifications.
        s.config.theme.split_shade = true;
        s.draw_on("DP-1", screen(), &mut scene);
        swipe(&mut s, screen().w - 60.0);
        assert!(s.cc.open && !s.cc.sheet && !s.calendar.open);
        s.pointer_button(sx, 700.0, false);
        s.open_shade(20.0);
        assert!(!s.cc.open && s.calendar.open && s.calendar.attached.is_none());
    }

    #[test]
    fn the_status_bar_pulls_down_one_sheet_with_the_tiles_and_the_notifications() {
        let mut s = tablet_shell();
        let mut scene = Scene::new();
        s.draw_on("DP-1", screen(), &mut scene);
        let tap = |s: &mut Shell, x: f32, y: f32| {
            s.pointer_move(x, y);
            s.pointer_button(x, y, true);
            assert_eq!(s.click(x, y), Some(Action::Handled));
            s.pointer_button(x, y, false);
        };
        // A tap anywhere on the bar: the one sheet, notifications under it.
        for kind in ["clock", "battery"] {
            let r = s.bars[0].resolved.placements.iter().find(|p| p.kind == kind).unwrap().rect;
            tap(&mut s, r.x + r.w * 0.5, 12.0);
            assert!(s.cc.open && s.cc.sheet, "{kind} opens the sheet");
            let sheet = s.calendar.attached.expect("notifications under the sheet");
            assert!(s.calendar.open && sheet.w > 400.0);
            s.cc.close();
            s.tick(Instant::now(), 1.0 / 60.0);
            assert!(!s.calendar.open, "and they go with it");
        }
        // Pulled: it follows the finger, and a short pull goes back up.
        let t0 = Instant::now();
        s.pointer_move(700.0, 10.0);
        s.pointer_button(700.0, 10.0, true);
        s.click(700.0, 10.0);
        s.pointer_move(702.0, 60.0);
        let short = s.cc.pull.expect("under the finger");
        assert!(s.cc.open && short > 0.0 && short < 0.33, "{short}");
        s.pointer_button(702.0, 60.0, false);
        assert!(!s.cc.open && s.cc.pull.is_none());
        for i in 0..60 {
            s.tick(t0 + Duration::from_millis(i * 16), 1.0 / 60.0);
        }
        s.pointer_move(700.0, 10.0);
        s.pointer_button(700.0, 10.0, true);
        s.click(700.0, 10.0);
        s.pointer_move(702.0, 60.0);
        s.pointer_move(705.0, 520.0);
        s.pointer_button(705.0, 520.0, false);
        assert!(s.cc.open && s.calendar.open, "a long pull stays open");
    }

    #[test]
    fn a_swipe_up_on_the_handle_puts_the_shade_away_and_nothing_else() {
        let mut s = tablet_shell();
        s.open_cc();
        let (x, y) = (s.screen.w * 0.5, s.screen.bottom() - 10.0);
        s.pointer_button(x, y, true);
        s.click(x, y);
        s.pointer_move(x, y - 200.0);
        s.pointer_button(x, y - 200.0, false);
        assert!(!s.cc.open && !s.launcher.open && !s.tablet.recents_open);
    }

    #[test]
    fn the_short_and_the_long_panel_keep_their_own_tiles_and_a_held_tile_always_follows() {
        let mut s = tablet_shell();
        s.open_cc();
        assert!(s.cc.sheet && s.cc.short);
        let (short, long) = (cc::default_short(), cc::default_items());
        assert_eq!(s.cc.items, short);
        let at = |s: &Shell, i: usize| {
            let c = cc::layout_for(s.screen, s.theme.density.scale, &s.cc, None).cells[i];
            (c.x + c.w * 0.5, c.y + c.h * 0.5)
        };
        s.cc.editing = true;
        // Whatever waits under the sheet does not take the pointer.
        s.home.folder_open = true;
        let (from, to) = (at(&s, 0), at(&s, 1));
        s.pointer_button(from.0, from.1, true);
        s.click(from.0, from.1);
        s.pointer_move(to.0, to.1);
        s.pointer_button(to.0, to.1, false);
        assert_eq!(s.cc.items[1], short[0], "moved");
        assert_eq!(s.cc.drag, cc::Drag::None);
        s.cc.set_short(false);
        assert_eq!(s.cc.items, long, "the long one is as it was");
        s.cc.set_short(true);
        assert_eq!(s.cc.items[1], short[0]);
    }

    #[test]
    fn the_system_bars_take_the_glass_of_a_full_screen_app() {
        let mut s = tablet_shell();
        let id = s.wm.open("a", "A");
        let work = s.work_area();
        s.wm.set_maximized(id, true, work);
        let t0 = Instant::now();
        for i in 0..90 {
            s.tick(t0 + Duration::from_millis(i * 16), 1.0 / 60.0);
        }
        let scr = screen();
        let mut scene = Scene::new();
        scene.clear(scr.w, scr.h);
        s.draw_on("DP-1", scr, &mut scene);
        // Nothing opaque spans the top or the bottom edge (the old surface
        // fill behind the status bar and the handle's strip): see-through,
        // like the app's own background.
        let filled = scene.cmds.iter().any(|c| match c {
            leafy_render::scene::Cmd::Solid(sc) => {
                sc.rect.w >= scr.w - 1.0 && (sc.rect.y <= 0.5 || sc.rect.bottom() >= scr.h - 0.5) && sc.rect.h < 80.0 && sc.color.a > 250
            }
            _ => false,
        });
        assert!(!filled, "no flat fill behind a system bar");
        // The window's glass instead, at the top and the bottom.
        let glass_at = |y: f32| scene.cmds.iter().any(|c| matches!(c, leafy_render::scene::Cmd::Glass(g) if g.rect.w >= scr.w - 1.0 && g.rect.y <= y && g.rect.bottom() >= y));
        assert!(glass_at(2.0) && glass_at(scr.h - 2.0), "glass under the status bar and the handle");
    }

    /// A finger (or the mouse) on the handle: press, moves, release.
    fn handle_swipe(s: &mut Shell, path: &[(f32, f32)]) {
        let (x0, y0) = path[0];
        s.pointer_move(x0, y0);
        s.pointer_button(x0, y0, true);
        assert_eq!(s.click(x0, y0), Some(Action::Handled), "the handle strip is the shell's");
        for &(x, y) in &path[1..] {
            s.pointer_move(x, y);
        }
        let (x, y) = *path.last().unwrap();
        s.pointer_button(x, y, false);
    }

    #[test]
    fn handle_gestures_go_home_and_switch_apps() {
        let mut s = tablet_shell();
        let a = s.wm.open("a", "A");
        let b = s.wm.open("b", "B");
        assert_eq!(s.wm.focused(), Some(b));
        let bottom = screen().bottom() - 14.0;
        // Along the handle to the right: back to the previous app, twice =
        // back and forth.
        handle_swipe(&mut s, &[(960.0, bottom), (1010.0, bottom - 2.0), (1060.0, bottom - 4.0)]);
        assert_eq!(s.wm.focused(), Some(a));
        handle_swipe(&mut s, &[(960.0, bottom), (1060.0, bottom)]);
        assert_eq!(s.wm.focused(), Some(b));
        // Swipe up: home, every app is gone.
        handle_swipe(&mut s, &[(960.0, bottom), (960.0, bottom - 60.0), (960.0, bottom - 150.0)]);
        assert!(s.wm.windows().iter().all(|w| w.minimized), "home hides every app");
        assert!(!s.tablet.recents_open);
        // Quick switch brings a minimized app back.
        handle_swipe(&mut s, &[(960.0, bottom), (1060.0, bottom)]);
        let focused = s.wm.focused().unwrap();
        assert!(!s.wm.window(focused).unwrap().minimized);
        // On an empty desktop a long swipe opens the drawer.
        s.go_home();
        handle_swipe(&mut s, &[(960.0, bottom), (960.0, bottom - 200.0)]);
        assert!(s.launcher.open, "the app drawer");
    }

    fn fake_apps(n: usize) -> Vec<apps::AppEntry> {
        (0..n)
            .map(|i| apps::AppEntry {
                id: format!("app{i:02}"),
                name: format!("App {i:02}"),
                exec: format!("app{i:02}"),
                icon: String::new(),
                terminal: false,
                categories: vec![],
                hidden: false,
            })
            .collect()
    }

    fn tap(s: &mut Shell, x: f32, y: f32) -> Option<Action> {
        s.pointer_move(x, y);
        s.pointer_button(x, y, true);
        let action = s.click(x, y);
        s.pointer_button(x, y, false);
        action
    }

    #[test]
    fn start_in_tablet_mode_is_the_all_apps_sheet() {
        let mut s = tablet_shell();
        s.apps = AppIndex::new(vec![]);
        s.apps.set_entries(fake_apps(30));
        s.open_launcher();
        s.launcher.open_spring.reset_to(1.0);
        let mut scene = Scene::new();
        scene.clear(screen().w, screen().h);
        s.draw(screen(), &mut scene);
        let l = s.drawer.layout.expect("painted as the drawer");
        assert_eq!(l.cols, 6);
        assert_eq!(s.drawer.order.len(), 30);
        assert!(l.sheet.y >= 24.0, "below the status bar");
        // A tap on an icon starts the app and closes the sheet.
        let c = l.cell(2, 0.0);
        assert_eq!(tap(&mut s, c.x + c.w * 0.5, c.y + 30.0), Some(Action::Handled));
        assert_eq!(s.pending_actions.last(), Some(&Action::Spawn("app02".into())));
        assert!(!s.launcher.open);
        // Typing filters the grid.
        s.pending_actions.clear();
        s.open_launcher();
        s.launcher_type('1');
        s.launcher_type('7');
        s.draw(screen(), &mut scene);
        assert_eq!(s.drawer.order.len(), 1);
        assert_eq!(s.apps.entries[s.drawer.order[0]].name, "App 17");
        // A tap on the scrim closes it.
        assert_eq!(tap(&mut s, 5.0, 10.0), Some(Action::CloseLauncher));
        assert!(!s.launcher.open);
        // On the home screen a swipe up on the wallpaper opens it.
        s.pointer_move(900.0, 700.0);
        s.pointer_button(900.0, 700.0, true);
        assert_eq!(s.click(900.0, 700.0), Some(Action::Handled));
        s.pointer_move(900.0, 600.0);
        assert!(s.launcher.open, "swipe up on the home screen");
        s.pointer_button(900.0, 600.0, false);
    }

    #[test]
    fn the_taskbar_switches_apps_without_a_start_button() {
        let mut s = tablet_shell();
        s.apps = AppIndex::new(vec![]);
        s.apps.set_entries(fake_apps(5));
        let a = s.wm.open("app01", "A");
        let b = s.wm.open("app03", "B");
        s.wm.focus(a);
        s.tablet.show_taskbar(Instant::now());
        let (items, focused) = s.taskbar_items();
        assert_eq!(items.iter().filter(|i| i.running).count(), 2, "{items:?}");
        let l = crate::taskbar::layout(s.full_screen(), 1.0, 1.0, &items);
        let k = items.iter().position(|i| s.apps.entries[i.app].exec == "app03").unwrap();
        assert_ne!(focused, Some(k));
        let r = l.icons[k];
        assert_eq!(tap(&mut s, r.x + 10.0, r.y + 10.0), Some(Action::Handled));
        assert_eq!(s.wm.focused(), Some(b), "a running app comes to the front");
        assert!(!s.tablet.taskbar_open, "and the taskbar stashes");
        // A tap outside only stashes it.
        s.tablet.show_taskbar(Instant::now());
        s.click(900.0, 300.0);
        assert!(!s.tablet.taskbar_open);
        // Five seconds without a touch stash it too.
        s.tablet.show_taskbar(Instant::now() - std::time::Duration::from_secs(6));
        s.tick(Instant::now(), 0.016);
        assert!(!s.tablet.taskbar_open);
    }

    #[test]
    fn auto_rotate_turns_the_screen_and_a_locked_tablet_offers_the_button() {
        use leafy_core::output::{Orientation, Rotation};
        let mut s = tablet_shell();
        let now = Instant::now();
        // Locked: the floating button appears, a tap turns and saves.
        s.config.output.auto_rotate = false;
        let (auto, cur) = (s.config.output.auto_rotate, s.config.output.rotation);
        assert_eq!(s.autorotate.on_orientation(Orientation::LeftUp, auto, true, cur, now), None);
        let r = crate::display::suggestion_rect(s.full_screen(), 1.0);
        assert!(r.right() <= 1920.0 && r.bottom() <= 1080.0);
        assert_eq!(tap(&mut s, r.x + r.w * 0.5, r.y + r.h * 0.5), Some(Action::Handled));
        assert_eq!(s.config.output.rotation, Rotation::R90);
        assert!(s.autorotate.suggestion.is_none());
        // Auto-rotate: the sensor sets the rotation itself.
        s.config.output.auto_rotate = true;
        let cur = s.config.output.rotation;
        assert_eq!(s.autorotate.on_orientation(Orientation::Normal, true, true, cur, now), Some(Rotation::Normal));
        // The control center has the Android tiles for it.
        assert!(crate::cc::default_items().iter().any(|i| i.kind == crate::cc::Kind::Rotate));
        assert!(crate::cc::default_items().iter().any(|i| i.kind == crate::cc::Kind::Night));
    }

    #[test]
    fn the_app_menu_sends_the_next_window_to_split_or_a_bubble() {
        let mut s = tablet_shell();
        s.apps = AppIndex::new(vec![]);
        s.apps.set_entries(fake_apps(12));
        s.open_launcher();
        s.launcher.open_spring.reset_to(1.0);
        let mut scene = Scene::new();
        scene.clear(screen().w, screen().h);
        s.draw(screen(), &mut scene);
        let l = s.drawer.layout.unwrap();
        let c = l.cell(4, 0.0);
        let (x, y) = (c.x + c.w * 0.5, c.y + 30.0);
        s.pointer_move(x, y);
        s.pointer_button(x, y, true);
        s.click(x, y);
        let later = Instant::now() + std::time::Duration::from_millis(450);
        s.drawer.tick(later, 0.016, 1.0);
        s.pointer_button(x, y, false);
        assert!(s.pending_actions.is_empty(), "the long press did not launch");
        let row = s.drawer.menu.as_ref().expect("menu").rows.iter().find(|r| r.1 == crate::drawer::MenuItem::Bubble).unwrap().0;
        assert_eq!(tap(&mut s, row.x + 20.0, row.y + 20.0), Some(Action::Spawn("app04".into())));
        assert_eq!(s.tablet.pending_place.map(|p| p.0), Some(crate::tablet::Placement::Bubble));
    }

    #[test]
    fn notification_icons_are_one_per_app_newest_first() {
        let mut list = Vec::new();
        for (i, app) in ["Steam", "Discord", "Steam"].iter().enumerate() {
            let mut n = app_notification(i as u32 + 1, app);
            n.created = Instant::now() + Duration::from_millis(i as u64 * 10);
            list.push(n);
        }
        assert_eq!(notification_apps(&list), ["Steam", "Discord"]);
    }

    #[test]
    fn lays_out_default_bars() {
        let mut s = shell();
        s.layout("DP-1", screen());
        assert_eq!(s.bars.len(), 2, "top bar + dock");
        let top = s
            .bars
            .iter()
            .find(|b| b.spec.role == leafy_core::layout::Role::Bar)
            .unwrap();
        assert!(top.resolved.widget("clock").is_some());
        assert!(top.resolved.widget("volume").is_some());
        assert!(top.resolved.widget("network").is_some());
        assert_eq!(top.drawn_rect().y, 5.0);
        let dock = s
            .bars
            .iter()
            .find(|b| b.spec.role == leafy_core::layout::Role::Dock)
            .unwrap();
        let slot = dock.resolved.widget("dock").expect("dock widget is placed");
        assert!(slot.rect.w > 10.0, "dock width {}", slot.rect.w);
    }

    #[test]
    fn draws_and_hits_launcher() {
        let mut s = shell();
        s.layout("DP-1", screen());
        let mut scene = Scene::new();
        scene.clear(screen().w, screen().h);
        s.draw(screen(), &mut scene);
        assert!(!scene.cmds.is_empty());
        let hit = s
            .hits
            .iter()
            .find(|h| h.action == HitAction::Launcher)
            .expect("launcher hit");
        let action = s.click(hit.rect.x + 1.0, hit.rect.y + 1.0);
        assert_eq!(action, Some(Action::ToggleLauncher));
        assert!(s.launcher.open);
    }

    #[test]
    fn layout_is_replaced_per_monitor() {
        let mut s = shell();
        s.layout("DP-1", screen());
        s.layout("DP-1", screen());
        assert_eq!(s.bars.len(), 2);
        s.layout("HDMI-A-1", Rect::new(0.0, 0.0, 1280.0, 720.0));
        assert_eq!(s.bars.iter().filter(|b| b.monitor == "HDMI-A-1").count(), 2);
    }

    #[test]
    fn glass_can_be_controlled_over_ipc() {
        let mut s = shell();
        let (reply, _) = s.handle(&Request::parse("glass refraction 0.8").unwrap());
        assert!(reply.ok, "{:?}", reply);
        assert_eq!(s.config.glass.refraction, 0.8);
        let (reply, _) = s.handle(&Request::parse("glass refraction 99").unwrap());
        assert!(reply.ok);
        assert_eq!(s.config.glass.refraction, leafy_core::glass::MAX_REFRACTION);
        let (reply, _) = s.handle(&Request::parse("glass nope 1").unwrap());
        assert!(!reply.ok);
    }

    #[test]
    fn theme_seed_changes_primary() {
        let mut s = shell();
        let before = s.config.theme.seed;
        let (reply, _) = s.handle(&Request::parse("theme seed #ff5500").unwrap());
        assert!(reply.ok);
        assert_ne!(s.config.theme.seed, before);
        let (reply, _) = s.handle(&Request::parse("theme seed notacolour").unwrap());
        assert!(!reply.ok);
    }

    #[test]
    fn bar_can_be_reconfigured() {
        let mut s = shell();
        let (reply, _) = s.handle(&Request::parse("bar main edge left").unwrap());
        assert!(reply.ok, "{:?}", reply);
        assert_eq!(s.config.bar("main").unwrap().edge, Edge::Left);
        let (reply, _) = s.handle(&Request::parse("bar main edge sideways").unwrap());
        assert!(!reply.ok);
        let (reply, _) = s.handle(&Request::parse("bar nope edge top").unwrap());
        assert!(!reply.ok);
    }

    #[test]
    fn the_toast_expires_but_the_notification_stays_in_the_list() {
        let mut s = shell();
        s.notify("Hello", "World");
        assert_eq!(s.notifications.len(), 1);
        assert!(s.toast.is_some());
        let future = Instant::now() + Duration::from_secs(7);
        s.tick(future, 0.016);
        assert!(s.toast.as_ref().is_some_and(|t| t.leaving.is_some()), "it goes back into the bar");
        s.tick(future + Duration::from_millis(400), 0.016);
        assert!(s.toast.is_none(), "the heads-up card is gone after 5 s");
        assert_eq!(s.notifications.len(), 1, "Glitter keeps it in the clock popup");
    }

    fn app_notification(id: u32, app: &str) -> Notification {
        Notification {
            id,
            app: app.into(),
            icon: String::new(),
            title: format!("{app} {id}"),
            body: "<b>Hi</b> &amp; bye".into(),
            actions: vec![("default".into(), "Open".into())],
            urgency: 1,
            resident: false,
            created: Instant::now(),
            ttl: Some(crate::notify::TOAST_TIME),
        }
    }

    fn drain_closed(s: &mut Shell) -> Vec<(u32, u32)> {
        s.pending_actions
            .drain(..)
            .filter_map(|a| match a {
                Action::NotificationClosed { id, reason } => Some((id, reason)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn replacing_a_notification_updates_it_in_place() {
        let mut s = shell();
        assert!(s.push_notification(app_notification(7, "Discord")));
        assert!(s.push_notification(app_notification(8, "Steam")));
        let mut again = app_notification(7, "Discord");
        again.title = "Edited".into();
        s.push_notification(again);
        assert_eq!(s.notifications.len(), 2);
        let last = s.notifications.last().unwrap();
        assert_eq!((last.id, last.title.as_str()), (7, "Edited"), "moved to the top");
        assert_eq!(last.body, "Hi & bye", "markup is stripped");
    }

    #[test]
    fn the_maximize_gap_goes_only_where_no_bar_is() {
        let screen = Rect::new(0.0, 0.0, 1000.0, 600.0);
        // Under a top bar the bar's own margin is the gap.
        assert_eq!(with_gap(Rect::new(0.0, 48.0, 1000.0, 552.0), screen, 5.0), Rect::new(5.0, 48.0, 990.0, 547.0));
        assert_eq!(with_gap(screen, screen, 5.0), Rect::new(5.0, 5.0, 990.0, 590.0));
        assert_eq!(with_gap(screen, screen, 0.0), screen);
    }

    #[test]
    fn blocked_apps_are_refused_and_told_so() {
        let mut s = shell();
        s.config.theme.notif_blocked = vec!["discord".into()];
        assert!(!s.push_notification(app_notification(3, "Discord")));
        assert!(s.notifications.is_empty() && s.toast.is_none());
        assert_eq!(drain_closed(&mut s), vec![(3, crate::notify::CLOSED_DISMISSED)]);
        assert!(s.notif_apps.iter().any(|a| a == "Discord"), "still listed for the settings page");
    }

    #[test]
    fn do_not_disturb_keeps_only_urgent_toasts() {
        let mut s = shell();
        s.config.theme.dnd = true;
        s.push_notification(app_notification(1, "Steam"));
        assert!(s.toast.is_none());
        assert_eq!(s.notifications.len(), 1, "it still lands in the list");
        let mut urgent = app_notification(2, "Phone");
        urgent.urgency = 2;
        s.push_notification(urgent);
        assert_eq!(s.toast.as_ref().map(|t| t.id), Some(2));
    }

    #[test]
    fn closing_reports_app_notifications_but_not_internal_ones() {
        let mut s = shell();
        s.notify("LeafyUI", "internal");
        s.push_notification(app_notification(5, "Steam"));
        s.clear_notifications();
        assert!(s.notifications.is_empty() && s.toast.is_none());
        assert_eq!(drain_closed(&mut s), vec![(5, crate::notify::CLOSED_DISMISSED)]);
        // Closing an id nobody knows sends nothing.
        s.close_notification(99, crate::notify::CLOSED_BY_CALL);
        assert!(drain_closed(&mut s).is_empty());
    }

    #[test]
    fn calendar_rows_swipe_away_and_clear_cascades_with_the_popup_open() {
        let mut s = shell();
        s.layout("DP-1", screen());
        for id in 1..=3 {
            s.push_notification(app_notification(id, "Steam"));
        }
        s.toast = None;
        s.open_calendar();
        tick_frames(&mut s, 60);
        paint(&mut s);
        let layout = s.calendar_layout();
        assert_eq!(layout.rows.len(), 3);
        // Swipe the middle row (id 2) sideways: it flies out, then closes.
        let r = layout.rows[1];
        let (x, y) = (r.x + 40.0, r.y + r.h * 0.5);
        s.pointer_button(x, y, true);
        let _ = s.click(x, y);
        assert!(s.notifications.iter().any(|n| n.id == 2), "a press alone does nothing");
        s.pointer_move(x + 60.0, y);
        s.pointer_move(x + 150.0, y);
        s.pointer_button(x + 150.0, y, false);
        assert!(s.is_animating());
        tick_frames(&mut s, 60);
        assert_eq!(drain_closed(&mut s), vec![(2, crate::notify::CLOSED_DISMISSED)]);
        // Clear: rows fly out one by one and the popup stays open.
        let clear = s.calendar_layout().clear.unwrap();
        let _ = s.click(clear.x + 4.0, clear.y + 4.0);
        assert!(s.calendar.open && s.notifications.len() == 2);
        tick_frames(&mut s, 120);
        assert!(s.notifications.is_empty());
        assert!(s.calendar.open, "Glitter keeps the calendar open after Clear");
        // Closing fades the card out instead of cutting it.
        s.calendar.open = false;
        tick_frames(&mut s, 2);
        assert!(s.calendar.visible() && s.is_animating());
        tick_frames(&mut s, 60);
        assert!(!s.calendar.visible() && !s.is_animating());
    }

    #[test]
    fn escape_closes_the_power_menu() {
        let mut s = shell();
        s.power.open = true;
        s.power.armed = Some(power::PowerAction::Reboot);
        let _ = s.key(0xff1b, true);
        assert!(!s.power.open && s.power.armed.is_none());
    }

    #[test]
    fn toast_gestures_follow_glitter() {
        let mut s = shell();
        s.layout("DP-1", screen());
        // Click: runs the default action and closes the card.
        s.push_notification(app_notification(1, "Discord"));
        paint(&mut s);
        let r = s.toast.as_ref().unwrap().rect;
        assert!(r.w > 300.0 && r.h >= 80.0, "{r:?}");
        let (cx, cy) = (r.x + r.w * 0.5, r.y + r.h * 0.5);
        s.pointer_button(cx, cy, true);
        s.pointer_button(cx, cy, false);
        let acts: Vec<_> = s.pending_actions.drain(..).collect();
        assert!(acts.iter().any(|a| matches!(a, Action::NotificationAction { id: 1, key } if key == "default")), "{acts:?}");
        assert!(s.notifications.is_empty() && s.toast.is_none());

        // Swipe sideways past 110 px: dismissed.
        s.push_notification(app_notification(2, "Steam"));
        paint(&mut s);
        let r = s.toast.as_ref().unwrap().rect;
        let (cx, cy) = (r.x + r.w * 0.5, r.y + r.h * 0.5);
        s.pointer_button(cx, cy, true);
        s.pointer_move(cx + 140.0, cy);
        s.pointer_button(cx + 140.0, cy, false);
        assert_eq!(drain_closed(&mut s), vec![(2, crate::notify::CLOSED_DISMISSED)]);
        assert!(s.notifications.is_empty());

        // Swipe up: only hides the card, the notification stays listed.
        s.push_notification(app_notification(3, "Firefox"));
        paint(&mut s);
        let r = s.toast.as_ref().unwrap().rect;
        let (cx, cy) = (r.x + r.w * 0.5, r.y + r.h * 0.5);
        s.pointer_button(cx, cy, true);
        s.pointer_move(cx, cy - 50.0);
        s.pointer_button(cx, cy - 50.0, false);
        assert!(s.toast.is_none());
        assert_eq!(s.notifications.len(), 1);
        assert!(drain_closed(&mut s).is_empty());
    }

    #[test]
    fn launcher_filters_and_clears() {
        let mut s = shell();
        s.apps = AppIndex::new(vec![]);
        s.launcher_type('f');
        assert_eq!(s.launcher.query, "f");
        assert!(s.launcher.open);
        s.launcher_backspace();
        assert!(s.launcher.query.is_empty());
        s.close_launcher();
        assert!(!s.launcher.open);
    }

    #[test]
    fn stats_reply_is_valid_json() {
        let mut s = shell();
        let (reply, _) = s.handle(&Request::Version);
        assert!(reply.ok);
        assert!(reply.data.get("version").is_some());
        let (reply, _) = s.handle(&Request::Stats);
        assert!(reply.ok);
        assert!(reply.data.get("module_heap").unwrap().num().is_some());
    }

    #[test]
    fn autohide_hides_away_from_edge() {
        let mut config = Config::default();
        config.modules.clear();
        config.bars[0].autohide = true;
        let mut s = Shell::new(config);
        s.layout("DP-1", screen());
        s.pointer_move(960.0, 600.0);
        assert!(s.bars[0].hidden);
        s.pointer_move(960.0, 2.0);
        assert!(!s.bars[0].hidden);
    }

    #[test]
    fn workspaces_switch_through_control() {
        let mut s = shell();
        let (reply, action) = s.handle(&Request::parse("workspace 3").unwrap());
        assert!(reply.ok);
        assert_eq!(action, Some(Action::Workspace(3)));
        assert_eq!(s.wm.active_workspace(), 3);
    }

    #[test]
    fn super_alone_toggles_the_launcher() {
        let mut s = shell();
        assert_eq!(s.key(0xffe7, true), Key::Unhandled);
        assert_eq!(s.key(0xffe7, false), Key::Run(Action::ToggleLauncher));
        assert!(s.launcher.open);
        s.key(0xffe7, true);
        assert_eq!(s.key(0xffe7, false), Key::Run(Action::CloseLauncher));
        assert!(!s.launcher.open);
        // The Windows key sends Super_L (or Super_R), not Meta_L.
        for key in [0xffeb, 0xffec] {
            s.key(key, true);
            assert_eq!(s.key(key, false), Key::Run(Action::ToggleLauncher));
            s.key(key, true);
            assert_eq!(s.key(key, false), Key::Run(Action::CloseLauncher));
        }
    }

    #[test]
    fn super_d_opens_the_grid_without_toggling_on_release() {
        let mut s = shell();
        s.key(0xffe7, true);
        assert_eq!(s.key(0x64, true), Key::Run(Action::ToggleLauncher));
        assert!(s.launcher.open);
        assert!(s.launcher.folder.is_none());
        s.key(0xffe7, false);
        assert!(s.launcher.open);
    }

    #[test]
    fn configured_super_bindings_run_before_the_built_in_ones() {
        let mut s = shell();
        s.config.keys = vec![
            leafy_core::config::KeyBind { chord: "Super+T".into(), action: "spawn:kitty --single".into() },
            leafy_core::config::KeyBind { chord: "Mod4+D".into(), action: "search".into() },
            leafy_core::config::KeyBind { chord: "Super+1..9".into(), action: "workspace".into() },
        ];
        s.key(0xffe7, true);
        assert_eq!(s.key(0x74, true), Key::Run(Action::Spawn("kitty --single".into())));
        assert_eq!(s.key(0x64, true), Key::Handled);
        assert!(s.search_panel.open && !s.launcher.open, "Super+D rebound to search");
        assert_eq!(s.key(0x33, true), Key::Run(Action::Workspace(3)));
        // Unbound: the built-in shortcut still works.
        assert_eq!(s.key(0x71, true), Key::Run(Action::CloseFocused));
        s.key(0xffe7, false);
    }

    #[test]
    fn shortcuts_take_any_modifiers_and_can_be_taken_off() {
        let mut s = shell();
        let bind = |c: &str, a: &str| leafy_core::config::KeyBind { chord: c.into(), action: a.into() };
        s.config.keys = vec![bind("Ctrl+Alt+T", "spawn:kitty"), bind("Super+Shift+N", "do:dnd on"), bind("Super+Q", "none"), bind("Print", "none"), bind("F8", "workspace:next")];
        s.set_ctrl(true, false);
        s.set_chord(true, Some(0x74));
        assert_eq!(s.key(0x74, true), Key::Run(Action::Spawn("kitty".into())));
        s.set_ctrl(false, true);
        s.set_chord(false, Some(0x6e));
        assert_ne!(s.key(0x4e, true), Key::Handled, "Shift+N is a letter");
        s.key(0xffeb, true);
        assert_eq!(s.key(0x4e, true), Key::Handled);
        assert!(s.config.theme.dnd);
        s.set_ctrl(false, false);
        s.set_chord(false, None);
        assert_eq!(s.key(0x71, true), Key::Handled, "Super+Q does nothing now");
        s.key(0xffeb, false);
        assert!(!s.launcher.open);
        assert_eq!(s.key(0xff61, true), Key::Unhandled, "Print goes to the app");
        assert_eq!(s.key(0xffc5, true), Key::Run(Action::Workspace(2)));
    }

    #[test]
    fn dock_does_not_hide_on_an_empty_desktop() {
        let mut s = shell();
        s.layout("DP-1", screen());
        s.pointer_move(960.0, 500.0);
        let dock = s.bars.iter().find(|b| b.spec.role == Role::Dock).unwrap();
        assert!(!dock.hidden);
        assert_eq!(dock.hide_offset, 0.0);
    }

    fn settle(s: &mut Shell, seconds: f32) {
        let mut now = Instant::now();
        for _ in 0..(seconds * 60.0) as usize {
            now += Duration::from_millis(16);
            s.tick(now, 0.016);
        }
    }

    #[test]
    fn a_fullscreen_window_slides_every_bar_away_and_they_come_back() {
        let mut s = shell();
        s.layout("DP-1", screen());
        let id = s.wm.open("video", "Film");
        s.place_window(id, Some((800.0, 500.0)));
        settle(&mut s, 0.5);
        assert!(s.bars.iter().all(|b| b.hide_offset == 0.0), "bars are shown with a normal window");
        assert!(!s.fullscreen_active());

        s.wm.set_fullscreen(id, true, s.full_screen());
        assert!(s.fullscreen_active());
        settle(&mut s, 1.5);
        for bar in &s.bars {
            assert!(bar.hidden, "{:?} hides", bar.spec.role);
            assert!(bar.hide_offset > 1.0, "{:?} is off screen (offset {})", bar.spec.role, bar.hide_offset);
        }
        // The rounded screen corners are part of the shell, not of the video.
        let mut with_window = Scene::new();
        with_window.clear(screen().w, screen().h);
        s.draw(screen(), &mut with_window);
        s.wm.set_fullscreen(id, false, s.full_screen());
        settle(&mut s, 1.5);
        assert!(s.bars.iter().all(|b| !b.hidden && b.hide_offset.abs() < 0.5), "bars return");
        let mut without = Scene::new();
        without.clear(screen().w, screen().h);
        s.draw(screen(), &mut without);
        assert!(
            without.vertices.len() > with_window.vertices.len(),
            "bars and corners are drawn again ({} vs {} vertices)",
            without.vertices.len(),
            with_window.vertices.len()
        );
    }

    #[test]
    fn the_dock_only_dodges_windows_that_are_actually_visible() {
        let mut s = shell();
        s.layout("DP-1", screen());
        let dock_rect = s.bars.iter().find(|b| b.spec.role == Role::Dock).unwrap().resolved.rect;
        let id = s.wm.open("a", "A");
        // A window covering the dock, on another workspace.
        s.wm.set_rect(id, Rect::new(dock_rect.x - 50.0, dock_rect.y - 50.0, dock_rect.w + 100.0, dock_rect.h + 100.0));
        s.wm.move_to_workspace(id, 2);
        settle(&mut s, 1.0);
        let dock = s.bars.iter().find(|b| b.spec.role == Role::Dock).unwrap();
        assert!(!dock.hidden, "a window on another workspace covers nothing");
        // Back on this workspace it does.
        s.wm.move_to_workspace(id, 1);
        settle(&mut s, 1.0);
        let dock = s.bars.iter().find(|b| b.spec.role == Role::Dock).unwrap();
        // (Only when the dock is set to dodge — the default config decides.)
        if dock.spec.autohide {
            assert!(dock.hidden);
        }
        // A minimized one never does.
        s.wm.set_minimized(id, true);
        settle(&mut s, 1.0);
        assert!(!s.bars.iter().find(|b| b.spec.role == Role::Dock).unwrap().hidden);
    }

    #[test]
    fn start_menu_opens_a_category_folder_and_goes_back() {
        let mut s = shell();
        s.layout("DP-1", screen());
        s.open_launcher();
        let mut scene = Scene::new();
        scene.clear(screen().w, screen().h);
        s.draw(screen(), &mut scene);
        let folder = s
            .hits
            .iter()
            .find(|h| matches!(h.action, HitAction::StartFolder(_)))
            .cloned()
            .expect("category card hit");
        s.click(folder.rect.x + folder.rect.w * 0.5, folder.rect.y + 4.0);
        assert!(s.launcher.folder.is_some());

        let mut scene = Scene::new();
        scene.clear(screen().w, screen().h);
        s.draw(screen(), &mut scene);
        let back = s
            .hits
            .iter()
            .find(|h| h.action == HitAction::StartBack)
            .cloned()
            .expect("back button hit");
        s.click(back.rect.x + 2.0, back.rect.y + 2.0);
        assert!(s.launcher.folder.is_none());
    }

    fn draw_start(s: &mut Shell) -> Scene {
        let mut scene = Scene::new();
        scene.clear(screen().w, screen().h);
        s.draw(screen(), &mut scene);
        scene
    }

    fn first_category_hit(s: &Shell) -> Rect {
        s.hits
            .iter()
            .find(|h| matches!(h.action, HitAction::StartFolder(_)))
            .map(|h| h.rect)
            .expect("category card hit")
    }

    #[test]
    fn start_menu_transition_runs_from_hidden_to_settled() {
        let (a, grow, slide) = start_menu_transition(0.0, 1.0);
        assert_eq!(a, 0.0);
        assert!((grow - 0.94).abs() < 1e-6);
        assert!((slide - 64.0).abs() < 1e-4);
        assert_eq!(start_menu_transition(1.0, 1.0), (1.0, 1.0, 0.0));
        let mut last = 0.0;
        for i in 0..=100 {
            let (a, _, _) = start_menu_transition(i as f32 / 100.0, 1.0);
            assert!(a >= last - 1e-6, "opacity never goes backwards while opening");
            last = a;
        }
        assert!(start_menu_transition(0.7, 1.0).0 > 0.99, "readable before the sheet lands");
        // The spring overshoots a little: opacity stays valid, geometry settles past rest.
        let (a, grow, slide) = start_menu_transition(1.03, 1.0);
        assert_eq!(a, 1.0);
        assert!(grow > 1.0 && slide < 0.0);
        // Distances follow the density scale.
        assert_eq!(start_menu_transition(0.0, 2.0).2, 128.0);
    }

    #[test]
    fn start_menu_content_fades_and_its_hits_follow_while_opening() {
        let mut s = shell();
        s.layout("DP-1", screen());
        s.open_launcher();
        s.launcher.opened_at = None; // card cascade already finished
        s.launcher.open_spring.reset_to(1.0);
        let settled_scene = draw_start(&mut s);
        let settled = first_category_hit(&s);
        // Text that sits inside a category card (its label).
        let opaque_text = |scene: &Scene, card: Rect| {
            scene
                .cmds
                .iter()
                .filter_map(|c| match c {
                    leafy_render::scene::Cmd::Text(t) if !t.rect.intersection(card).is_empty() => Some(t.color.a),
                    _ => None,
                })
                .max()
                .expect("the card has text")
        };
        assert_eq!(opaque_text(&settled_scene, settled), 255, "a settled menu is not dimmed");

        s.launcher.open_spring.reset_to(0.4);
        let mid_scene = draw_start(&mut s);
        let mid = first_category_hit(&s);
        assert!(opaque_text(&mid_scene, mid) < 200, "content is partly faded half way in");
        assert!(mid.w < settled.w, "content grows while opening");
        assert!(mid.y > settled.y, "content rises while opening");
        // The press target is where the card is drawn.
        let drawn = mid_scene
            .cmds
            .iter()
            .filter_map(|c| match c {
                leafy_render::scene::Cmd::Solid(sc) if (sc.rect.w - mid.w).abs() < 0.5 && (sc.rect.x - mid.x).abs() < 0.5 => Some(sc.rect),
                _ => None,
            })
            .next()
            .expect("the card is drawn where its hit rectangle is");
        assert!((drawn.y - mid.y).abs() < 0.5);
    }

    #[test]
    fn start_menu_without_animations_is_never_transformed_and_snaps() {
        let mut s = shell();
        s.config.theme.animations = false;
        s.layout("DP-1", screen());
        s.open_launcher();
        s.tick(Instant::now(), 0.016);
        assert_eq!(s.launcher.open_spring.position, 1.0, "no animation: open at once");
        let settled = {
            draw_start(&mut s);
            first_category_hit(&s)
        };
        s.launcher.open_spring.reset_to(0.4);
        draw_start(&mut s);
        assert_eq!(first_category_hit(&s), settled, "transition is skipped");
        s.close_launcher();
        s.tick(Instant::now(), 0.016);
        assert_eq!(s.launcher.open_spring.position, 0.0, "and closes at once");
    }

    #[test]
    fn a_long_frame_does_not_skip_the_start_menu_animation() {
        let mut s = shell();
        s.layout("DP-1", screen());
        s.open_launcher();
        let now = Instant::now();
        s.tick(now, 0.016);
        let before = s.launcher.open_spring.position;
        s.tick(now, 0.5); // half a second stall (cold icon cache, slow GPU)
        let after = s.launcher.open_spring.position;
        assert!(after > before, "it keeps moving");
        assert!(after < 0.6, "but resumes from where it was instead of landing: {after}");
    }

    #[test]
    fn start_menu_opens_in_about_a_third_of_a_second_and_closes_faster() {
        let mut s = shell();
        s.layout("DP-1", screen());
        s.open_launcher();
        let now = Instant::now();
        let mut t = 0.0;
        let mut reached = None;
        while t < 1.0 {
            s.tick(now, 1.0 / 120.0);
            t += 1.0 / 120.0;
            if reached.is_none() && s.launcher.open_spring.position >= 0.98 {
                reached = Some(t);
            }
        }
        let open_time = reached.expect("the sheet opens");
        assert!((0.2..0.5).contains(&open_time), "opens in {open_time} s");
        s.close_launcher();
        let mut t = 0.0;
        let mut gone = None;
        while t < 1.0 {
            s.tick(now, 1.0 / 120.0);
            t += 1.0 / 120.0;
            if gone.is_none() && s.launcher.open_spring.position <= 0.02 {
                gone = Some(t);
            }
        }
        let close_time = gone.expect("the sheet closes");
        assert!(close_time < open_time + 0.05, "closing ({close_time} s) is not slower than opening ({open_time} s)");
    }

    #[test]
    fn status_glyphs_are_evenly_spaced_and_the_pill_ends_match() {
        let mut s = shell();
        s.layout("DP-1", Rect::new(0.0, 0.0, 1600.0, 900.0));
        let scale = s.theme.density.scale;
        let bar = s.bars.iter().find(|b| b.spec.edge == Edge::Top).expect("top bar");
        let items: Vec<(&str, f32)> = bar
            .resolved
            .placements
            .iter()
            .map(|p| (p.kind.as_str(), p.rect.w))
            .collect();
        let ends = widgets::status_ends(&items, 4.0 * scale);
        // The glyph boxes as drawn: centred in the slot minus the end room.
        let mut boxes: Vec<Rect> = Vec::new();
        let mut pill = Rect::default();
        for (p, end) in bar.resolved.placements.iter().zip(ends) {
            if !widgets::is_status(&p.kind) || p.rect.w < 4.0 * scale {
                continue;
            }
            let content = widgets::status_content(p.rect, end, false, bar.spec.gap, scale);
            let size = if p.kind == "battery" { widgets::battery_icon_w(scale, false) } else { 20.0 * scale };
            boxes.push(Rect::new(
                content.x + (content.w - size) * 0.5,
                content.y + (content.h - size.min(content.h)) * 0.5,
                size,
                size,
            ));
            pill = if pill.is_empty() { p.rect } else { leafy_render::scene::union(pill, p.rect) };
        }
        assert!(boxes.len() >= 3, "volume, network and battery are on the default bar");
        let want = widgets::STATUS_GAP * scale;
        for pair in boxes.windows(2) {
            let gap = pair[1].x - pair[0].right();
            assert!((gap - want).abs() < 0.51, "glyph gap {gap} vs {want}");
        }
        let left = boxes.first().unwrap().x - pill.x;
        let right = pill.right() - boxes.last().unwrap().right();
        assert!((left - want).abs() < 0.51, "left pad {left} vs {want}");
        assert!((right - want).abs() < 0.51, "right pad {right} vs {want}");
    }

    #[test]
    fn status_spacing_follows_the_bar_gap() {
        // A different widget gap (bar editor) must not change the rhythm.
        for gap in [0.0_f32, 3.0, 8.0] {
            for scale in [1.0_f32, 1.5] {
                let kinds = ["tray", "volume", "network", "battery", "power"];
                let natural = [40.0, 34.0, 34.0, 44.0, 40.0];
                let items: Vec<(&str, f32)> = kinds.iter().copied().zip(natural.iter().map(|w| w * scale)).collect();
                let widths = widgets::space_status_pill(&items, gap, scale);
                assert_eq!(widths[0], 40.0 * scale, "other widgets keep their length");
                assert_eq!(widths[4], 40.0 * scale);
                // Lay the slots out like the bar does and measure the glyphs.
                let mut x = 0.0;
                let mut slots = Vec::new();
                for w in &widths {
                    slots.push(Rect::new(x, 0.0, *w, 30.0));
                    x += w + gap;
                }
                let ends = widgets::status_ends(&items, 4.0 * scale);
                let content: Vec<Rect> = (1..4)
                    .map(|i| widgets::status_content(slots[i], ends[i], false, gap, scale))
                    .collect();
                let size = |i: usize| if i == 2 { 30.0 * scale } else { 20.0 * scale };
                let boxes: Vec<Rect> = content
                    .iter()
                    .enumerate()
                    .map(|(i, c)| Rect::new(c.x + (c.w - size(i)) * 0.5, 0.0, size(i), size(i)))
                    .collect();
                let want = 14.0 * scale;
                for pair in boxes.windows(2) {
                    assert!((pair[1].x - pair[0].right() - want).abs() < 0.51, "gap {gap} scale {scale}");
                }
                assert!((boxes[0].x - slots[1].x - want).abs() < 0.51, "left pad, gap {gap} scale {scale}");
                assert!((slots[3].right() - boxes[2].right() - want).abs() < 0.51, "right pad, gap {gap} scale {scale}");
            }
        }
    }

    #[test]
    fn status_runs_are_split_by_other_widgets() {
        let items = [("volume", 30.0), ("separator", 9.0), ("battery", 30.0), ("clock", 80.0), ("network", 30.0), ("music", 0.0)];
        let ends = widgets::status_ends(&items, 4.0);
        assert_eq!(ends[0], widgets::PillEnds { first: true, last: false });
        assert_eq!(ends[2], widgets::PillEnds { first: false, last: true });
        assert_eq!(ends[4], widgets::PillEnds { first: true, last: true }, "a lone member is both ends");
        assert_eq!(ends[1], widgets::PillEnds::default());
        assert_eq!(ends[3], widgets::PillEnds::default());
    }

    #[test]
    fn a_playing_track_is_ambient_motion_not_a_reason_to_draw_every_vblank() {
        let mut s = shell();
        s.layout("DP-1", screen());
        paint(&mut s);
        tick_frames(&mut s, 200); // let startup springs settle
        s.media.playing = true;
        assert!(s.is_ambient(), "the visualizer and progress bar need frames…");
        assert!(!s.is_animating(), "…but not at the interactive rate");
        let mut now = Instant::now();
        let moving = s.tick(now, 1.0 / 120.0);
        assert!(!moving, "tick() reports interactive motion only");
        // A real interaction still gets the fast cadence while music plays.
        s.open_launcher();
        now += Duration::from_millis(8);
        assert!(s.tick(now, 1.0 / 120.0));
        assert!(s.is_animating());
    }

    #[test]
    fn toasts_and_the_osd_are_ambient_until_they_expire() {
        let mut s = shell();
        s.layout("DP-1", screen());
        paint(&mut s);
        tick_frames(&mut s, 200);
        assert!(!s.is_ambient());
        s.notify("Title", "Body");
        s.show_osd(OsdKind::Volume, 0.5);
        assert!(s.is_ambient());
        assert!(s.is_animating(), "the toast's entrance runs at full rate");
        if let Some(t) = s.toast.as_mut() {
            t.shown -= Duration::from_secs(1);
        }
        assert!(!s.is_animating(), "a static toast does not need every vblank");
        // Past their time both disappear and the shell goes quiet again.
        let later = Instant::now() + Duration::from_secs(60);
        s.tick(later, 1.0 / 120.0);
        s.tick(later + Duration::from_millis(400), 1.0 / 120.0);
        assert!(!s.is_ambient());
    }

    #[test]
    fn ambient_cadence_is_about_thirty_frames_per_second() {
        let fps = 1.0 / AMBIENT_INTERVAL.as_secs_f32();
        assert!((25.0..=40.0).contains(&fps), "{fps}");
    }

    #[test]
    fn escape_leaves_the_folder_before_closing_the_menu() {
        let mut s = shell();
        s.open_launcher();
        s.launcher.folder = Some(1);
        assert_eq!(s.key(0xff1b, true), Key::Handled);
        assert!(s.launcher.open);
        assert!(s.launcher.folder.is_none());
        assert_eq!(s.key(0xff1b, true), Key::Run(Action::CloseLauncher));
        assert!(!s.launcher.open);
    }

    /// The Decor frame is drawn *around* a window's client rect, title bar
    /// above it. A window that is simply handed the work area puts that title
    /// bar under the top bar, where its buttons cannot be clicked — and the
    /// frame is hidden altogether, which is what "windows without a title bar"
    /// looked like.
    #[test]
    fn a_new_window_gets_a_visible_title_bar_below_the_top_bar() {
        let mut s = shell();
        s.layout("DP-1", screen());
        let id = s.wm.open("org.example.app", "Example");
        s.place_window(id, Some((900.0, 600.0)));
        let mut scene = leafy_render::Scene::new();
        s.draw(screen(), &mut scene);
        let w = s.wm.window(id).unwrap().clone();
        let scale = s.theme.density.scale;
        let frame = s.decor.frame_of(&w, screen(), scale);
        assert!(frame.bar, "title bar is drawn for {:?}", w.rect);
        let bars_bottom = s
            .bars
            .iter()
            .filter(|b| b.spec.edge == leafy_core::layout::Edge::Top)
            .map(|b| b.drawn_rect().bottom())
            .fold(0.0, f32::max);
        assert!(
            frame.oy >= bars_bottom,
            "frame top {} must clear the top bar bottom {bars_bottom}",
            frame.oy
        );
        assert!(frame.oy + frame.oh <= s.work_area().bottom() + 0.5, "frame bottom inside the work area");
    }

    #[test]
    fn a_slow_finger_carries_a_tile_and_a_badge_acts_only_when_tapped() {
        let mut s = shell();
        s.layout("DP-1", screen());
        s.cc.open = true;
        s.cc.editing = true;
        tick_frames(&mut s, 120);
        let scale = s.theme.density.scale;
        let cells = |s: &Shell| cc::layout_for(s.screen, scale, &s.cc, None).cells;
        let (a, b) = (cells(&s)[0], cells(&s)[1]);
        let first = s.cc.items[0].kind;
        // By its corner, where the badge is, a pixel at a time.
        let (x, y) = (a.x + 3.0, a.y + 3.0);
        s.pointer_button(x, y, true);
        s.click(x, y);
        let (dx, dy) = (b.x - a.x, b.y - a.y);
        let n = dx.hypot(dy) as usize;
        for i in 0..=n {
            let t = i as f32 / n as f32;
            s.pointer_move(x + dx * t, y + dy * t);
        }
        assert!(matches!(s.cc.drag, cc::Drag::Tile { moved: true, .. }));
        s.pointer_button(x + dx, y + dy, false);
        assert!(s.cc.items.iter().any(|i| i.kind == first) && s.cc.items[0].kind != first);
        // Tapped, it goes.
        let count = s.cc.items.len();
        let c = cells(&s)[0];
        s.pointer_button(c.x + 3.0, c.y + 3.0, true);
        s.click(c.x + 3.0, c.y + 3.0);
        assert_eq!(s.cc.items.len(), count);
        s.pointer_button(c.x + 3.0, c.y + 3.0, false);
        assert_eq!(s.cc.items.len(), count - 1);
    }

    #[test]
    fn an_arranged_window_takes_the_room_its_compact_bar_leaves() {
        let mut config = Config::default();
        config.modules.clear();
        config.window_mode = WindowMode::Tiling;
        config.decor.compact = 1;
        let mut s = Shell::new(config);
        let a = s.wm.open("a", "A");
        s.layout("DP-1", screen());
        tick_frames(&mut s, 60);
        let scale = s.theme.density.scale;
        let see = |s: &Shell| {
            let w = s.wm.window(a).unwrap();
            (w.rect, s.decor.frame_of(w, screen(), scale), s.asked_size(w))
        };
        let (small, f, _) = see(&s);
        let whole = Rect::new(f.ox, f.oy, f.ow, f.oh);
        assert!(f.comp && (f.top - (s.decor.cfg.bar_c() * scale).round()).abs() < 0.01);
        // Opened: the bar grows into the window, its frame stands still, and
        // the app hears of its new size only at the end.
        s.pointer_move(f.ox + 30.0, f.oy + f.top * 0.8);
        let mut mid = false;
        for _ in 0..60 {
            tick_frames(&mut s, 1);
            let (r, f, asked) = see(&s);
            assert_eq!(Rect::new(f.ox, f.oy, f.ow, f.oh), whole);
            assert!((r.y - f.oy - f.top).abs() < 0.01);
            if r.h != asked.1 {
                mid = true;
                assert_eq!(asked, (small.w, small.h));
            }
        }
        let (r, f, asked) = see(&s);
        assert!(mid && !f.comp && r.y > small.y && asked == (r.w, r.h), "{small:?} {r:?}");
    }

    #[test]
    fn arranged_windows_go_without_title_bars_when_asked() {
        let mut config = Config::default();
        config.modules.clear();
        config.window_mode = WindowMode::Tiling;
        config.decor.tiled_bars = false;
        let mut s = Shell::new(config);
        let (a, b) = (s.wm.open("a", "A"), s.wm.open("b", "B"));
        s.layout("DP-1", screen());
        let (border, _) = s.frame_metrics();
        let scale = s.theme.density.scale;
        let f = s.decor.frame_of(s.wm.window(a).unwrap(), screen(), scale);
        assert!(!f.bar && (f.top - border).abs() < 0.01);
        assert!(s.wm.window(a).unwrap().rect.y <= s.work_area().y + s.config.window_gap + border + 1.0);
        // One let float has its bar again.
        s.wm.toggle_float(b);
        s.arrange_tiles();
        assert!(s.decor.frame_target(s.wm.window(b).unwrap(), screen(), scale).bar);
    }

    #[test]
    fn fingers_move_the_strip_or_the_workspace() {
        let mut config = Config::default();
        config.window_mode = WindowMode::Scrolling;
        let mut s = Shell::new(config);
        let ids: Vec<_> = (0..4).map(|_| s.wm.open("a", "A")).collect();
        s.layout("DP-1", screen());
        let x = |s: &Shell| s.wm.window(ids[3]).unwrap().rect.x;
        let before = x(&s);
        s.swipe_begin();
        for _ in 0..10 {
            s.swipe_move(20.0, 1.0);
        }
        s.arrange_tiles();
        assert!(x(&s) > before + 50.0 && s.wm.by_hand());
        s.swipe_end();
        s.arrange_tiles();
        assert!(!s.wm.by_hand() && s.wm.active_workspace() == 1);
        s.swipe_begin();
        for _ in 0..10 {
            s.swipe_move(0.0, -20.0);
        }
        s.swipe_end();
        assert_eq!(s.wm.active_workspace(), 2);
    }

    #[test]
    fn tiled_windows_leave_room_for_their_frames() {
        let mut config = Config::default();
        config.modules.clear();
        config.window_mode = WindowMode::Tiling;
        let mut s = Shell::new(config);
        s.layout("DP-1", screen());
        let a = s.wm.open("a", "A");
        let b = s.wm.open("b", "B");
        s.layout("DP-1", screen());
        let work = s.work_area();
        let (border, bar) = s.frame_metrics();
        for id in [a, b] {
            let r = s.wm.window(id).unwrap().rect;
            assert!(r.y - bar >= work.y - 0.01, "title bar inside the work area: {r}");
            assert!(r.x - border >= work.x - 0.01 && r.right() + border <= work.right() + 0.01, "{r}");
            assert!(r.bottom() + border <= work.bottom() + 0.01, "{r}");
        }
    }

    fn close_button_of(s: &Shell, id: leafy_core::state::WindowId) -> (f32, f32) {
        let w = s.wm.window(id).unwrap();
        let scale = s.theme.density.scale;
        let f = s.decor.frame_of(w, screen(), scale);
        let y = f.oy + f.top * 0.5;
        let mut x = f.ox;
        while x < f.ox + f.ow {
            if let Some(h) = s.decor.hit_test(&s.wm, screen(), x, y, scale) {
                if h.id == id && h.zone == crate::decor::Zone::Btn && h.btn == 0 {
                    return (x, y);
                }
            }
            x += 1.0;
        }
        panic!("no close button found in the title bar of {id}");
    }

    #[test]
    fn a_window_resizes_from_its_sides_bottom_and_corners_and_a_finger_gets_wider_edges() {
        let mut s = shell();
        s.layout("DP-1", screen());
        let id = s.wm.open("org.example.app", "Example");
        s.place_window(id, Some((700.0, 500.0)));
        let mut scene = leafy_render::Scene::new();
        s.draw(screen(), &mut scene);
        let scale = s.theme.density.scale;
        let r = s.wm.window(id).unwrap().rect;
        let f = s.decor.frame_of(s.wm.window(id).unwrap(), screen(), scale);
        let zone = |s: &Shell, x: f32, y: f32| s.decor.hit_test(&s.wm, screen(), x, y, scale).map(|h| h.zone);
        use crate::decor::Zone;
        let (right, bottom) = (f.ox + f.ow, f.oy + f.oh);
        assert_eq!(zone(&s, right - 1.0, r.y + r.h * 0.5), Some(Zone::R));
        assert_eq!(zone(&s, f.ox + 1.0, r.y + r.h * 0.5), Some(Zone::L));
        assert_eq!(zone(&s, r.x + r.w * 0.5, bottom - 1.0), Some(Zone::B));
        assert_eq!(zone(&s, right - 2.0, bottom - 2.0), Some(Zone::Br));
        assert_eq!(zone(&s, f.ox + 2.0, bottom - 2.0), Some(Zone::Bl));
        assert_eq!(zone(&s, r.x + r.w * 0.5, r.y + r.h * 0.5), None, "the client's own area");
        // Just outside the frame: a mouse misses, a finger does not.
        let outside = (r.x + r.w * 0.5, bottom + 14.0 * scale);
        assert_eq!(zone(&s, outside.0, outside.1), None);
        s.decor.coarse = true;
        assert_eq!(zone(&s, outside.0, outside.1), Some(Zone::B));
        // Dragging the bottom-right corner grows the window.
        let (x, y) = (right - 2.0, bottom - 2.0);
        s.pointer_move(x, y);
        assert_eq!(s.click(x, y), Some(Action::Handled));
        s.pointer_move(x + 60.0, y + 40.0);
        s.pointer_button(x + 60.0, y + 40.0, false);
        let after = s.wm.window(id).unwrap().rect;
        assert!((after.w - (r.w + 60.0)).abs() < 1.0 && (after.h - (r.h + 40.0)).abs() < 1.0, "{r} -> {after}");
        assert_eq!((after.x, after.y), (r.x, r.y), "the top-left corner stays put");
    }

    #[test]
    fn the_close_button_asks_the_client_instead_of_dropping_the_window() {
        let mut s = shell();
        s.layout("DP-1", screen());
        let id = s.wm.open("org.example.app", "Example");
        s.place_window(id, Some((900.0, 600.0)));
        let mut scene = leafy_render::Scene::new();
        s.draw(screen(), &mut scene);
        let (x, y) = close_button_of(&s, id);
        s.pending_actions.clear();
        s.pointer_move(x, y);
        assert_eq!(s.click(x, y), Some(Action::Handled), "the press belongs to the shell");
        s.pointer_button(x, y, false);
        assert_eq!(s.pending_actions, vec![Action::CloseWindow(id)]);
        let w = s.wm.window(id).expect("the window stays until its client is gone");
        assert!(!w.closing, "closing is the client's decision, not the shell's");
    }

    #[test]
    fn maximized_windows_follow_a_new_work_area() {
        let mut s = shell();
        s.layout("DP-1", screen());
        let id = s.wm.open("a", "A");
        s.place_window(id, Some((800.0, 500.0)));
        let work = s.work_area();
        s.wm.set_maximized(id, true, work);
        assert_eq!(s.wm.window(id).unwrap().rect, work);
        let small = Rect::new(0.0, 0.0, 1280.0, 720.0);
        s.layout("DP-1", small);
        // The new work area, less the floating bar's gap (its elements'
        // inset) at the sides and bottom.
        let gap = s.window_gap_on(s.full_screen());
        assert!(gap > 0.0, "the default top bar floats");
        assert_eq!(s.wm.window(id).unwrap().rect, with_gap(s.work_area(), s.full_screen(), gap));
        assert!(s.work_area().right() <= small.right() + 0.01);
        s.wm.set_fullscreen(id, true, s.full_screen());
        s.layout("DP-1", screen());
        assert_eq!(s.wm.window(id).unwrap().rect, screen());
    }

    #[test]
    fn a_second_monitor_does_not_move_the_windows_of_the_first() {
        let mut s = shell();
        s.layout("DP-1", screen());
        let work = s.work_area();
        let id = s.wm.open("a", "A");
        s.place_window(id, Some((800.0, 500.0)));
        let rect = s.wm.window(id).unwrap().rect;
        s.layout("HDMI-A-1", Rect::new(0.0, 0.0, 1280.0, 720.0));
        assert_eq!(s.work_area(), work, "windows stay on the primary monitor");
        assert_eq!(s.wm.window(id).unwrap().rect, rect);
    }

    fn placed_center(s: &Shell, kind: &str) -> (f32, f32) {
        let bar = s
            .bars
            .iter()
            .find(|b| b.resolved.placements.iter().any(|p| p.kind == kind && p.rect.w > 1.0))
            .unwrap_or_else(|| panic!("no `{kind}` widget placed"));
        let p = bar.resolved.placements.iter().find(|p| p.kind == kind).unwrap();
        (p.rect.x + p.rect.w * 0.5, p.rect.y + p.rect.h * 0.5)
    }

    fn queued_spawns(s: &Shell) -> Vec<String> {
        s.pending_actions
            .iter()
            .filter_map(|a| match a {
                Action::Spawn(c) => Some(c.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn scrolling_the_workspaces_widget_switches_workspace() {
        let mut s = shell();
        s.layout("DP-1", screen());
        let (x, y) = placed_center(&s, "workspaces");
        assert_eq!(s.wm.active_workspace(), 1);
        assert!(s.scroll(x, y, 1.0), "the shell must take the event");
        assert_eq!(s.wm.active_workspace(), 2, "down = next workspace");
        assert!(s.pending_actions.contains(&Action::Workspace(2)));
        s.scroll(x, y, -1.0);
        assert_eq!(s.wm.active_workspace(), 1, "up = previous workspace");
        s.scroll(x, y, -1.0);
        assert_eq!(s.wm.active_workspace(), 1, "no wrap-around below the first");
    }

    #[test]
    fn scrolling_the_volume_widget_changes_volume_and_shows_the_osd() {
        let mut s = shell();
        s.layout("DP-1", screen());
        let (x, y) = placed_center(&s, "volume");
        // Wheel up = louder. Nothing polled yet, so the base is 0 %.
        s.scroll(x, y, -3.0);
        assert!(s.osd.is_some(), "volume OSD must appear");
        let osd = s.osd.as_ref().unwrap();
        assert!((osd.value - 0.15).abs() < 0.001, "3 notches = 15 %, got {}", osd.value);
        assert_eq!(queued_spawns(&s), vec!["wpctl set-volume @DEFAULT_AUDIO_SINK@ 15%".to_string()]);
        // The icon level follows at once instead of waiting for the poll.
        assert!((s.bar_data().volume - 0.15).abs() < 0.001);
        // A quick second event replaces the queued command (one process per frame).
        s.scroll(x, y, 1.0);
        assert_eq!(queued_spawns(&s), vec!["wpctl set-volume @DEFAULT_AUDIO_SINK@ 10%".to_string()]);
    }

    #[test]
    fn scrolling_the_media_widget_skips_tracks_with_a_cooldown() {
        let mut s = shell();
        s.media = leafy_core::media::Media::parse("Nightcall\nKavinsky\n1000000\n88000000\nPlaying\n");
        s.layout("DP-1", screen());
        let (x, y) = placed_center(&s, "music");
        s.scroll(x, y, 1.0);
        assert_eq!(queued_spawns(&s), vec!["playerctl next".to_string()]);
        // A second click right away is ignored (fast spin ≠ skip the album).
        s.scroll(x, y, 1.0);
        assert_eq!(queued_spawns(&s).len(), 1);
        s.pending_actions.clear();
        s.scroll_state.media_ready = None;
        s.scroll(x, y, -1.0);
        assert_eq!(queued_spawns(&s), vec!["playerctl previous".to_string()]);
    }

    #[test]
    fn scrolling_elsewhere_on_the_bar_does_nothing_but_is_not_passed_on() {
        let mut s = shell();
        s.layout("DP-1", screen());
        let (x, y) = placed_center(&s, "clock");
        let before = s.wm.active_workspace();
        assert!(s.scroll(x, y, 1.0), "bar owns the wheel so a window below never scrolls");
        assert_eq!(s.wm.active_workspace(), before);
        assert!(s.pending_actions.is_empty());
        // Far from any UI the client gets it.
        assert!(!s.scroll(900.0, 600.0, 1.0));
    }

    #[test]
    fn an_open_overlay_swallows_the_wheel() {
        let mut s = shell();
        s.layout("DP-1", screen());
        let (x, y) = placed_center(&s, "workspaces");
        s.settings.open = true;
        assert!(s.scroll(x, y, 1.0));
        assert_eq!(s.wm.active_workspace(), 1, "a covered bar widget must not react");
    }

    #[test]
    fn presses_on_shell_ui_never_reach_the_window_below() {
        let mut s = shell();
        s.layout("DP-1", screen());
        // Empty desktop: the client may have it.
        assert_eq!(s.click(900.0, 600.0), None);
        // A gap on the bar is shell territory too.
        let top = s.bars.iter().find(|b| b.spec.role == leafy_core::layout::Role::Bar).unwrap().drawn_rect();
        let gap = (top.x + 3.0, top.y + top.h * 0.5);
        assert_eq!(s.click(gap.0, gap.1), Some(Action::Handled));
        // Every modal panel consumes presses on and *outside* itself.
        for open in [
            |s: &mut Shell| s.settings.open = true,
            |s: &mut Shell| s.calendar.open = true,
            |s: &mut Shell| s.power.open = true,
            |s: &mut Shell| s.music.open = true,
            |s: &mut Shell| s.files.open = true,
            |s: &mut Shell| s.calc.open = true,
        ] {
            let mut s = shell();
            s.layout("DP-1", screen());
            open(&mut s);
            assert!(s.captures_pointer(900.0, 600.0));
            assert!(s.click(5.0, 600.0).is_some(), "a click beside an open panel must be consumed");
        }
    }

    fn paint(s: &mut Shell) {
        let mut scene = Scene::new();
        scene.clear(screen().w, screen().h);
        s.draw(screen(), &mut scene);
    }

    fn tick_frames(s: &mut Shell, frames: usize) {
        let mut now = Instant::now();
        for _ in 0..frames {
            now += Duration::from_millis(8);
            s.tick(now, 1.0 / 120.0);
        }
    }

    #[test]
    fn hovering_a_pill_fades_the_tint_in_over_several_frames() {
        let mut s = shell();
        s.layout("DP-1", screen());
        paint(&mut s);
        let (x, y) = placed_center(&s, "clock");
        s.pointer_move(x, y);
        assert!(s.seg_hover.is_some(), "geometry must find the clock pill");
        let id = s.seg_hover.clone().unwrap();
        tick_frames(&mut s, 1);
        let first = s.seg_fx.get(&id).tint();
        assert!(first > 0.0 && first < crate::segfx::HOVER_TINT * 0.6, "tint is easing in, not snapped: {first}");
        assert!(s.is_animating());
        tick_frames(&mut s, 80);
        assert!((s.seg_fx.get(&id).tint() - crate::segfx::HOVER_TINT).abs() < 0.004);
        // Leaving fades it out again and the animation stops by itself.
        s.pointer_move(900.0, 600.0);
        assert!(s.seg_hover.is_none());
        tick_frames(&mut s, 120);
        assert!(s.seg_fx.get(&id).tint() < 0.002);
        assert!(!s.seg_fx.is_moving());
    }

    #[test]
    fn pressing_any_part_of_the_status_pill_or_the_workspace_dots_gives_feedback() {
        let mut s = shell();
        s.layout("DP-1", screen());
        paint(&mut s);
        // Hit ids of the dots (`workspace:N`) and of the 2nd/3rd status widget
        // never matched the segment id, so these pills ignored presses.
        for kind in ["workspaces", "battery", "network", "volume"] {
            let (x, y) = placed_center(&s, kind);
            s.pointer_button(x, y, true);
            assert!(s.seg_pressed.is_some(), "{kind} must start press feedback");
            s.pointer_button(x, y, false);
            assert!(s.seg_pressed.is_none());
        }
    }

    #[test]
    fn a_click_squashes_and_rebounds_over_frames() {
        let mut s = shell();
        s.layout("DP-1", screen());
        paint(&mut s);
        let (x, y) = placed_center(&s, "clock");
        s.pointer_move(x, y);
        s.pointer_button(x, y, true);
        tick_frames(&mut s, 5);
        let id = s.seg_pressed.clone().unwrap();
        let (sx, sy) = s.seg_fx.get(&id).scale();
        assert!(sx < 1.0 && sy < 1.0, "pill must be squashed while held: {sx} {sy}");
        assert!(sx > crate::segfx::SQUASH_X, "…but not snapped straight to the end state");
        s.pointer_button(x, y, false);
        tick_frames(&mut s, 200);
        let (sx, sy) = s.seg_fx.get(&id).scale();
        assert!((sx - 1.0).abs() < 0.003 && (sy - 1.0).abs() < 0.003);
    }

    #[test]
    fn the_workspace_indicator_glides_instead_of_jumping() {
        let mut s = shell();
        s.layout("DP-1", screen());
        tick_frames(&mut s, 2);
        assert!(s.ws_fx.iter().enumerate().all(|(i, st)| (st.position - if i == 0 { 1.0 } else { 0.0 }).abs() < 1e-4));
        s.wm.switch_workspace(2);
        tick_frames(&mut s, 3);
        let (old, new) = (s.ws_fx[0].position, s.ws_fx[1].position);
        assert!(old > 0.1 && old < 0.95, "old pill is shrinking: {old}");
        assert!(new > 0.05 && new < 0.9, "new pill is growing: {new}");
        // The widths of the two pills trade places, so the indicator keeps its width.
        assert!((old + new - 1.0).abs() < 0.02, "total activeness stays 1: {}", old + new);
        assert!(s.is_animating());
        tick_frames(&mut s, 200);
        assert!(s.ws_fx[0].position.abs() < 0.01 && (s.ws_fx[1].position - 1.0).abs() < 0.01);
        assert!(!s.ws_fx.iter().any(|st| st.is_moving()));
    }

    #[test]
    fn disabled_animations_switch_the_indicator_at_once() {
        let mut config = Config::default();
        config.modules.clear();
        config.theme.animations = false;
        let mut s = Shell::new(config);
        s.layout("DP-1", screen());
        tick_frames(&mut s, 2);
        s.wm.switch_workspace(3);
        tick_frames(&mut s, 1);
        assert_eq!(s.ws_fx[2].position, 1.0);
        assert_eq!(s.ws_fx[0].position, 0.0);
    }

    #[test]
    fn every_monitors_bar_keeps_its_hits() {
        let mut s = shell();
        // The compositor lays every output out in its own local space.
        let first = Rect::new(0.0, 0.0, 1920.0, 1080.0);
        let second = Rect::new(0.0, 0.0, 1280.0, 720.0);
        s.layout("DP-1", first);
        s.layout("HDMI-A-1", second);
        let mut scene = Scene::new();
        scene.clear(1920.0, 1080.0);
        s.draw_on("DP-1", first, &mut scene);
        s.draw_on("HDMI-A-1", second, &mut scene);
        // The second paint used to wipe the first screen's hit list: only the
        // last painted output was clickable.
        let launchers: Vec<Rect> = s
            .hits
            .iter()
            .filter(|h| h.action == HitAction::Launcher)
            .map(|h| h.rect)
            .collect();
        assert_eq!(launchers.len(), 2, "one launcher button per monitor: {launchers:?}");
        assert!(launchers.iter().any(|r| r.y > 1000.0), "1080p dock button");
        assert!(launchers.iter().any(|r| r.y < 700.0), "720p dock button");
        // Repainting one screen replaces its entries instead of piling up.
        s.draw_on("DP-1", first, &mut scene);
        assert_eq!(s.hits.iter().filter(|h| h.action == HitAction::Launcher).count(), 2);
        // A single-monitor session keeps no stash at all.
        let mut single = shell();
        single.layout("DP-1", first);
        single.draw_on("DP-1", first, &mut scene);
        assert!(single.hit_stash.is_empty());
    }

    #[test]
    fn the_search_waits_at_its_edge() {
        let mut s = shell();
        s.layout("DP-1", screen());
        s.screen = screen();
        let handle = s.search_place().handle(s.theme.density.scale);
        let (cx, cy) = (handle.x + handle.w * 0.5, handle.y + handle.h * 0.5);
        assert!(!s.captures_pointer(cx, cy), "hidden, it is in nobody's way");
        s.pointer_move(s.screen.x, cy);
        assert!(s.captures_pointer(cx, cy));
        tick_frames(&mut s, 60);
        paint(&mut s);
        s.click(cx, cy);
        assert!(s.search_panel.open);
        for ch in "dock".chars() {
            s.key(ch as u32, true);
        }
        assert!(s.search_panel.hits.iter().any(|h| matches!(h, SearchHit::Setting(..))));
        assert!(matches!(s.search_panel.hits.last(), Some(SearchHit::Web(_))));
        s.close_search();
        s.config.search_edge = "off".into();
        s.pointer_move(s.screen.x + 400.0, cy);
        s.pointer_move(s.screen.x, cy);
        assert!(!s.captures_pointer(cx, cy));
    }

    #[test]
    fn media_keys_work_and_show_their_card() {
        let mut s = shell();
        s.layout("DP-1", screen());
        const UP: u32 = 0x1008_ff13;
        assert_eq!(s.key(UP, true), Key::Handled);
        assert_eq!(queued_spawns(&s), vec!["wpctl set-volume @DEFAULT_AUDIO_SINK@ 5%".to_string()]);
        assert_eq!(s.osd.as_ref().map(|o| o.kind), Some(OsdKind::Volume));
        // Held: goes on after a moment, until let go.
        let later = Instant::now() + Duration::from_millis(500);
        s.tick(later, 1.0 / 120.0);
        assert_eq!(queued_spawns(&s), vec!["wpctl set-volume @DEFAULT_AUDIO_SINK@ 10%".to_string()]);
        s.key(UP, false);
        s.tick(later + Duration::from_millis(500), 1.0 / 120.0);
        assert_eq!(s.osd.as_ref().map(|o| o.value), Some(0.1));
        paint(&mut s);
        // The other card takes over the same place; its slider can be held.
        s.set_caps(true);
        s.set_caps(true);
        assert_eq!(s.osd.as_ref().map(|o| (o.kind, o.value)), Some((OsdKind::Caps, 1.0)));
        s.key(0x1008_ff12, true);
        assert!(queued_spawns(&s).contains(&"wpctl set-mute @DEFAULT_AUDIO_SINK@ 1".to_string()));
        tick_frames(&mut s, 60);
        paint(&mut s);
        let track = s.osd.as_ref().unwrap().track;
        s.click(track.x + track.w * 0.5, track.y + 5.0);
        assert_eq!(s.osd.as_ref().map(|o| o.value), Some(0.5));
        assert!(queued_spawns(&s).iter().any(|c| c.ends_with("50%")), "{:?}", queued_spawns(&s));
    }

    #[test]
    fn a_press_on_another_element_of_the_bar_swaps_the_popup_at_once() {
        for edge in [Edge::Top, Edge::Bottom, Edge::Left] {
            let mut config = Config::default();
            config.bars.retain(|b| b.role == Role::Bar);
            for b in config.bars.iter_mut() {
                b.edge = edge;
            }
            let mut s = Shell::new(config);
            s.layout("DP-1", screen());
            paint(&mut s);
            let at = |s: &Shell, what: HitAction| {
                let h = s.hits.iter().find(|h| h.action == what && s.bars.iter().any(|b| b.spec.edge == edge && b.drawn_rect().contains(h.rect.x + 1.0, h.rect.y + 1.0))).unwrap().rect;
                (h.x + h.w * 0.5, h.y + h.h * 0.5)
            };
            let (clock, status) = (at(&s, HitAction::Calendar), at(&s, HitAction::ControlCenter));
            s.click(clock.0, clock.1);
            assert!(s.calendar.open && !s.cc.open, "{edge:?} {clock:?} {:?}", s.hits.iter().rev().find(|h| h.rect.contains(clock.0, clock.1)));
            paint(&mut s);
            s.click(status.0, status.1);
            assert!(!s.calendar.open && s.cc.open, "one press swaps them ({edge:?})");
            paint(&mut s);
            s.click(status.0, status.1);
            assert!(!s.cc.open, "its own element closes it");
            // It hangs off the element that was pressed, clear of its bar.
            s.click(clock.0, clock.1);
            paint(&mut s);
            let card = s.calendar_layout().panel;
            assert!(s.bars.iter().filter(|b| b.spec.edge == edge).all(|b| !b.resolved.rect.intersects(&card)), "{edge:?}");
        }
    }

    #[test]
    fn corners_the_clipboard_and_icon_menus_do_what_they_say() {
        let mut s = Shell::new(Config::default());
        s.layout("eDP-1", Rect::new(0.0, 0.0, 1600.0, 900.0));
        s.screen = Rect::new(0.0, 0.0, 1600.0, 900.0);
        s.config.hot_corners = ["search", "none", "none", "cmd"].map(String::from);
        s.config.hot_command = "true".into();
        s.hot_corner(1599.5, 899.5);
        s.hot_corner(1599.0, 899.0);
        assert_eq!(s.pending_actions, vec![Action::Spawn("true".into())], "once per visit");
        s.hot_corner(1599.0, 0.0);
        assert!(!s.search_panel.open, "nothing set there");
        s.hot_corner(0.0, 0.0);
        assert!(s.search_panel.open);
        s.close_search();

        for c in ["a", "b", " ", "a"] {
            s.clip_copied(c.into());
        }
        assert_eq!(s.clips, ["a", "b"]);
        s.toggle_clips();
        assert!(s.clip_panel.open && s.overlay_open());
        s.key(0xff54, true);
        s.pending_actions.clear();
        let Key::Run(Action::Spawn(copy)) = s.key(0xff0d, true) else { panic!("nothing copied") };
        assert!(copy.contains("wl-copy") && !s.clip_panel.open);
        // It is pasted once the clipboard has it.
        let text = s.clip_panel.paste.clone().unwrap().0;
        s.clip_copied(text);
        assert_eq!(s.pending_actions, vec![Action::Paste]);
        s.toggle_emoji();
        s.clip_panel.query = "pizza".into();
        s.clip_panel.emoji.find("pizza");
        assert_eq!(s.key(0xff0d, true), Key::Run(Action::Insert("🍕".into())));
        s.toggle_clips();
        s.clip_panel_act(crate::clipboard::Hit::Clear);
        assert!(s.clips.is_empty());
        s.toggle_clips();
        // Ctrl+Escape opens the task manager.
        s.pending_actions.clear();
        s.ctrl_down = true;
        s.key(0xff1b, true);
        s.ctrl_down = false;
        assert!(matches!(&s.pending_actions[..], [Action::Spawn(c)] if c.contains("monitor")), "{:?}", s.pending_actions);
    }
}
