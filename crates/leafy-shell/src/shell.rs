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
use leafy_core::state::{Arrange, WindowMode, Wm};
use leafy_core::theme::{Density, Theme};
use leafy_render::{Corners, Scene, TextEngine, TextQuad};
use std::time::{Duration, Instant};

/// What the compositor should do after a click or an IPC request. The shell
/// never executes anything itself; keeping side effects in the backend makes
/// the shell testable.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Spawn(String),
    Quit,
    Reload,
    Workspace(u8),
    ToggleLauncher,
    CloseLauncher,
    PowerMenu,
    /// Send xdg_toplevel.close to the focused client (Super+Q).
    CloseFocused,
    /// Pointer press consumed by a shell surface (window Decor bar). The
    /// compositor must not forward this press to the client underneath.
    Handled,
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
}

#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    pub id: String,
    pub rect: Rect,
    pub action: HitAction,
}

#[derive(Clone, Debug)]
pub struct Notification {
    pub title: String,
    pub body: String,
    pub created: Instant,
    pub ttl: Duration,
}

#[derive(Clone, Debug)]
pub struct Osd {
    pub label: String,
    pub value: f32,
    pub until: Instant,
}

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
    battery: Option<f32>,
    charging: bool,
    online: bool,
    volume: f32,
    media: Option<String>,
    progress: f32,
    playing: bool,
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

pub struct Shell {
    pub config: Config,
    pub theme: Theme,
    /// Seed extracted from the wallpaper when `theme.dynamic` is on.
    dynamic_seed: Option<Color>,
    pub text: TextEngine,
    pub quads: Vec<TextQuad>,
    pub modules: Registry,
    pub apps: AppIndex,
    pub wm: Wm,
    pub bars: Vec<BarView>,
    pub hits: Vec<Hit>,
    pub launcher: Launcher,
    pub settings: settings::SettingsPanel,
    pub music: music::MusicPanel,
    pub cc: cc::ControlCenter,
    pub bared: bared::BarEditor,
    pub calendar: CalendarPanel,
    pub search_panel: search::SearchPanel,
    /// Background file search: debounced, off the render thread.
    file_rx: Option<std::sync::mpsc::Receiver<FileSearchDone>>,
    file_due: Option<Instant>,
    file_generation: u64,
    file_busy: bool,
    pub power: power::PowerPanel,
    pub files: leafy_apps::FilesPanel,
    pub notes: leafy_apps::NotesPanel,
    pub tasks: leafy_apps::TasksPanel,
    pub gallery: leafy_apps::GalleryPanel,
    pub calc: leafy_apps::CalcPanel,
    pub game: leafy_apps::GamePanel,
    pub lock: crate::lock::LockPanel,
    pub alt_tab: crate::alttab::AltTab,
    /// Glitter103 Decor (window frames/title bars). Owns its press/drag
    /// state; `Shell` forwards pointer edges to it in `click`/
    /// `pointer_move`/`pointer_button` and paints it in `draw_on`.
    pub decor: crate::decor::Decor,
    /// Glitter103 Tablet gestures/recents (active only when theme.tablet_mode).
    pub tablet: crate::tablet::Tablet,
    alt_down: bool,
    /// Super held down; released without another key toggles the launcher.
    meta_down: bool,
    /// A Super shortcut fired after the Super press; suppress the launcher.
    meta_chord: bool,
    /// Control held down; Files uses it for clipboard shortcuts.
    ctrl_down: bool,
    alttab_last_release: Option<Instant>,
    /// Latest MPRIS state, refreshed by the compositor.
    pub media: leafy_core::media::Media,
    pub notifications: Vec<Notification>,
    pub osd: Option<Osd>,
    /// Actions produced by pointer release (drag-scrub seek); drained by tick callers.
    pub pending_actions: Vec<Action>,
    /// Cached local time, refreshed at most once per second.
    pub dt: DateTime,
    pub fonts: fonts::Loaded,
    pub pointer: Option<(f32, f32)>,
    /// Last output rect passed to `draw`, used by overlay hit testing.
    pub screen: Rect,
    /// Resolved solar-clock light/dark decision for `mode = auto`.
    pub auto_light: bool,
    /// Glitter `Seg` feedback state: which widget id is under the pointer and
    /// whether the button is down. `press` springs 0→1 (Qt 6/0.3) for the
    /// scale 1-0.045/1-0.08 squash; tint is instant (hover 0.07 / press 0.18).
    pub seg_hover: Option<String>,
    pub seg_pressed: Option<String>,
    /// Decoded PNG icons by theme name/path, bounded and cleared with apps.
    pub icon_cache: IconCache,
    started: Instant,
    /// Eased battery level for the animated fill (`None` before the first poll).
    battery_shown: Option<f32>,
    last_clock_tick: Instant,
    subscribed: Vec<&'static str>,
}

/// Material You seed from the current wallpaper photo. `None` when dynamic
/// colour is off or there is no image — the caller then uses the configured
/// seed and nothing about the theme changes.
fn wallpaper_seed(config: &Config) -> Option<Color> {
    if !config.theme.dynamic {
        return None;
    }
    let path = leafy_core::wallpaper::resolve_image(&config.wallpaper_image)?;
    let img = leafy_render::png::load_image(&path)?;
    let total = (img.width as usize * img.height as usize).max(1);
    let step = (total / 4096).max(1);
    let mut px = Vec::with_capacity(4096);
    let mut i = 0;
    while i < total {
        let o = i * 4;
        px.push([img.rgba[o], img.rgba[o + 1], img.rgba[o + 2]]);
        i += step;
    }
    Some(Theme::seed_from_pixels(&px, 1))
}

/// Resolve the theme for the current light/dark decision. `auto_light` is the
/// solar-clock answer used only when the config says `mode = auto`.
fn theme_for_mode(config: &Config, auto_light: bool, dynamic_seed: Option<Color>) -> Theme {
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
    let seed = dynamic_seed.unwrap_or(config.theme.seed);
    let mut theme = Theme::from_seed(seed, mode, config.theme.variant());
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

impl Shell {
    pub fn new(config: Config) -> Self {
        let mut config = config;
        config.apply_widget_props();
        // Corner smoothing is continuous: 0 = rounded rectangle, 1 = squircle.
        config.glass.squircle = 2.0 + config.theme.smoothing.clamp(0.0, 1.0) * 3.0;
        let dt = DateTime::now();
        let auto_light = (7..19).contains(&dt.hour);
        let dynamic_seed = wallpaper_seed(&config);
        let theme = theme_for_mode(&config, auto_light, dynamic_seed);
        let mut text = TextEngine::new(1024);
        let fonts = fonts::load_defaults(&mut text);
        crate::iconfont::load(&mut text);
        let mut modules = Registry::new(16 * 1024 * 1024);
        for module in &config.modules {
            if module.enabled {
                sources::register(&mut modules, module, &module.kind);
            }
        }
        let mut wm = Wm::new(3);
        wm.animations = config.theme.animations;
        let decor_cfg = config.decor.clone();
        Self {
            config,
            theme,
            dynamic_seed,
            text,
            quads: Vec::new(),
            modules,
            apps: AppIndex::new(apps::default_dirs()),
            wm,
            bars: Vec::new(),
            hits: Vec::new(),
            launcher: Launcher::default(),
            settings: settings::SettingsPanel::default(),
            music: music::MusicPanel::default(),
            media: leafy_core::media::Media::default(),
            notifications: Vec::new(),
            osd: None,
            pending_actions: Vec::new(),
            dt,
            fonts,
            pointer: None,
            screen: Rect::new(0.0, 0.0, 1920.0, 1080.0),
            auto_light,
            seg_hover: None,
            seg_pressed: None,
            icon_cache: IconCache::default(),
            cc: cc::ControlCenter::load(),
            bared: bared::BarEditor::default(),
            calendar: CalendarPanel::default(),
            search_panel: search::SearchPanel::default(),
            file_rx: None,
            file_due: None,
            file_generation: 0,
            file_busy: false,
            power: power::PowerPanel::default(),
            files: leafy_apps::FilesPanel::default(),
            notes: leafy_apps::NotesPanel::default(),
            tasks: leafy_apps::TasksPanel::default(),
            gallery: leafy_apps::GalleryPanel::default(),
            calc: leafy_apps::CalcPanel::default(),
            game: leafy_apps::GamePanel::default(),
            lock: crate::lock::LockPanel::default(),
            alt_tab: crate::alttab::AltTab::default(),
            decor: crate::decor::Decor::new(decor_cfg),
            tablet: crate::tablet::Tablet::default(),
            meta_down: false,
            ctrl_down: false,
            meta_chord: false,
            alt_down: false,
            alttab_last_release: None,
            started: Instant::now(),
            battery_shown: None,
            last_clock_tick: Instant::now() - Duration::from_secs(2),
            subscribed: Vec::new(),
        }
    }

    pub fn reload(&mut self) {
        self.config.apply_widget_props();
        self.theme = theme_for_mode(&self.config, self.auto_light, self.dynamic_seed);
        self.decor.sync_cfg(self.config.decor.clone());
        self.theme.frame_shadow = self.config.decor.frame_shadow;
        // Re-register with fresh intervals/enabled flags. Live instances are
        // preserved by the registry, so widgets do not flicker.
        for module in &self.config.modules {
            if module.enabled {
                sources::register(&mut self.modules, module, &module.kind);
            }
        }
        // Layout is rebuilt for every monitor on the next frame.
        self.bars.clear();
    }

    pub fn set_theme_seed(&mut self, seed: Color) {
        self.config.theme.seed = seed;
        self.config.theme.dynamic = false;
        self.theme = theme_for_mode(&self.config, self.auto_light, self.dynamic_seed);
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
        let volume = self
            .modules
            .snapshot(sources::AUDIO)
            .and_then(|s| s.get("volume"))
            .and_then(|v| v.parse::<f32>().ok())
            .map(|v| v / 100.0)
            .unwrap_or(0.0);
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
            battery: self.battery_shown.or(battery),
            charging,
            online,
            volume,
            media: if self.media.is_empty() {
                None
            } else {
                Some(self.media.summary())
            },
            progress: self.media.progress,
            playing: self.media.playing,
        }
    }

    fn measure_widgets(&mut self, spec: &BarSpec, data: &BarData) -> Vec<(String, f32)> {
        let scale = self.theme.density.scale;
        let icon_weight = self.config.theme.icon_weight;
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
            battery: data.battery,
            charging: data.charging,
            online: data.online,
            volume: data.volume,
            media: data.media.as_deref(),
            media_progress: data.progress,
            media_playing: data.playing,
            time: self.started.elapsed().as_secs_f32(),
            notifications: self.notifications.len(),
            icon_weight,
        };
        let dock_width = if let Some(dock_widget) = spec.widgets().find(|w| w.kind == "dock") {
            // Only pinned apps (+ running ones) — never the whole index.
            // Width = tiles + start (at the END) + gaps; the bar's own
            // padding (8px on every side) is added by layout, so the dock
            // is equally padded left/right/top/bottom.
            let tile = 46.0 * scale;
            let gap = 8.0 * scale;
            let running: Vec<String> = self.wm.windows().iter().map(|w| w.app_id.clone()).collect();
            let indices = dock_entry_indices(&self.apps, &running, dock_widget);
            let count = indices.len() as f32;
            let apps_w = count * tile + (count - 1.0).max(0.0) * gap;
            // Alone, the leaf gets a tile-sized slot so the dock is a square.
            let start = if count > 0.0 { 36.0 * scale + 10.0 * scale } else { tile };
            apps_w + start
        } else {
            0.0
        };
        spec.widgets()
            .map(|w| {
                let width = if w.kind == "dock" {
                    dock_width
                } else {
                    widgets::width(&w.kind, w, &mut env)
                };
                (w.id.clone(), width)
            })
            .collect()
    }

    /// Recompute bar geometry for one output.
    pub fn layout(&mut self, monitor: &str, screen: Rect) {
        self.bars.retain(|b| b.monitor != monitor);
        let scale = self.theme.density.scale;
        let specs: Vec<BarSpec> = self
            .config
            .bars_for(monitor)
            .map(|s| scaled_spec(s, scale))
            .collect();
        let data = self.bar_data();
        for spec in specs {
            if spec.widgets().any(|w| w.kind == "dock") {
                self.apps.ensure_scanned();
            }
            let widths = self.measure_widgets(&spec, &data);
            let resolved = layout::resolve(&spec, screen, |w| {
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
            self.bars.push(BarView {
                monitor: monitor.to_string(),
                spec,
                resolved,
                hidden: false,
                hide: SpringState::at(0.0),
                hide_offset: 0.0,
                hover: false,
                left_at: None,
            });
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
            layout::work_area(screen, &refs)
        };
        self.wm.set_mode(self.config.window_mode);
        self.wm.arrange(work, Arrange::default());
    }

    /// Advance all springs/polls. Returns `true` while anything is still
    /// moving (launcher, window appear/shrink, bar hide, playing media or a
    /// transient overlay present) — the compositor draws another frame only
    /// then (Claude `Wm::tick` contract: false means don't draw).
    pub fn tick(&mut self, now: Instant, dt: f32) -> bool {
        if self.search_panel.open {
            self.poll_file_search(now);
        }
        // Keep the progress bar moving between the one-second MPRIS polls.
        self.media.advance(dt);
        if now.saturating_duration_since(self.last_clock_tick) >= Duration::from_secs(1) {
            self.dt = DateTime::now();
            self.last_clock_tick = now;
        }
        // `mode = auto`: switch at 07:00 and 19:00. The check runs once a
        // second at most, and only rebuilds the role table on change.
        if self.config.theme.mode == leafy_core::config::ModeSetting::Auto {
            let want_light = (7..19).contains(&self.dt.hour);
            if want_light != self.auto_light {
                self.auto_light = want_light;
                self.theme = theme_for_mode(&self.config, want_light, self.dynamic_seed);
            }
        }

        self.modules.poll(now);
        self.modules.collect(now);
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
        let cc_moving = {
            let data = self.bar_data();
            let ctx = cc::Ctx { config: &self.config, online: data.online, volume: data.volume, media: &self.media };
            self.cc.tick(dt, &ctx, self.config.theme.animations)
        };
        self.tablet.tick_anim(dt, self.config.theme.animations);
        // Tablet hold-to-recents while the pointer is held above the pill.
        if self.config.theme.tablet_mode {
            let y = self.tablet.gesture.as_ref().map(|g| g.start_y - 60.0 * self.theme.density.scale);
            if let Some(y) = y {
                if matches!(self.tablet.tick_gesture(y, self.theme.density.scale), crate::tablet::GestureOutcome::OpenRecents) {
                    self.tablet.recents_open = true;
                }
            }
        }
        // Decor press/drag watchdog (QML 20 s press) + compact collapse.
        self.decor.tick(now);

        // Release the app index a minute after the launcher closes; it is by
        // far the largest allocation in the shell.
        if !self.launcher.open {
            if let Some(closed) = self.launcher.closed_at {
                if now.saturating_duration_since(closed) >= Duration::from_secs(60) {
                    self.apps.clear();
                    self.icon_cache.clear();
                    self.launcher.results.clear();
                    self.launcher.closed_at = None;
                }
            }
        }
        let target = if self.launcher.open { 1.0 } else { 0.0 };
        self.launcher.open_spring.set_target(target);
        // Large sheet: the slower spatial token reads calmer than the old
        // 800-stiffness snap and still settles in roughly half a second.
        self.launcher
            .open_spring
            .update(Spring::token(tokens::SPATIAL_SLOW), dt);
        let search_target = if self.search_panel.open { 1.0 } else { 0.0 };
        self.search_panel.spring.set_target(search_target);
        self.search_panel
            .spring
            .update(Spring::token(tokens::SPATIAL_DEFAULT), dt);
        // Window open/close/minimize springs. The compositor reads the result
        // through `Window::transform`; no per-window timers exist.
        self.wm.animations = self.config.theme.animations;
        // The row cascades outlive the panel spring, so keep repainting until
        // the last row has landed. This is what removes the visible hitch at
        // the end of the open animation.
        let row_cascade = |opened: Option<Instant>| {
            opened.is_some_and(|t| now.saturating_duration_since(t) < Duration::from_millis(1200))
        };
        let mut moving = self.launcher.open_spring.is_moving()
            || self.search_panel.spring.is_moving()
            || row_cascade(self.launcher.opened_at)
            || row_cascade(self.search_panel.opened_at)
            || cc_moving
            || battery_moving;
        if self.config.theme.animations {
            moving |= self.wm.animate(dt);
        }

        self.notifications
            .retain(|n| now.saturating_duration_since(n.created) < n.ttl);
        if let Some(osd) = &self.osd {
            if now >= osd.until {
                self.osd = None;
            }
        }

        // Autohide: overlap mode hides only while a window touches the bar
        // (KDE's dodge-windows), timeout mode after the pointer has been away.
        let windows: Vec<Rect> = self.wm.windows().iter().map(|w| w.rect).collect();
        for bar in &mut self.bars {
            if !bar.spec.autohide {
                continue;
            }
            // A dock dodges windows only: with an empty desktop it must stay
            // visible even though the pointer is somewhere in the middle.
            // Compare against the *resting* rect: using the slidden rect made
            // a hidden bar look uncovered and pop back in immediately.
            let rect = bar.resolved.rect;
            if bar.spec.role == Role::Dock {
                bar.hidden = windows.iter().any(|w| !w.intersection(rect).is_empty());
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
            let target = if bar.hidden { 1.0 } else { 0.0 };
            bar.hide.set_target(target);
            bar.hide.update(Spring::token(tokens::SPATIAL_DEFAULT), dt);
            bar.hide_offset = bar.hide.position
                * (bar.spec.thickness + bar.spec.margin.top + bar.spec.margin.bottom);
            moving |= bar.hide.is_moving();
        }
        moving || self.media.playing || !self.notifications.is_empty() || self.osd.is_some()
    }

    /// True while anything on screen is changing continuously: a spring in
    /// flight, a playing media progress bar, or a transient overlay that is
    /// about to expire. The compositor uses this to pace frames — animating
    /// keeps the fast cadence, an idle desktop drops to a slow one instead
    /// of repainting at 125 Hz forever.
    pub fn is_animating(&self) -> bool {
        if self.launcher.open_spring.is_moving() || self.search_panel.spring.is_moving() || self.cc.is_moving() {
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
        if self.media.playing || !self.notifications.is_empty() || self.osd.is_some() {
            return true;
        }
        if self.music.open && ((self.music.wave_amp - if self.media.playing { 1.0 } else { 0.25 }).abs() > 0.002 || self.music.scrubbing) {
            return true;
        }
        if self.tablet.gesture.is_some() || self.tablet.recents_open || self.tablet.recent_anim.is_moving() || self.tablet.pill_anim.is_moving() {
            return true;
        }
        false
    }

    /// Button press/release edge for `Seg` press feedback. The compositor
    /// calls this on both edges; `click` stays the activation path.
    pub fn pointer_button(&mut self, x: f32, y: f32, pressed: bool) {
        self.pointer = Some((x, y));
        if !pressed {
            self.seg_pressed = None;
            self.cc_release(x, y);
            if self.music.scrubbing {
                self.music.scrubbing = false;
                if self.media.length > 0.0 {
                    let frac = self.music.scrub_value;
                    self.media.position = frac as f64 * self.media.length;
                    self.media.progress = frac;
                    self.pending_actions.push(Action::Spawn(format!("playerctl seek {:.1}s", frac as f64 * self.media.length)));
                }
            }
            // Decor release edges act on the window model (close/min/max).
            // Presses are consumed in `click`; releases never forward a
            // click to the client because the backend only forwards on
            // `click()` returning None on the press edge.
            let scale = self.theme.density.scale;
            let screen = self.screen;
            if self.config.theme.tablet_mode && self.tablet.gesture.is_some() {
                let has_windows = !self.wm.windows().is_empty();
                match self.tablet.on_release(x, y, screen, scale, has_windows) {
                    crate::tablet::GestureOutcome::MinimizeFocused => {
                        if let Some(id) = self.wm.focused() { self.wm.set_minimized(id, true); }
                    }
                    crate::tablet::GestureOutcome::OpenRecents => { self.tablet.recents_open = true; }
                    crate::tablet::GestureOutcome::OpenLauncher => { self.open_launcher(); }
                    crate::tablet::GestureOutcome::None => {}
                }
                return;
            }
            let work = {
                let refs: Vec<&BarSpec> = self.bars.iter().map(|b| &b.spec).collect();
                // All monitors' bars are a safe over-approximation for the
                // maximize target; empty bars => full screen.
                layout::work_area(screen, &refs)
            };
            if let Some(rel) = self.decor.pointer_release(&mut self.wm, screen, x, y, scale, Instant::now()) {
                use crate::decor::ReleaseAction;
                match rel {
                    ReleaseAction::Close(id) => { self.wm.close_window(id); }
                    ReleaseAction::Minimize(id) => { self.wm.set_minimized(id, true); }
                    ReleaseAction::Maximize(id) => { self.wm.toggle_maximize(id, work); }
                    ReleaseAction::Consumed | ReleaseAction::DragEnded => {}
                }
            }
            return;
        }
        self.seg_pressed = self
            .hits
            .iter()
            .rev()
            .find(|h| h.rect.contains(x, y))
            .map(|h| h.id.clone());
    }

    pub fn pointer_move(&mut self, x: f32, y: f32) {
        self.pointer = Some((x, y));
        if self.music.scrubbing && self.music.open {
            let layout = music::layout_for_lyrics(self.screen, self.theme.density.scale, !self.media.lyrics.is_empty());
            self.music.scrub_value = if self.config.theme.music_wave { music::wave_pick(layout.progress, x) } else { music::compact_pick(layout.progress, x) };
            return;
        }
        if self.cc.open && self.cc.drag != cc::Drag::None {
            self.cc_drag(x, y);
            return;
        }
        // An active Decor press/drag owns the pointer until release.
        if self.decor.has_press() {
            let scale = self.theme.density.scale;
            let screen = self.screen;
            self.decor.pointer_move(&mut self.wm, screen, x, y, scale);
            return;
        }
        if self.config.theme.tablet_mode && self.tablet.gesture.is_some() {
            let scale = self.theme.density.scale;
            let has_windows = !self.wm.windows().is_empty();
            if matches!(self.tablet.on_move(x, y, scale, has_windows), crate::tablet::GestureOutcome::OpenRecents) {
                self.tablet.recents_open = true;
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
            let near_edge = match bar.spec.edge {
                Edge::Top => y <= bar.spec.margin.top + 2.0,
                Edge::Bottom => y >= rect.bottom() - 2.0 - bar.spec.margin.bottom,
                Edge::Left => x <= 2.0,
                Edge::Right => x >= rect.right() - 2.0,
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
        self.screen = screen;
        self.hits.clear();
        let data = self.bar_data();
        let running: Vec<String> = self.wm.windows().iter().map(|w| w.app_id.clone()).collect();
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
            music,
            cc,
            calendar,
            search_panel,
            alt_tab,
            power,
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
            osd,
            tablet,
            seg_hover,
            seg_pressed,
            icon_cache: self_icon_cache,
            ..
        } = self;
        let self_icon_cache = self_icon_cache;
        // Glitter Seg hover from the last painted hit list (hover recomputed
        // in pointer_move would need a second hit test per event; the frame
        // list is exact and allocation-free).
        let self_pointer = self.pointer;
        if let Some((px, py)) = self_pointer {
            *seg_hover = hits
                .iter()
                .rev()
                .find(|h| h.rect.contains(px, py))
                .map(|h| h.id.clone());
        }
        let scale = theme.density.scale;
        let glass_cfg = config.glass;
        let time = self.started.elapsed().as_secs_f32();
        let _ = &self.started;
        scene.squircle = config.glass.squircle;
        // Screen corners first, so bars and panels sit on top of them.
        paint_corners(screen, theme, scene, scale);
        // Full-screen start menu sheet (under the bars; content comes later).
        if launcher.open || launcher.open_spring.position > 0.01 {
            let progress = launcher.open_spring.position.clamp(0.0, 1.0);
            let mut glass = crate::panel_glass(theme, theme.roles.container, 0.96);
            glass.opacity *= progress;
            scene.push_glass_corners(screen, Corners::uniform(0.0), glass);
        }

        for bar in bars
            .iter()
            .filter(|b| monitor.is_empty() || b.monitor == monitor)
        {
            let rect = bar.drawn_rect();
            if rect.is_empty() {
                continue;
            }
            let radius = bar.spec.radius.unwrap_or(config.theme.radius * scale);
            let offset_y = rect.y - bar.resolved.rect.y;
            let offset_x = rect.x - bar.resolved.rect.x;

            // Glitter Seg segmentation (SPEC §3.5): one glass `Seg.qml`
            // per widget, free corners 18 / touching corners 6, spacing 3,
            // shadow spread 10 offY 4, hover tint 0.07 / press tint 0.18,
            // press squash x0.955 y0.92 (spring 6/0.3). Widgets that touch
            // are one segment row; a single widget is its own segment.
            // Same material as every panel (one recipe in `panel_glass`).
            let _ = glass_cfg;
            let tint_glass = theme.panel_glass(theme.roles.container, 0.96);
            let vertical = bar.spec.edge.is_vertical();
            let seg_r = theme.panel_radius() * scale;
            let seg_inner = theme.inner_radius() * scale;
            let seg_spacing = 3.0 * scale;
            // Collect segments in paint order (start, center, end as laid out).
            // One `Seg.qml` per widget, except the status cluster. Glitter
            // draws Wi-Fi, volume and battery inside a single status pill
            // (spacing 12) and the old per-widget pills made the right side
            // look like a row of unrelated chips.
            let status = |k: &str| {
                matches!(k, "notifications" | "volume" | "network" | "battery")
            };
            let mut segs: Vec<(String, Rect)> = Vec::new();
            let mut open: Option<(String, Rect, bool)> = None;
            for placed in &bar.resolved.placements {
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
            let paint_surface = |scene: &mut Scene, zn: Rect, corners: leafy_render::Corners| {
                if item_bg {
                    match bar.spec.glass.as_str() {
                        "none" => scene.push_solid_corners(zn, corners, theme.roles.container_high.with_alpha(0.96)),
                        "solid" => scene.push_solid_corners(zn, corners, theme.roles.container_high),
                        _ => scene.push_glass_corners(zn, corners, tint_glass),
                    }
                    if !bar.spec.background.is_empty() {
                        if let Some(c) = Color::from_hex(&bar.spec.background) {
                            scene.push_solid_corners(zn, corners, c);
                        }
                    }
                }
                // Optional ornamental border in the accent colour (off by
                // default: the old always-on pale rim made every pill look
                // double-edged).
                if bar.spec.accent_border {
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
            if segs.is_empty() || has_dock_only {
                // Only the dock (one wide surface) gets a drop shadow. Per
                // segment shadows overlapped into a full-width dark band that
                // read as a solid bar instead of Glitter's floating pills.
                scene.push_shadow_off(rect, 6.0 * scale,
                    radius.max(6.0 * scale),
                    Color::BLACK.with_alpha(0.28),
                    (20.0 * scale).max(6.0),
                );
                paint_surface(scene, rect, leafy_render::Corners::uniform(radius));
            } else {
                if bar.spec.bar_bg {
                    scene.push_shadow_off(rect, 6.0 * scale, radius.max(6.0 * scale), Color::BLACK.with_alpha(0.22), (18.0 * scale).max(6.0));
                    scene.push_glass_corners(rect, leafy_render::Corners::uniform(radius), tint_glass);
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
                    let first = !touches(i, true);
                    let last = !touches(i, false);
                    let free_r = (zr.w.min(zr.h) * 0.5).max(seg_r);
                    let corners = leafy_render::Corners::segment(free_r, seg_inner, first, last, vertical);
                    // Seg press squash (0.955 / 0.92) around the segment centre
                    // + accent state tint 0.07 hover / 0.18 pressed.
                    let pressed = seg_pressed.as_deref() == Some(seg_id.as_str());
                    let hovered = seg_hover.as_deref() == Some(seg_id.as_str());
                    let (pill, tint_alpha) = if pressed {
                        let cx = zr.x + zr.w * 0.5;
                        let cy = zr.y + zr.h * 0.5;
                        let w = zr.w * 0.955;
                        let h = zr.h * 0.92;
                        (Rect::new(cx - w * 0.5, cy - h * 0.5, w, h), 0.18)
                    } else {
                        (*zr, if hovered { 0.07 } else { 0.0 })
                    };
                    paint_surface(scene, pill, corners);
                    if tint_alpha > 0.0 {
                        scene.push_solid_corners(pill, corners, theme.roles.primary.with_alpha(tint_alpha));
                    }
                }
            }

            let mut env = Env {
                theme,
                scale,
                text,
                quads,
                clock: &data.clock,
                date: &data.date,
                workspaces: &data.workspaces,
                battery: data.battery,
                charging: data.charging,
                online: data.online,
                volume: data.volume,
                media: data.media.as_deref(),
                media_progress: data.progress,
                media_playing: data.playing,
                time,
                notifications: notifications.len(),
                icon_weight: config.theme.icon_weight,
            };

            for placed in &bar.resolved.placements {
                let widget = bar.spec.widgets().find(|w| w.id == placed.id);
                let Some(widget) = widget else {
                    continue;
                };
                let mut wrect = placed.rect;
                wrect.x += offset_x;
                wrect.y += offset_y;

                match widget.kind.as_str() {
                    "dock" => {
                        paint_dock(
                            wrect,
                            apps,
                            widget,
                            &mut *self_icon_cache,
                            &mut env,
                            theme,
                            scene,
                            hits,
                            &running,
                            scale,
                            self_pointer,
                            seg_pressed.as_deref(),
                        );
                    }
                    _ => {
                        widgets::draw(&widget.kind, widget, wrect, &mut env, scene);
                    }
                }

                let action = match widget.kind.as_str() {
                    "launcher" => Some(HitAction::Launcher),
                    "power" => Some(HitAction::Power),
                    "clock" | "notifications" => Some(HitAction::Calendar),
                    // The right-hand status cluster opens the Control Center,
                    // like Glitter's status pill.
                    "volume" | "network" | "battery" | "tray" => Some(HitAction::ControlCenter),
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
                    for (ws, rect) in icons::workspace_rects(wrect, &data.workspaces) {
                        hits.push(Hit {
                            id: format!("workspace:{ws}"),
                            rect,
                            action: HitAction::Workspace(ws),
                        });
                    }
                }
            }
        }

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
                    .find(|p| p.kind == "notifications")
                    .map(|p| (p.rect.x + p.rect.w * 0.5, b.drawn_rect().bottom()))
            })
            .unwrap_or((screen.right() - 200.0 * scale, top_inset));
        // Window Decor is *under* every shell panel: a Control Center or
        // Settings card must cover a window title, not be drawn under it.
        decor.top_reserved = top_inset;
        crate::decor::paint(decor, wm, screen, theme, text, quads, scene, scale);
        paint_notifications(
            screen,
            top_inset,
            &notifications[..],
            (config.theme.radius * scale).max(6.0),
            theme,
            text,
            quads,
            scene,
            hits,
            scale,
            notif_anchor,
        );
        if let Some(osd) = osd {
            // OSD sits below any visible toast card at the same anchor so
            // the two never paint over each other.
            let osd_anchor_y = notif_anchor.1 + if notifications.is_empty() { 0.0 } else { 88.0 * scale };
            paint_osd(screen, osd, theme, config, text, quads, scene, scale, (notif_anchor.0, osd_anchor_y));
        }
        calendar::paint(
            calendar,
            &notifications[..],
            *dt,
            screen,
            theme,
            text,
            quads,
            scene,
            scale,
        );
        settings::paint(
            settings,
            config,
            screen,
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
        );
        leafy_apps::paint(files, screen, theme, text, quads, scene, scale);
        leafy_apps::notes::paint(notes, screen, theme, text, quads, scene, scale);
        leafy_apps::tasks::paint(tasks, screen, theme, text, quads, scene, scale);
        leafy_apps::gallery::paint(gallery, screen, theme, text, quads, scene, scale);
        leafy_apps::calc::paint(calc, screen, theme, text, quads, scene, scale);
        leafy_apps::game::paint(game, screen, theme, text, quads, scene, scale);
        cc::paint(
            cc,
            &cc::Ctx { config, online: data.online, volume: data.volume, media },
            screen,
            theme,
            text,
            quads,
            scene,
            scale,
        );
        power::paint(power, screen, theme, text, quads, scene, scale);
        // Fullscreen start menu: one sheet inset from every edge, with the
        // 2×2 category grid (or an open category folder) inside.
        if launcher.open || launcher.open_spring.position > 0.01 {
            let progress = launcher.open_spring.position.clamp(0.0, 1.0);
            // Full screen: the glass sheet itself is painted before the
            // bars (so the bar stays on top); only the content slides.
            let inset = 0.0;
            let top = (top_inset + 4.0 * scale).max(screen.y + inset);
            let width = screen.w;
            let height = (screen.bottom() - top).max(120.0);
            let y = top + (1.0 - progress) * 110.0 * scale;
            let rect = Rect::new(screen.x, y, width, height);
            let _ = &config.motion_blur;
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
        );
        crate::alttab::paint(alt_tab, wm, screen, theme, text, quads, scene, scale);
        // Tablet: gesture pill at bottom + recents overlay (Glitter Tablet.qml).
        if config.theme.tablet_mode {
            let pressed = tablet.gesture.is_some();
            let lift = tablet.gesture.as_ref().map(|g| {
                let py = self_pointer.map(|(_, py)| py).unwrap_or(g.start_y);
                g.start_y - py
            }).unwrap_or(0.0);
            crate::tablet::paint_pill_t(scene, screen, scale, pressed, lift, theme.roles.on_surface, tablet.pill_t());
            if tablet.recents_open || tablet.recent_t() > 0.001 {
                let wins: Vec<(leafy_core::state::WindowId, String, String)> = wm.windows().iter().map(|w| (w.id, w.app_id.clone(), w.title.clone())).collect();
                let focused = wm.focused();
                crate::tablet::paint_recents_t(scene, screen, scale, &wins, focused, theme, text, quads, tablet.recent_t());
            }
        }

        bared::paint(&self.bared, config, screen, theme, text, quads, scene, scale);
        crate::lock::paint(lock, &crate::lock::current_username(), screen, theme, text, quads, scene, scale);
    }

    pub fn open_music(&mut self) {
        self.alt_tab.cancel();
        self.cc.open = false;
        self.power.open = false;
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
        self.cc.open = false;
        self.power.open = false;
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
        self.alt_tab.cancel();
        self.cc.open = false;
        self.power.open = false;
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
                    self.pending_actions.push(Action::Spawn(format!("wpctl set-volume @DEFAULT_AUDIO_SINK@ {pct}%")));
                }
            }
            _ => {
                let changed = (self.cc.bright * 100.0).round() as i32 != pct;
                self.cc.bright = v;
                if changed {
                    // Never go fully black: 1 % is the floor.
                    self.pending_actions.push(Action::Spawn(format!("brightnessctl set {}% -q", pct.max(1))));
                }
            }
        }
    }

    fn cc_click(&mut self, x: f32, y: f32) {
        let scale = self.theme.density.scale;
        let layout = cc::layout_for(self.screen, scale, &self.cc, None);
        let hit = cc::hit(&self.cc, &layout, scale, x, y);
        match hit {
            cc::CcHit::Outside => self.cc.close(),
            cc::CcHit::Chrome => {}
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
                self.cc.items = cc::default_items();
                self.cc.save();
            }
            cc::CcHit::Add(k) => {
                cc::add_item(&mut self.cc, k);
                self.cc.save();
            }
            cc::CcHit::Remove(i) => {
                if i < self.cc.items.len() {
                    self.cc.items.remove(i);
                    self.cc.save();
                }
            }
            cc::CcHit::Resize(i) => {
                if let Some(it) = self.cc.items.get(i).copied() {
                    self.cc.items[i] = cc::next_size(it);
                    self.cc.save();
                }
            }
            cc::CcHit::DragStart(i, ox, oy) => {
                self.cc.drag = cc::Drag::Tile { from: i, x, y, ox, oy, moved: false };
            }
            cc::CcHit::Slider(kind, v) => {
                self.cc.drag = cc::Drag::Slider(kind);
                self.cc_apply_slider(kind, v);
            }
            cc::CcHit::MediaPrev => self.pending_actions.push(Action::Spawn("playerctl previous".into())),
            cc::CcHit::MediaPlay => self.pending_actions.push(Action::Spawn("playerctl play-pause".into())),
            cc::CcHit::MediaNext => self.pending_actions.push(Action::Spawn("playerctl next".into())),
            cc::CcHit::Tile(kind) => {
                self.cc.pressed = Some(kind);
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
                        self.cc.close();
                        self.pending_actions.push(Action::Spawn(
                            "sleep 0.4; mkdir -p ~/Pictures && grim ~/Pictures/leafy-$(date +%Y%m%d-%H%M%S).png".into(),
                        ));
                    }
                    _ => {}
                }
            }
        }
    }

    fn cc_drag(&mut self, x: f32, y: f32) {
        let scale = self.theme.density.scale;
        match self.cc.drag {
            cc::Drag::Slider(kind) => {
                let layout = cc::layout_for(self.screen, scale, &self.cc, None);
                if let Some(i) = self.cc.items.iter().position(|it| it.kind == kind) {
                    let v = cc::slider_value(layout.cells[i], x);
                    self.cc_apply_slider(kind, v);
                }
            }
            cc::Drag::Tile { from, x: sx, y: sy, ox, oy, moved } => {
                let far = (x - sx).abs() + (y - sy).abs() > 6.0 * scale;
                self.cc.drag = cc::Drag::Tile { from, x, y, ox, oy, moved: moved || far };
            }
            cc::Drag::None => {}
        }
    }

    fn cc_release(&mut self, x: f32, y: f32) {
        self.cc.pressed = None;
        match self.cc.drag {
            cc::Drag::Tile { from, moved: true, .. } => {
                let layout = cc::layout_for(self.screen, self.theme.density.scale, &self.cc, None);
                if let Some(to) = cc::cell_at(&layout, x, y) {
                    cc::reorder(&mut self.cc, from, to);
                    self.cc.save();
                }
            }
            cc::Drag::Slider(cc::Kind::Vol) => {
                // Drop the local value once the audio source has caught up.
                self.cc.vol_drag = None;
            }
            _ => {}
        }
        self.cc.drag = cc::Drag::None;
    }

    pub fn open_cc(&mut self) {
        self.alt_tab.cancel();
        self.calendar.open = false;
        self.cc.open = true;
        self.power.open = false;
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
        self.search_panel.query.clear();
        self.search_panel.hits.clear();
        self.search_panel.selected = 0;
        self.search_panel.opened_at = Some(Instant::now());
        self.search_panel.spring.set_target(1.0);
        self.cc.open = false;
        self.power.open = false;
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
        self.file_rx = None;
    }

    /// Debounce a file walk. The actual scan runs on a worker thread, so
    /// typing never waits for the disk.
    fn queue_file_search(&mut self, query: &str) {
        self.file_generation = self.file_generation.wrapping_add(1);
        self.file_rx = None;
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
        let web = if matches!(hits.last(), Some(SearchHit::Web(_))) {
            hits.pop()
        } else {
            None
        };
        // Files belong above window/settings hits: they are the most
        // specific matches and Glitter lists them right after apps.
        let insert_at = hits
            .iter()
            .rposition(|hit| matches!(hit, SearchHit::App(_)))
            .map(|index| index + 1)
            .unwrap_or(0);
        let files: Vec<SearchHit> = done
            .hits
            .into_iter()
            .map(|(is_dir, path)| SearchHit::File { path, is_dir })
            .collect();
        hits.splice(insert_at..insert_at, files);
        if let Some(web) = web {
            hits.push(web);
        }
        hits.truncate(search::MAX_ROWS);
        self.search_panel.hits = hits;
        if self.search_panel.selected >= self.search_panel.hits.len() {
            self.search_panel.selected = 0;
        }
    }

    pub fn open_settings(&mut self) {
        self.alt_tab.cancel();
        self.cc.open = false;
        self.power.open = false;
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
    pub fn set_ctrl(&mut self, down: bool) {
        self.ctrl_down = down;
    }

    pub fn key(&mut self, keysym: u32, pressed: bool) -> Key {
        // Alt tracking for Alt+Tab must run before the release early-out:
        // letting go of Alt is what commits the AltTab overlay (Glitter
        // AltTab.qml watches Alt/Meta/AltGr release with a 50 ms timer).
        const ALT_L: u32 = 0xffe9;
        const ALT_R: u32 = 0xffea;
        const META_L: u32 = 0xffe7;
        const META_R: u32 = 0xffe8;
        const ALTGR: u32 = 0xfe03;
        // Super (Meta) alone opens the start menu; Super+key runs a shortcut.
        if matches!(keysym, META_L | META_R) {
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

        // Lock screen is modal: nothing else gets keys while open.
        if self.lock.open {
            return match keysym {
                ESCAPE => Key::Handled,
                RETURN | KP_ENTER => { self.lock.submit(); Key::Handled }
                BACKSPACE => { self.lock.backspace(); Key::Handled }
                _ if (0x20..0x7f).contains(&keysym) => {
                    self.lock.push_char(keysym as u8 as char);
                    Key::Handled
                }
                _ => Key::Unhandled,
            };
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
            return match keysym {
                RETURN | KP_ENTER => {
                    self.close_launcher();
                    Key::Run(Action::Spawn("foot".into()))
                }
                0x64 | 0x44 => {
                    if self.launcher.open {
                        self.close_launcher();
                        Key::Run(Action::CloseLauncher)
                    } else {
                        self.open_launcher();
                        Key::Run(Action::ToggleLauncher)
                    }
                }
                // Glitter: SUPER + SPACE toggles the global search.
                0x20 => {
                    if self.search_panel.open {
                        self.close_search();
                    } else {
                        self.open_search();
                    }
                    Key::Handled
                }
                0x71 | 0x51 => Key::Run(Action::CloseFocused),
                LEFT => {
                    self.wm.focus_direction(leafy_core::state::Direction::Left);
                    Key::Handled
                }
                RIGHT => {
                    self.wm.focus_direction(leafy_core::state::Direction::Right);
                    Key::Handled
                }
                0x31..=0x39 => {
                    let ws = (keysym - 0x31 + 1) as u8;
                    self.wm.switch_workspace(ws);
                    Key::Run(Action::Workspace(ws))
                }
                _ => Key::Handled,
            };
        }
        if self.calendar.open {
            match keysym {
                ESCAPE => self.calendar.open = false,
                _ => {}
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
                    if (0x20..0x7f).contains(&keysym) {
                        self.search_panel.query.push(keysym as u8 as char);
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
                    _ if (0x20..0x7f).contains(&keysym) => {
                        self.files.rename_push(keysym as u8 as char);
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
                _ if (0x20..0x7f).contains(&keysym) => {
                    let mut q = self.files.query.clone();
                    q.push(keysym as u8 as char);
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
                _ if (0x20..0x7f).contains(&keysym) => {
                    self.notes.push_text(&(keysym as u8 as char).to_string());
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
                _ if (0x20..0x7f).contains(&keysym) => {
                    self.tasks.push_char(keysym as u8 as char);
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
                _ if (0x20..0x7f).contains(&keysym) => {
                    if self.calc.input(keysym as u8 as char) {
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
                    if self.bared.palette.is_some() {
                        self.bared.palette = None;
                    } else {
                        self.bared.open = false;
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
                            shell_quote(&path.display().to_string())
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
                _ if (0x20..0x7f).contains(&keysym) => {
                    let mut filter = self.music.filter.clone();
                    filter.push(keysym as u8 as char);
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
                    self.settings.selected = (self.settings.selected + count - 1) % count;
                    Key::Handled
                }
                DOWN => {
                    self.settings.selected = (self.settings.selected + 1) % count;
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
        } else if self.launcher.open {
            match keysym {
                ESCAPE => {
                    if self.launcher.folder.take().is_some() {
                        self.launcher.page = 0;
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
                    if self.launcher.folder.take().is_some() {
                        self.launcher.page = 0;
                    }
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
                        .map(|app| apps::launch_command(app, "foot"));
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
            A::ResetPage => {
                settings::reset_section(&mut self.config, self.settings.section);
                self.settings_changed();
                None
            }
            A::OpenVolumeMixer => Some(Action::Spawn("pavucontrol".into())),
            A::EditConfig => Some(Action::Spawn(format!(
                "xdg-open {}",
                shell_quote(&leafy_core::paths::config_file().display().to_string())
            ))),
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
                self.bared.open = true;
                self.bared.palette = None;
                self.bared.sel = None;
                None
            }
            A::OpenStart => {
                self.settings.open = false;
                self.open_launcher();
                None
            }
            A::OpenFiles => Some(Action::Spawn("leafy-files".into())),
            A::OpenCalendar => {
                self.settings.open = false;
                self.open_calendar();
                None
            }
            A::Lock => {
                self.settings.open = false;
                self.lock.lock();
                None
            }
            A::ClearNotifications => {
                self.notifications.clear();
                None
            }
        }
    }

    fn settings_changed(&mut self) {
        self.config.apply_widget_props();
        self.config.glass.squircle = 2.0 + self.config.theme.smoothing.clamp(0.0, 1.0) * 3.0;
        self.theme = theme_for_mode(&self.config, self.auto_light, self.dynamic_seed);
        self.decor.sync_cfg(self.config.decor.clone());
        self.theme.frame_shadow = self.config.decor.frame_shadow;
        self.wm.set_mode(self.config.window_mode);
        self.wm.animations = self.config.theme.animations;
        self.bars.clear();
        let _ = self.config.save(&leafy_core::paths::config_file());
    }

    /// Resolve a click. Returns the compositor-side action, if any.
    pub fn click(&mut self, x: f32, y: f32) -> Option<Action> {
        if self.lock.open {
            return None;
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
        if self.calendar.open {
            let layout = calendar::layout_for(
                self.screen,
                self.theme.density.scale,
                self.notifications.len(),
            );
            match calendar::hit(&layout, x, y) {
                calendar::CalHit::Prev => self.calendar.step(-1),
                calendar::CalHit::Next => self.calendar.step(1),
                calendar::CalHit::Clear => {
                    self.notifications.clear();
                    self.calendar.open = false;
                }
                calendar::CalHit::Outside => self.calendar.open = false,
                calendar::CalHit::Chrome => {}
            }
            return None;
        }
        if self.tablet.recents_open {
            let scale = self.theme.density.scale;
            let wins: Vec<leafy_core::state::WindowId> = self.wm.windows().iter().map(|w| w.id).collect();
            let cards = crate::tablet::recents_layout(self.screen, wins.len(), scale);
            let consumed = true;
            let mut picked: Option<leafy_core::state::WindowId> = None;
            for (i, id) in wins.iter().enumerate() {
                let card = cards[i];
                if crate::tablet::close_hit(card, scale).contains(x, y) {
                    self.wm.close_window(*id);
                    break;
                }
                if card.contains(x, y) { picked = Some(*id); break; }
            }
            if let Some(id) = picked {
                self.wm.focus(id);
                let _ = self.wm.set_minimized(id, false);
                self.tablet.recents_open = false;
            } else if !wins.is_empty() {
                // click outside cards (but overlay covers screen) closes recents
                self.tablet.recents_open = false;
            } else {
                self.tablet.recents_open = false;
            }
            let _ = consumed;
            return None;
        }
        if self.config.theme.tablet_mode && crate::tablet::gesture_zone(self.screen, self.theme.density.scale).contains(x, y) && self.tablet.gesture.is_none() {
            self.tablet.gesture = Some(crate::tablet::Gesture { start_y: y, start_x: x, at: std::time::Instant::now(), held_open: false });
            return None;
        }
        if self.tasks.open {
            let layout = leafy_apps::tasks::layout_for(self.screen, self.theme.density.scale);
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
            let layout = leafy_apps::gallery::layout_for(self.screen, self.theme.density.scale);
            match leafy_apps::gallery::hit(&self.gallery, &layout, x, y) {
                leafy_apps::GalleryHit::Close | leafy_apps::GalleryHit::Outside => {
                    if self.gallery.viewer.is_some() {
                        self.gallery.viewer = None;
                    } else {
                        self.gallery.open = false;
                    }
                }
                leafy_apps::GalleryHit::Viewer => {}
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
            let layout = leafy_apps::calc::layout_for(&self.calc, self.screen, self.theme.density.scale);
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
            let layout = leafy_apps::layout_for(self.screen, self.theme.density.scale);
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
            let layout = leafy_apps::notes::layout_for(self.screen, self.theme.density.scale);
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
                        self.notify("Notes", &e);
                    }
                }
                leafy_apps::notes::NotesHit::Delete => {
                    if let Err(e) = self.notes.delete_selected() {
                        self.notify("Notes", &e);
                    }
                }
                leafy_apps::notes::NotesHit::Row(i) => self.notes.select(i),
                leafy_apps::notes::NotesHit::Editor | leafy_apps::notes::NotesHit::Chrome => {}
            }
            return None;
        }
        if self.game.open {
            let layout = leafy_apps::game::layout_for(self.screen, self.theme.density.scale);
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
                    if action == power::PowerAction::Lock {
                        self.lock.lock();
                        return None;
                    }
                    let cmd = action.command();
                    if !cmd.is_empty() {
                        return Some(Action::Spawn(cmd.to_string()));
                    }
                    return None;
                }
                power::PowerHit::Close | power::PowerHit::Outside => { self.power.open = false; self.power.armed = None; }
                power::PowerHit::Chrome => {}
            }
            return None;
        }
        if self.bared.open {
            let built = bared::build(&self.config, &self.bared, self.screen, self.theme.density.scale);
            if let Some(act) = bared::hit(&built, x, y) {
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
            let layout = music::layout_for_lyrics(
                self.screen,
                self.theme.density.scale,
                !self.media.lyrics.is_empty(),
            );
            let command = match music::hit(&self.music, &layout, x, y) {
                music::MusicHit::Close => {
                    self.music.open = false;
                    return None;
                }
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
                            shell_quote(&path.display().to_string())
                        )));
                    }
                    return None;
                }
                music::MusicHit::Fav => {
                    if let Some(path) = self.music.selected_track().map(|t| t.path.clone()) {
                        self.music.toggle_fav(&path);
                    }
                    return None;
                }
                music::MusicHit::Shuffle => Some("playerctl shuffle toggle"),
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
                settings::layout_for(self.screen, &self.config, &self.settings, scale);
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
                    let cmd = apps::launch_command(entry, "foot");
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
                if let HitAction::Notification(n) = hit.action {
                    self.notifications.remove(n);
                    return None;
                }
                if let HitAction::Launcher = hit.action {
                    self.close_launcher();
                    return Some(Action::CloseLauncher);
                }
                if let HitAction::StartFolder(slot) = hit.action {
                    self.launcher.folder = Some(slot);
                    self.launcher.page = 0;
                    return None;
                }
                if let HitAction::StartBack = hit.action {
                    self.launcher.folder = None;
                    self.launcher.page = 0;
                    return None;
                }
                if let HitAction::StartPage(p) = hit.action {
                    self.launcher.page = p;
                    return None;
                }
            }
            // Inside a folder, a click on the empty sheet goes back to the
            // category grid; from the grid it closes the menu.
            if self.launcher.folder.take().is_some() {
                self.launcher.page = 0;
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
                None
            }
            HitAction::App(index) => {
                let entry = self.apps.entries.get(index)?;
                Some(Action::Spawn(apps::launch_command(entry, "foot")))
            }
            HitAction::Workspace(ws) => {
                self.wm.switch_workspace(ws);
                Some(Action::Workspace(ws))
            }
            HitAction::ShowDesktop => None,
            HitAction::StartFolder(_) | HitAction::StartBack | HitAction::StartPage(_) => None,
            HitAction::Notification(index) => {
                self.notifications.remove(index);
                None
            }
            HitAction::AltTab(id) => {
                self.alt_tab.cancel();
                self.wm.focus(id);
                None
            }
        }
    }

    pub fn open_launcher(&mut self) {
        self.calendar.open = false;
        self.close_search();
        self.launcher.page = 0;
        self.launcher.folder = None;
        self.launcher.open = true;
        self.launcher.opened_at = Some(Instant::now());
        self.power.open = false;
        self.launcher.closed_at = None;
        self.apps.ensure_scanned();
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
        }
    }

    pub fn launcher_type(&mut self, ch: char) {
        if !self.launcher.open {
            self.open_launcher();
        }
        if self.launcher.query.len() < 128 {
            self.launcher.query.push(ch);
            self.refresh_launcher();
        }
    }

    pub fn launcher_backspace(&mut self) {
        self.launcher.query.pop();
        self.refresh_launcher();
    }

    /// Rebuild the Glitter result list: calculator first, then apps, open
    /// windows, settings pages, system actions and the web fallback.
    pub fn refresh_search(&mut self) {
        self.apps.ensure_scanned();
        let raw = self.search_panel.query.trim().to_string();
        let mut hits = Vec::with_capacity(search::MAX_ROWS);
        if raw.is_empty() {
            hits.extend((0..self.apps.entries.len().min(search::MAX_ROWS)).map(SearchHit::App));
        } else if let Some(command) = raw.strip_prefix('>') {
            let command = command.trim();
            if !command.is_empty() {
                hits.push(SearchHit::Command(command.to_string()));
            }
        } else if let Some(colours) = search::color_rows(&raw) {
            // Glitter returns only colour notations for a colour query.
            hits = colours;
            self.queue_file_search("");
        } else {
            if let Some(value) = search::arithmetic(&raw) {
                hits.push(SearchHit::Calc {
                    title: format!("= {value}"),
                    sub: format!("{raw}  ·  Enter copies the result"),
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
                            sub: format!("Open window · {}", window.app_id),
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
                if q.contains("lock") || q.contains("blok") {
                    hits.push(SearchHit::System {
                        title: "Lock screen".into(),
                        sub: "System action".into(),
                        cmd: "loginctl lock-session".into(),
                    });
                }
            }
            if hits.len() < search::MAX_ROWS {
                hits.push(SearchHit::Web(raw.clone()));
            }
            self.queue_file_search(&raw);
        }
        hits.truncate(search::MAX_ROWS);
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
                Some(Action::Spawn(apps::launch_command(entry, "foot")))
            }
            SearchHit::Calc { copy, .. } | SearchHit::Color { copy, .. } => Some(Action::Spawn(
                format!("printf %s {} | wl-copy", shell_quote(&copy)),
            )),
            SearchHit::File { path, is_dir } => Some(Action::Spawn(if is_dir {
                format!("leafy-files {}", shell_quote(&path))
            } else {
                format!("xdg-open {}", shell_quote(&path))
            })),
            SearchHit::Window { id, .. } => {
                self.wm.focus(id);
                None
            }
            SearchHit::Settings(section) => {
                self.open_settings();
                self.settings.section = section;
                self.settings.selected = 0;
                None
            }
            SearchHit::System { cmd, .. } => Some(Action::Spawn(cmd)),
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

    pub fn notify(&mut self, title: &str, body: &str) {
        self.notifications.push(Notification {
            title: title.to_string(),
            body: body.to_string(),
            created: Instant::now(),
            ttl: Duration::from_secs(6),
        });
        if self.notifications.len() > 8 {
            self.notifications.remove(0);
        }
    }

    pub fn show_osd(&mut self, label: &str, value: f32) {
        self.osd = Some(Osd {
            label: label.to_string(),
            value: value.clamp(0.0, 1.0),
            until: Instant::now() + Duration::from_secs(2),
        });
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
                        J::s(if t.variant == Variant::Expressive {
                            "expressive"
                        } else {
                            "standard"
                        }),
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
                        self.theme = theme_for_mode(&self.config, self.auto_light, self.dynamic_seed);
                        ok(J::obj_from([("mode", J::s(mode.clone()))]))
                    }
                    None => (Reply::error("mode must be light, dark or auto"), None),
                }
            }
            Request::ThemeVariant(variant) => {
                self.config.theme.expressive = variant != "standard";
                self.theme = theme_for_mode(&self.config, self.auto_light, self.dynamic_seed);
                ok(J::obj_from([("variant", J::s(variant.clone()))]))
            }
            Request::ThemeDynamic(enabled) => {
                self.config.theme.dynamic = *enabled;
                self.dynamic_seed = wallpaper_seed(&self.config);
                self.theme = theme_for_mode(&self.config, self.auto_light, self.dynamic_seed);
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
                self.bars.clear();
                ok(J::obj_from([
                    ("preset", J::s(name.clone())),
                    ("window_mode", J::s(self.config.window_mode.name())),
                ]))
            }
            Request::Settings(value) => {
                let action = value.as_deref().unwrap_or("toggle");
                let open = if action == "toggle" {
                    !self.settings.open
                } else {
                    !matches!(action, "close" | "off" | "false")
                };
                self.settings.open = open;
                if open {
                    self.close_launcher();
                }
                ok(J::obj_from([("settings", J::Bool(open))]))
            }
            Request::Files(value) => {
                let action = value.as_deref().unwrap_or("toggle");
                let mut parts = action.splitn(2, ' ');
                let verb = parts.next().unwrap_or("toggle");
                let open = if verb == "toggle" { !self.files.open } else { !matches!(verb, "close" | "off" | "false") };
                if open {
                    if let Some(path) = parts.next().map(|t| t.trim()).filter(|t| !t.is_empty()) {
                        self.files.open_path(std::path::Path::new(path));
                    }
                    self.files.open = true;
                    self.tasks.open = false;
                    self.calc.open = false;
                    self.settings.open = false;
                    self.music.open = false;
                    self.cc.open = false;
                    self.power.open = false;
                    self.close_launcher();
                } else {
                    self.files.open = false;
                }
                ok(J::obj_from([("files", J::Bool(open)), ("path", J::s(self.files.current.display().to_string()))]))
            }
            Request::Notes(value) => {
                let action = value.as_deref().unwrap_or("toggle");
                let open = if action == "toggle" { !self.notes.open } else { !matches!(action, "close" | "off" | "false") };
                if open {
                    self.notes.refresh();
                    self.notes.open = true;
                    self.tasks.open = false;
                    self.calc.open = false;
                    self.files.open = false;
                    self.game.open = false;
                    self.settings.open = false;
                    self.music.open = false;
                    self.cc.open = false;
                    self.power.open = false;
                    self.close_launcher();
                } else {
                    if self.notes.dirty { let _ = self.notes.save(); }
                    self.notes.open = false;
                }
                ok(J::obj_from([("notes", J::Bool(open)), ("count", J::Num(self.notes.notes.len() as f64))]))
            }
            Request::Calc(value) => {
                let action = value.as_deref().unwrap_or("toggle");
                let open = if action == "toggle" {
                    !self.calc.open
                } else {
                    !matches!(action, "close" | "off" | "false")
                };
                if open {
                    self.open_calc();
                } else {
                    self.calc.open = false;
                }
                ok(J::obj_from([
                    ("calc", J::Bool(open)),
                    ("expression", J::s(self.calc.expr.clone())),
                    ("result", J::s(self.calc.result.clone())),
                ]))
            }
            Request::Tasks(value) => {
                let action = value.as_deref().unwrap_or("toggle");
                let open = if action == "toggle" {
                    !self.tasks.open
                } else {
                    !matches!(action, "close" | "off" | "false")
                };
                if open {
                    self.open_tasks();
                } else {
                    self.tasks.open = false;
                }
                ok(J::obj_from([
                    ("tasks", J::Bool(open)),
                    ("open", J::Num(self.tasks.tasks.iter().filter(|t| !t.done).count() as f64)),
                ]))
            }
            Request::Gallery(value) => {
                let action = value.as_deref().unwrap_or("toggle");
                let open = if action == "toggle" {
                    !self.gallery.open
                } else {
                    !matches!(action, "close" | "off" | "false")
                };
                if open {
                    self.open_gallery();
                } else {
                    self.gallery.open = false;
                }
                ok(J::obj_from([
                    ("gallery", J::Bool(open)),
                    ("photos", J::Num(self.gallery.images.len() as f64)),
                ]))
            }
            Request::Game(value) => {
                let action = value.as_deref().unwrap_or("toggle");
                let open = if action == "toggle" { !self.game.open } else { !matches!(action, "close" | "off" | "false") };
                self.game.open = open;
                if open { self.files.open = false; self.notes.open = false; self.tasks.open = false; self.calc.open = false; self.settings.open = false; self.music.open = false; self.cc.open = false; self.power.open = false; self.close_launcher(); }
                ok(J::obj_from([("game", J::Bool(open)), ("moves", J::Num(self.game.moves as f64))]))
            }
            Request::Lock => {
                self.lock.lock();
                ok(J::obj_from([("lock", J::Bool(true))]))
            }
            Request::Music(value) => {
                let action = value.as_deref().unwrap_or("open");
                let open = !matches!(action, "close" | "off" | "false");
                self.music.open = open;
                if open {
                    self.settings.open = false;
                    self.close_launcher();
                }
                ok(J::obj_from([("music", J::Bool(open))]))
            }
            Request::Search(value) => {
                let action = value.as_deref().unwrap_or("toggle");
                let open = if action == "toggle" {
                    !self.search_panel.open
                } else {
                    !matches!(action, "close" | "off" | "false")
                };
                if open {
                    self.open_search();
                } else {
                    self.search_panel.open = false;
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
            Request::WindowMode(mode) => match WindowMode::parse(mode) {
                Some(mode) => {
                    self.config.window_mode = mode;
                    self.wm.set_mode(mode);
                    self.wm
                        .arrange(Rect::new(0.0, 0.0, 1920.0, 1080.0), Arrange::default());
                    self.bars.clear();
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
            Request::Spawn(command) => (
                Reply::ok(J::obj_from([("spawn", J::s(command.clone()))])),
                Some(Action::Spawn(command.clone())),
            ),
            Request::Launcher(_) => {
                self.open_launcher();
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
        self.bars.clear();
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

fn dock_entry_indices(apps: &AppIndex, running: &[String], dock_widget: &WidgetSpec) -> Vec<usize> {
    // Dock shows pinned apps only (config `pinned = firefox,files,...` on
    // the dock widget), plus any running app that is not pinned yet — the
    // preview8 bug was showing the first 10 scanned apps at random.
    let pinned_raw = dock_widget.get("pinned").unwrap_or("");
    let pinned: Vec<String> = pinned_raw.split(',').map(|p| p.trim().to_ascii_lowercase()).filter(|p| !p.is_empty()).collect();
    let mut out: Vec<usize> = Vec::new();
    let matches_pin = |e: &crate::apps::AppEntry, pin: &str| -> bool {
        e.id.to_ascii_lowercase() == *pin
            || e.name.to_ascii_lowercase() == *pin
            || e.exec.to_ascii_lowercase().contains(pin)
            || e.name.to_ascii_lowercase().contains(pin)
    };
    if pinned.is_empty() {
        // No pin list configured: fall back to running apps only.
        for run in running {
            if let Some(i) = apps.entries.iter().position(|e| app_matches(&e.name, &e.exec, run)) {
                if !out.contains(&i) { out.push(i); }
            }
        }
        return out;
    }
    for pin in &pinned {
        if let Some(i) = apps.entries.iter().position(|e| matches_pin(e, pin)) {
            if !out.contains(&i) { out.push(i); }
        }
    }
    for run in running {
        if let Some(i) = apps.entries.iter().position(|e| app_matches(&e.name, &e.exec, run)) {
            if !out.contains(&i) { out.push(i); }
        }
    }
    out
}

fn paint_dock(
    rect: Rect,
    apps: &mut AppIndex,
    dock_widget: &WidgetSpec,
    icon_cache: &mut IconCache,
    env: &mut Env,
    theme: &Theme,
    scene: &mut Scene,
    hits: &mut Vec<Hit>,
    running: &[String],
    scale: f32,
    pointer: Option<(f32, f32)>,
    pressed_id: Option<&str>,
) {
    apps.ensure_scanned();
    let tile = (46.0 * scale).round();
    let gap = (8.0 * scale).round();
    let indices = dock_entry_indices(apps, running, dock_widget);
    let count = indices.len();
    let start_w = if count > 0 { (36.0 * scale).round() } else { tile };
    let leaf = (36.0 * scale * 0.9).round();
    let start_gap = if count > 0 { (10.0 * scale).round() } else { 0.0 };
    let apps_total = count as f32 * tile + (count as f32 - 1.0).max(0.0) * gap;
    let total = apps_total + start_w + start_gap;
    let mut x = rect.x + (rect.w - total) * 0.5;
    let y = rect.y + (rect.h - tile) * 0.5;
    let mac_radius = tile * 2.2;
    // Glitter `IconShape` base is surface1, not an accent wash: the accent
    // belongs to the open-app indicator, otherwise every pinned icon turns
    // mauve and the dock loses the Material look.
    let tile_bg = theme.roles.surface_variant.mix(theme.roles.primary, 0.10);
    let tile_fg = theme.roles.on_surface;

    for &entry_idx in &indices {
        let entry = &apps.entries[entry_idx];
        let area = Rect::new(x, y, tile, tile);
        let id = format!("app:{entry_idx}");
        let hovered = pointer.is_some_and(|(px, py)| area.contains(px, py));
        let pressed = pressed_id == Some(id.as_str()) && hovered;
        let mac = pointer
            .map(|(px, _)| {
                let cx = area.x + area.w * 0.5;
                let d = (px - cx).abs();
                (1.0 - (d / mac_radius)).clamp(0.0, 1.0)
            })
            .unwrap_or(0.0);
        let lift = 1.0 + mac * 0.28;
        let (sx, sy) = if pressed { (0.92, 0.88) } else { (lift, lift) };
        let cx = area.x + area.w * 0.5;
        let cy = area.y + area.h * 0.5;
        let draw = Rect::new(cx - tile * sx * 0.5, cy - tile * sy * 0.5, tile * sx, tile * sy);
        let this_bg = if hovered { tile_bg.mix(theme.roles.on_surface, 0.12) } else { tile_bg };
        scene.push_solid(draw, draw.w * 0.5, this_bg);
        let icon_img = icon_cache.get(&entry.icon);
        if let Some(img) = icon_img {
            let inner = draw.w * (28.0 / 46.0);
            let irect = Rect::new(cx - inner * 0.5, cy - inner * 0.5, inner, inner);
            scene.push_image(irect, irect.w * 0.5, img);
        } else {
            let kind = icons::app_glyph_kind(&entry.icon, &entry.name);
            icons::app_glyph(scene, env.text, draw, kind, tile_fg, env.icon_weight);
        }
        let is_running = running.iter().any(|a| app_matches(&entry.name, &entry.exec, a));
        if is_running {
            // Glitter Dock.qml: 9×4 accent dash 3px under the tile; a
            // minimised app would be a 5×5 dot, but the model has no
            // per-app minimised flag here, so open always draws the dash.
            let dot_w = 9.0 * scale;
            let dot_h = 4.0 * scale;
            scene.push_solid(Rect::new(area.x + (area.w - dot_w) * 0.5, area.bottom() + 3.0 * scale, dot_w, dot_h), 2.0 * scale, theme.roles.primary);
        }
        hits.push(Hit { id, rect: area, action: HitAction::App(entry_idx) });
        x += tile + gap;
    }

    // Start/launcher button goes LAST, after the pinned apps.
    if count > 0 { x += start_gap - gap; }
    let start_rect = Rect::new(x, y, start_w, tile);
    let hovered = pointer.is_some_and(|(px, py)| start_rect.contains(px, py));
    let pressed = pressed_id == Some("launcher") && hovered;
    let lift = if hovered { 1.08 } else { 1.0 };
    let (sx, sy) = if pressed { (0.94, 0.90) } else { (lift, lift) };
    let cx = start_rect.x + start_rect.w * 0.5;
    let cy = start_rect.y + start_rect.h * 0.5;
    let draw = Rect::new(cx - leaf * sx * 0.5, cy - leaf * sy * 0.5, leaf * sx, leaf * sy);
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
    for (index, app) in apps.entries.iter().enumerate() {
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
    let cols = 4usize;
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
        let rise = if animations {
            let delay = 0.120 + order as f32 * 0.030;
            let t = (elapsed - delay).clamp(0.0, 0.420) / 0.420;
            (1.0 - theme.ease_decel.eval(t)) * 40.0 * scale
        } else {
            0.0
        };
        let y = y0 + row as f32 * (card_h + label_h + gap_y) + rise;
        let card = Rect::new(x, y, card_w, card_h);
        hits.push(Hit {
            id: format!("start-folder:{}", category.label()),
            rect: Rect::new(x, y, card_w, card_h + label_h),
            action: HitAction::StartFolder(*slot),
        });
        let _ = card;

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
        let name = fit_line(text, category.label(), 1, 14.0 * scale, card_w + 8.0 * scale);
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
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_app_icon(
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
    icons::app_tile(scene, rect, bg, first_letter(&app.name), text, fg);
}

/// One category opened like Glitter's `cardWin`: a 640×480 glass card in the
/// middle of the screen, four columns of 66 px icons, paged in groups of 12.
#[allow(clippy::too_many_arguments)]
fn paint_start_folder(
    rect: Rect,
    launcher: &mut Launcher,
    slot: usize,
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
    scene.push_shadow_off(card, 10.0 * scale,
        (36.0 * scale).max(10.0),
        Color::BLACK.with_alpha(0.34),
        22.0 * scale,
    );
    scene.push_glass(card, (36.0 * scale).max(10.0), crate::panel_glass(theme, theme.roles.container, 0.96));

    let back = Rect::new(card.x + 22.0 * scale, card.y + 20.0 * scale, 38.0 * scale, 38.0 * scale);
    scene.push_solid(back, back.w * 0.5, theme.roles.surface.with_alpha(0.75));
    quads.clear();
    let cw = text.measure("<", 1, 19.0 * scale);
    text.layout("<", 1, 19.0 * scale, back.x + (back.w - cw) * 0.5, back.y + back.h * 0.5 + 7.0 * scale, theme.roles.on_surface, quads);
    scene.push_text(quads, Some(card));
    hits.push(Hit {
        id: "start-back".into(),
        rect: back,
        action: HitAction::StartBack,
    });

    quads.clear();
    text.layout(category.label(), 1, 21.0 * scale, back.right() + 14.0 * scale, card.y + 44.0 * scale, theme.roles.on_surface, quads);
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
        text.layout("No apps in this folder", 0, 13.0 * scale, card.x + margin, top + 20.0 * scale, theme.roles.on_surface_variant, quads);
        scene.push_text(quads, Some(card));
    }
    paint_start_pager(card, launcher.page, pages, theme, scene, hits, scale);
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
    let mut stack = vec![(root, 0u8)];
    let mut hits = Vec::new();
    while let Some((dir, depth)) = stack.pop() {
        if hits.len() >= 24 {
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
            if name.to_lowercase().contains(&needle) {
                hits.push((is_dir, entry.path().display().to_string()));
                if hits.len() >= 24 {
                    break;
                }
            }
            if is_dir && depth < 5 {
                let heavy = matches!(
                    name.as_str(),
                    "target" | "node_modules" | "build" | "dist" | "vendor" | "__pycache__"
                );
                if !heavy {
                    stack.push((entry.path(), depth + 1));
                }
            }
        }
    }
    // Folders first, then shortest paths (closest to the query).
    hits.sort_by_key(|(is_dir, path)| (!*is_dir, path.len()));
    hits.truncate(16);
    hits
}

fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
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

fn app_matches(name: &str, exec: &str, app_id: &str) -> bool {
    let id = app_id.to_ascii_lowercase();
    if id.is_empty() {
        return false;
    }
    let name_l = name.to_ascii_lowercase();
    let exec_l = exec.to_ascii_lowercase();
    name_l == id || exec_l.contains(&id) || id.contains(&name_l)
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
    match launcher.folder {
        Some(slot) => paint_start_folder(rect, launcher, slot, apps, icon_cache, theme, text, quads, scene, hits, scale),
        None => paint_start_categories(rect, launcher, apps, icon_cache, theme, text, quads, scene, hits, scale, animations),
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

fn paint_notifications(
    screen: Rect,
    top_inset: f32,
    notifications: &[Notification],
    corner: f32,
    theme: &Theme,
    text: &mut TextEngine,
    quads: &mut Vec<TextQuad>,
    scene: &mut Scene,
    hits: &mut Vec<Hit>,
    scale: f32,
    anchor: (f32, f32),
) {
    // Glitter Toast.qml: card 400 wide, minH 80, r26, shadow 18/8.
    // Anchored under the notifications widget: centred on the bell,
    // clamped so the card never leaves the screen.
    let _ = corner;
    let width = (400.0 * scale).min(screen.w * 0.86);
    let mut y = anchor.1.max(top_inset) + 8.0 * scale;
    let pad = 14.0 * scale;
    let card_x = (anchor.0 - width * 0.5)
        .clamp(screen.x + 8.0 * scale, (screen.right() - width - 8.0 * scale).max(screen.x));
    for (index, note) in notifications.iter().rev().take(4).enumerate() {
        let height = 80.0 * scale;
        let rect = Rect::new(card_x, y, width, height);
        scene.push_shadow_off(rect, 8.0 * scale,
            26.0 * scale,
            Color::BLACK.with_alpha(0.28),
            18.0 * scale,
        );
        scene.push_glass(rect, 26.0 * scale, theme.panel_glass(theme.roles.container, 0.96));
        quads.clear();
        text.layout(
            &note.title,
            2,
            13.5 * scale,
            rect.x + pad,
            rect.y + pad + 13.0 * scale,
            theme.roles.on_surface,
            quads,
        );
        let body = fit_line(text, &note.body, 0, 12.5 * scale, rect.w - pad * 2.0);
        text.layout(
            &body,
            0,
            12.5 * scale,
            rect.x + pad,
            rect.y + pad + 32.0 * scale,
            theme.roles.on_surface_variant,
            quads,
        );
        scene.push_text(quads, Some(rect));
        hits.push(Hit {
            id: format!("notif:{index}"),
            rect,
            action: HitAction::Notification(index),
        });
        y += height + 8.0 * scale;
    }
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
    scene.push_ring_corners(screen, Corners::uniform(0.0), screen, Corners::uniform(r), Color::BLACK);
}

fn paint_osd(
    screen: Rect,
    osd: &Osd,
    theme: &Theme,
    config: &Config,
    text: &mut TextEngine,
    quads: &mut Vec<TextQuad>,
    scene: &mut Scene,
    scale: f32,
    anchor: (f32, f32),
) {
    // Anchored under the notifications widget. No label/percent above the
    // slider: icon left, slider middle, percent (option) right — and the
    // padding is identical on all four sides of the card.
    let pad = 16.0 * scale;
    let show_percent = config.theme.osd_percent && osd.label.eq_ignore_ascii_case("volume");
    let icon_w = 24.0 * scale;
    let pct_w = if show_percent { 44.0 * scale } else { 0.0 };
    let gap = 12.0 * scale;
    let slider_w = (280.0 * scale).min(screen.w * 0.7);
    let width = pad * 2.0 + icon_w + gap + slider_w + if show_percent { gap + pct_w } else { 0.0 };
    let height = pad * 2.0 + 24.0 * scale;
    let x = (anchor.0 - width * 0.5).clamp(screen.x + 8.0 * scale, (screen.right() - width - 8.0 * scale).max(screen.x));
    let y = anchor.1 + 8.0 * scale;
    let rect = Rect::new(x, y, width, height);
    scene.push_glass(rect, 22.0 * scale, theme.panel_glass(theme.roles.container, 0.96));
    let cy = rect.y + rect.h * 0.5;
    let is_volume = osd.label.eq_ignore_ascii_case("volume");
    if is_volume {
        icons::volume(
            scene,
            text,
            Rect::new(rect.x + pad, cy - icon_w * 0.5, icon_w, icon_w),
            osd.value,
            theme.roles.on_surface,
            config.theme.icon_weight,
        );
    } else {
        // Caps lock etc.: the label itself sits left of the slider.
        quads.clear();
        let px = 13.0 * scale;
        let wtxt = text.measure(&osd.label, 1, px);
        text.layout(&osd.label, 1, px, rect.x + pad, cy + px * 0.35, theme.roles.on_surface, quads);
        scene.push_text(quads, Some(rect));
        let _ = wtxt;
    }
    let sx = rect.x + pad + icon_w + gap;
    let track = Rect::new(sx, cy - 12.0 * scale, slider_w, 24.0 * scale);
    crate::widgets::slider(scene, track, osd.value, theme, scale);
    if show_percent {
        quads.clear();
        let label = format!("{:.0}%", osd.value * 100.0);
        let px = 13.0 * scale;
        let wtxt = text.measure(&label, 1, px);
        let tx = rect.right() - pad - wtxt;
        text.layout(&label, 1, px, tx, cy + px * 0.35, theme.roles.on_surface_variant, quads);
        scene.push_text(quads, Some(rect));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shell() -> Shell {
        let mut config = Config::default();
        // Keep tests hermetic: no module probing of host hardware.
        config.modules.clear();
        Shell::new(config)
    }

    fn screen() -> Rect {
        Rect::new(0.0, 0.0, 1920.0, 1080.0)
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
    fn notifications_expire() {
        let mut s = shell();
        s.notify("Hello", "World");
        assert_eq!(s.notifications.len(), 1);
        let future = Instant::now() + Duration::from_secs(7);
        s.tick(future, 0.016);
        assert!(s.notifications.is_empty());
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
    fn dock_does_not_hide_on_an_empty_desktop() {
        let mut s = shell();
        s.layout("DP-1", screen());
        s.pointer_move(960.0, 500.0);
        let dock = s.bars.iter().find(|b| b.spec.role == Role::Dock).unwrap();
        assert!(!dock.hidden);
        assert_eq!(dock.hide_offset, 0.0);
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
}
