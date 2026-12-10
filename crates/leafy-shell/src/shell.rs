//! The shell: layout, painting, input and control handling.
//!
//! One `Shell` owns every piece of desktop state. The compositor calls
//! `tick`, `layout` per output, `draw` per frame and forwards pointer events.
//! All painting goes into a reused `Scene`; all live data comes from the lazy
//! module registry.

use crate::apps::{self, AppIndex};
use crate::datetime::DateTime;
use crate::fonts;
use crate::icons;
use crate::music;
use crate::settings;
use crate::sources;
use crate::widgets::{self, Env};
use leafy_core::color::{Color, Mode, Variant};
use leafy_core::config::Config;
use leafy_core::glass::Glass;
use leafy_core::ipc::{Reply, Request};
use leafy_core::json::J;
use leafy_core::layout::{self, Align, BarSpec, Edge, Length, Rect, ResolvedBar, Size, WidgetSpec};
use leafy_core::modules::Registry;
use leafy_core::spring::{tokens, Spring, SpringState};
use leafy_core::state::{Arrange, WindowMode, Wm};
use leafy_core::theme::{Density, Theme};
use leafy_render::{Scene, TextEngine, TextQuad};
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
    App(usize),
    Workspace(u8),
    ShowDesktop,
    Notification(usize),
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
}

impl Default for Launcher {
    fn default() -> Self {
        Self {
            open: false,
            query: String::new(),
            results: Vec::new(),
            open_spring: SpringState::at(0.0),
            closed_at: None,
        }
    }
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
    pub hits: Vec<Hit>,
    pub launcher: Launcher,
    pub settings: settings::SettingsPanel,
    pub music: music::MusicPanel,
    /// Latest MPRIS state, refreshed by the compositor.
    pub media: leafy_core::media::Media,
    pub notifications: Vec<Notification>,
    pub osd: Option<Osd>,
    /// Cached local time, refreshed at most once per second.
    pub dt: DateTime,
    pub fonts: fonts::Loaded,
    pub pointer: Option<(f32, f32)>,
    /// Last output rect passed to `draw`, used by overlay hit testing.
    pub screen: Rect,
    /// Resolved solar-clock light/dark decision for `mode = auto`.
    pub auto_light: bool,
    started: Instant,
    last_clock_tick: Instant,
    subscribed: Vec<&'static str>,
}

/// Resolve the theme for the current light/dark decision. `auto_light` is the
/// solar-clock answer used only when the config says `mode = auto`.
fn theme_for_mode(config: &Config, auto_light: bool) -> Theme {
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
    let mut theme = Theme::from_seed(config.theme.seed, mode, config.theme.variant());
    theme.density = Density::new(config.theme.ui_scale);
    theme.glass_alpha = config.glass.opacity;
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
        let theme = theme_for_mode(&config, auto_light);
        let mut text = TextEngine::new(1024);
        let fonts = fonts::load_defaults(&mut text);
        let mut modules = Registry::new(16 * 1024 * 1024);
        for module in &config.modules {
            if module.enabled {
                sources::register(&mut modules, module, &module.kind);
            }
        }
        let mut wm = Wm::new(4);
        wm.animations = config.theme.animations;
        Self {
            config,
            theme,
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
            dt,
            fonts,
            pointer: None,
            screen: Rect::new(0.0, 0.0, 1920.0, 1080.0),
            auto_light,
            started: Instant::now(),
            last_clock_tick: Instant::now() - Duration::from_secs(2),
            subscribed: Vec::new(),
        }
    }

    pub fn reload(&mut self) {
        self.config.apply_widget_props();
        self.theme = theme_for_mode(&self.config, self.auto_light);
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
        self.theme = theme_for_mode(&self.config, self.auto_light);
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
            battery,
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
        };
        let dock_width = if spec.widgets().any(|w| w.kind == "dock") {
            let tile = (spec.thickness * 0.72).max(8.0);
            let count = self.apps.len().min(10) as f32;
            let gaps = (count - 1.0).max(0.0) * tile * 0.18;
            count * tile + gaps + 24.0 * scale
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

    pub fn tick(&mut self, now: Instant, dt: f32) {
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
                self.theme = theme_for_mode(&self.config, want_light);
            }
        }

        self.modules.poll(now);
        self.modules.collect(now);

        // Release the app index a minute after the launcher closes; it is by
        // far the largest allocation in the shell.
        if !self.launcher.open {
            if let Some(closed) = self.launcher.closed_at {
                if now.saturating_duration_since(closed) >= Duration::from_secs(60) {
                    self.apps.clear();
                    self.launcher.results.clear();
                    self.launcher.closed_at = None;
                }
            }
        }
        let target = if self.launcher.open { 1.0 } else { 0.0 };
        self.launcher.open_spring.set_target(target);
        self.launcher
            .open_spring
            .update(Spring::token(tokens::SPATIAL_FAST), dt);
        // Window open/close/minimize springs. The compositor reads the result
        // through `Window::transform`; no per-window timers exist.
        self.wm.animations = self.config.theme.animations;
        if self.config.theme.animations {
            self.wm.animate(dt);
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
            if !bar.hover {
                let rect = bar.drawn_rect();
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
        }
    }

    /// True while anything on screen is changing continuously: a spring in
    /// flight, a playing media progress bar, or a transient overlay that is
    /// about to expire. The compositor uses this to pace frames — animating
    /// keeps the fast cadence, an idle desktop drops to a slow one instead
    /// of repainting at 125 Hz forever.
    pub fn is_animating(&self) -> bool {
        if self.launcher.open_spring.is_moving() {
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
        false
    }

    pub fn pointer_move(&mut self, x: f32, y: f32) {
        self.pointer = Some((x, y));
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
            media,
            notifications,
            osd,
            ..
        } = self;
        let scale = theme.density.scale;
        let glass_cfg = config.glass;
        let time = self.started.elapsed().as_secs_f32();
        let _ = &self.started;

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

            // Glitter-style segmentation: paint one glass pill per
            // visible zone (start/center/end) instead of one full-width
            // slab. This gives the "floating segments" look.
            let mut tint_glass = glass_cfg;
            tint_glass.tint = [
                theme.roles.container.r,
                theme.roles.container.g,
                theme.roles.container.b,
            ];
            let vertical = bar.spec.edge.is_vertical();
            let mut zones: Vec<(Align, Rect)> = Vec::new();
            for placed in &bar.resolved.placements {
                if placed.kind == "separator" || placed.kind == "dock" {
                    continue;
                }
                let mut wrect = placed.rect;
                wrect.x += offset_x;
                wrect.y += offset_y;
                if let Some((_, zr)) = zones.iter_mut().find(|(a, _)| *a == placed.align) {
                    let x = zr.x.min(wrect.x);
                    let y = zr.y.min(wrect.y);
                    let r = zr.right().max(wrect.right());
                    let b = zr.bottom().max(wrect.bottom());
                    *zr = Rect::new(x, y, r - x, b - y);
                } else {
                    zones.push((placed.align, wrect));
                }
            }
            let paint_surface = |scene: &mut Scene, zn: Rect| {
                scene.push_shadow(
                    Rect::new(zn.x - 2.0 * scale, zn.y + 2.0 * scale, zn.w + 4.0 * scale, zn.h + 4.0 * scale),
                    radius,
                    Color::BLACK.with_alpha(0.18),
                    (14.0 * scale).max(4.0),
                );
                match bar.spec.glass.as_str() {
                    "none" => scene.push_solid(zn, radius, theme.roles.container_high.with_alpha(0.96)),
                    "solid" => scene.push_solid(zn, radius, theme.roles.container_high),
                    _ => scene.push_glass(zn, radius, tint_glass),
                }
                if !bar.spec.background.is_empty() {
                    if let Some(c) = Color::from_hex(&bar.spec.background) {
                        scene.push_solid(zn, radius, c);
                    }
                }
            };
            // A bar that only hosts a dock (or is empty) keeps one surface.
            let has_dock_only = !bar.resolved.placements.is_empty()
                && bar.resolved.placements.iter().all(|p| p.kind == "dock" || p.kind == "separator");
            if zones.is_empty() || has_dock_only {
                paint_surface(scene, rect);
            } else {
                let pad = (4.0 * scale).max(2.0);
                for (_, zr) in &zones {
                    let pill = if vertical {
                        Rect::new(zr.x - pad * 0.5, zr.y - pad, zr.w + pad, zr.h + pad * 2.0)
                    } else {
                        Rect::new(zr.x - pad, zr.y - pad * 0.5, zr.w + pad * 2.0, zr.h + pad)
                    };
                    let pill = Rect::new(
                        pill.x.max(rect.x),
                        pill.y.max(rect.y),
                        pill.w.min(rect.w),
                        pill.h.min(rect.h),
                    );
                    paint_surface(scene, pill);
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
                        paint_dock(wrect, apps, &mut env, theme, scene, hits, &running, scale);
                    }
                    _ => {
                        widgets::draw(&widget.kind, widget, wrect, &mut env, scene);
                    }
                }

                let action = match widget.kind.as_str() {
                    "launcher" => Some(HitAction::Launcher),
                    "power" => Some(HitAction::Power),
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

        // Launcher overlay.
        if launcher.open || launcher.open_spring.position > 0.01 {
            let progress = launcher.open_spring.position.clamp(0.0, 1.0);
            let width = (560.0 * scale).min(screen.w * 0.8);
            let height = (420.0 * scale).min(screen.h * 0.7);
            let y = screen.y + (screen.h - height) * 0.5 - (1.0 - progress) * 24.0 * scale;
            let rect = Rect::new(screen.x + (screen.w - width) * 0.5, y, width, height);
            let corner = (config.theme.radius * 1.6 * scale).max(8.0);
            scene.push_shadow(
                Rect::new(rect.x, rect.y + 8.0 * scale, rect.w, rect.h),
                corner,
                Color::BLACK.with_alpha(0.35 * progress),
                32.0 * scale,
            );
            let mut glass = glass_cfg;
            glass.opacity *= progress;
            glass.tint = [
                theme.roles.container_high.r,
                theme.roles.container_high.g,
                theme.roles.container_high.b,
            ];
            // Optional motion-blur trail: two translucent ghosts driven by
            // spring velocity. Costs nothing when the sheet is at rest.
            if config.motion_blur > 0.01 && config.theme.animations {
                let velocity = launcher.open_spring.velocity;
                if velocity.abs() > 25.0 {
                    for step in 1..=2 {
                        let offset = (velocity * 0.0022 * step as f32 * config.motion_blur)
                            .clamp(-12.0, 12.0);
                        let mut ghost = glass;
                        ghost.opacity = (glass.opacity * 0.12 / step as f32).min(0.10);
                        scene.push_glass(
                            Rect::new(rect.x, rect.y - offset, rect.w, rect.h),
                            corner,
                            ghost,
                        );
                    }
                }
            }
            scene.push_glass(rect, corner, glass);
            paint_launcher(rect, launcher, apps, theme, text, quads, scene, hits, scale);
        }

        let top_inset = bars
            .iter()
            .filter(|b| (monitor.is_empty() || b.monitor == monitor) && b.spec.edge == Edge::Top)
            .map(|b| b.drawn_rect().bottom())
            .fold(screen.y, f32::max);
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
        );
        if let Some(osd) = osd {
            paint_osd(screen, osd, theme, text, quads, scene, scale);
        }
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
        );
    }

    pub fn open_music(&mut self) {
        self.music.open = true;
        self.settings.open = false;
        self.close_launcher();
    }

    pub fn open_settings(&mut self) {
        self.settings.open = true;
        self.music.open = false;
        self.settings.section = settings::Section::Appearance;
        self.settings.selected = 0;
        self.close_launcher();
    }

    /// Keyboard entry point. Shared by every backend so the settings window and
    /// the launcher behave identically on DRM and nested.
    pub fn key(&mut self, keysym: u32, pressed: bool) -> Key {
        if !pressed {
            return Key::Unhandled;
        }
        const ESCAPE: u32 = 0xff1b;
        const RETURN: u32 = 0xff0d;
        const KP_ENTER: u32 = 0xff8d;
        const SPACE: u32 = 0x0020;
        const TAB: u32 = 0xff09;
        const BACKSPACE: u32 = 0xff08;
        const UP: u32 = 0xff52;
        const DOWN: u32 = 0xff54;
        const LEFT: u32 = 0xff51;
        const RIGHT: u32 = 0xff53;
        const HOME: u32 = 0xff50;
        const END: u32 = 0xff57;

        if self.music.open {
            return match keysym {
                ESCAPE => {
                    self.music.open = false;
                    Key::Handled
                }
                SPACE => Key::Run(Action::Spawn("playerctl play-pause".into())),
                LEFT => Key::Run(Action::Spawn("playerctl previous".into())),
                RIGHT => Key::Run(Action::Spawn("playerctl next".into())),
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
                    self.close_launcher();
                    Key::Run(Action::CloseLauncher)
                }
                BACKSPACE => {
                    self.launcher.query.pop();
                    self.refresh_launcher();
                    Key::Handled
                }
                RETURN | KP_ENTER => {
                    let first = self.launcher.results.first().copied();
                    let Some(index) = first else {
                        return Key::Handled;
                    };
                    let Some(entry) = self.apps.entries.get(index) else {
                        return Key::Handled;
                    };
                    let cmd = apps::launch_command(entry, "foot");
                    self.close_launcher();
                    Key::Run(Action::Spawn(cmd))
                }
                _ => {
                    // Printable ASCII only: no compose table, but search over
                    // application names does not need one.
                    if (0x20..0x7f).contains(&keysym) {
                        self.launcher.query.push(keysym as u8 as char);
                        self.refresh_launcher();
                        Key::Handled
                    } else {
                        Key::Unhandled
                    }
                }
            }
        } else {
            Key::Unhandled
        }
    }

    /// Rebuild everything derived from config after a settings change, then
    /// persist. Writing a ~2 KB file on a click is cheaper than a debounce
    /// timer and guarantees the change survives a crash.
    fn settings_changed(&mut self) {
        self.config.apply_widget_props();
        self.config.glass.squircle = 2.0 + self.config.theme.smoothing.clamp(0.0, 1.0) * 3.0;
        self.theme = theme_for_mode(&self.config, self.auto_light);
        self.wm.set_mode(self.config.window_mode);
        self.wm.animations = self.config.theme.animations;
        self.bars.clear();
        let _ = self.config.save(&leafy_core::paths::config_file());
    }

    /// Resolve a click. Returns the compositor-side action, if any.
    pub fn click(&mut self, x: f32, y: f32) -> Option<Action> {
        if self.music.open {
            let layout = music::layout_for(self.screen, self.theme.density.scale);
            let command = match music::hit(&layout, x, y) {
                music::MusicHit::Close => {
                    self.music.open = false;
                    return None;
                }
                music::MusicHit::Previous => Some("playerctl previous"),
                music::MusicHit::PlayPause => Some("playerctl play-pause"),
                music::MusicHit::Next => Some("playerctl next"),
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
                    if settings::adjust(&mut self.config, kind, delta) {
                        self.settings_changed();
                    }
                }
                settings::Hit::Reset => {
                    settings::reset_section(&mut self.config, self.settings.section);
                    self.settings_changed();
                }
                settings::Hit::Done | settings::Hit::Outside => self.settings.open = false,
                settings::Hit::Chrome => {}
            }
            return None;
        }
        if self.launcher.open {
            if let Some(hit) = self.hits.iter().find(|h| h.rect.contains(x, y)).cloned() {
                if let HitAction::App(index) = hit.action {
                    let entry = self.apps.entries.get(index)?;
                    let cmd = apps::launch_command(entry, "foot");
                    self.close_launcher();
                    return Some(Action::Spawn(cmd));
                }
                if let HitAction::Notification(n) = hit.action {
                    self.notifications.remove(n);
                    return None;
                }
                if let HitAction::Launcher = hit.action {
                    self.close_launcher();
                    return Some(Action::CloseLauncher);
                }
            }
            // Clicking outside closes the sheet.
            self.close_launcher();
            return Some(Action::CloseLauncher);
        }

        let hit = self.hits.iter().find(|h| h.rect.contains(x, y)).cloned()?;
        match hit.action {
            HitAction::Launcher => {
                self.open_launcher();
                Some(Action::ToggleLauncher)
            }
            HitAction::Power => Some(Action::PowerMenu),
            HitAction::App(index) => {
                let entry = self.apps.entries.get(index)?;
                Some(Action::Spawn(apps::launch_command(entry, "foot")))
            }
            HitAction::Workspace(ws) => {
                self.wm.switch_workspace(ws);
                Some(Action::Workspace(ws))
            }
            HitAction::ShowDesktop => None,
            HitAction::Notification(index) => {
                self.notifications.remove(index);
                None
            }
        }
    }

    pub fn open_launcher(&mut self) {
        self.launcher.open = true;
        self.launcher.closed_at = None;
        self.apps.ensure_scanned();
        self.refresh_launcher();
        self.launcher.open_spring.set_target(1.0);
    }

    pub fn close_launcher(&mut self) {
        if self.launcher.open {
            self.launcher.open = false;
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

    pub fn refresh_launcher(&mut self) {
        self.apps.ensure_scanned();
        let mut results = std::mem::take(&mut self.launcher.results);
        self.apps.search(&self.launcher.query, 8, &mut results);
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
                        self.theme = theme_for_mode(&self.config, self.auto_light);
                        ok(J::obj_from([("mode", J::s(mode.clone()))]))
                    }
                    None => (Reply::error("mode must be light, dark or auto"), None),
                }
            }
            Request::ThemeVariant(variant) => {
                self.config.theme.expressive = variant != "standard";
                self.theme = theme_for_mode(&self.config, self.auto_light);
                ok(J::obj_from([("variant", J::s(variant.clone()))]))
            }
            Request::ThemeDynamic(enabled) => {
                self.config.theme.dynamic = *enabled;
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

fn paint_dock(
    rect: Rect,
    apps: &mut AppIndex,
    env: &mut Env,
    theme: &Theme,
    scene: &mut Scene,
    hits: &mut Vec<Hit>,
    running: &[String],
    scale: f32,
) {
    apps.ensure_scanned();
    let tile = (rect.h * 0.70).max(8.0);
    let gap = (tile * 0.22).max(4.0 * scale);
    let count = apps.len().min(10);
    let total = count as f32 * tile + (count as f32 - 1.0).max(0.0) * gap;
    let mut x = rect.x + (rect.w - total) * 0.5;
    let y = rect.y + (rect.h - tile) * 0.5 - (2.0 * scale);
    // Glitter iconBg = mix(surface1, accent, 0.22), iconFg = mix(accent,text,0.12)
    let tile_bg = theme.roles.container_high.mix(theme.roles.primary, 0.22);
    let tile_fg = theme.roles.primary.mix(theme.roles.on_surface, 0.12);
    for i in 0..count {
        let entry = &apps.entries[i];
        let area = Rect::new(x, y, tile, tile);
        icons::app_tile(scene, area, tile_bg, first_letter(&entry.name), env.text, tile_fg);
        // Running indicator (Glitter: small accent pill under the tile).
        let is_running = running.iter().any(|a| app_matches(&entry.name, &entry.exec, a));
        if is_running {
            let dot_w = 10.0 * scale;
            let dot_h = 4.0 * scale;
            scene.push_solid(
                Rect::new(area.x + (area.w - dot_w) * 0.5, area.bottom() + 4.0 * scale, dot_w, dot_h),
                dot_h * 0.5,
                theme.roles.primary,
            );
        }
        hits.push(Hit {
            id: format!("app:{i}"),
            rect: area,
            action: HitAction::App(i),
        });
        x += tile + gap;
    }
}

fn first_letter(name: &str) -> char {
    name.chars().find(|c| c.is_alphanumeric()).unwrap_or('?')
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
    theme: &Theme,
    text: &mut TextEngine,
    quads: &mut Vec<TextQuad>,
    scene: &mut Scene,
    hits: &mut Vec<Hit>,
    scale: f32,
) {
    let pad = 20.0 * scale;
    let search_h = 48.0 * scale;
    let query_px = 16.0 * scale;
    let baseline = rect.y + pad + search_h * 0.5 + query_px * 0.35;
    let query = if launcher.query.is_empty() {
        "Search apps…"
    } else {
        launcher.query.as_str()
    };
    let color = if launcher.query.is_empty() {
        theme.roles.on_surface_variant
    } else {
        theme.roles.on_surface
    };
    quads.clear();
    text.layout(query, 0, query_px, rect.x + pad, baseline, color, quads);
    scene.push_text(quads, Some(rect));
    hits.push(Hit {
        id: "search".into(),
        rect: Rect::new(rect.x, rect.y, rect.w, pad + search_h),
        action: HitAction::Launcher,
    });

    let row_h = 40.0 * scale;
    let mut y = rect.y + pad + search_h + 8.0 * scale;
    for (row, index) in launcher.results.iter().enumerate() {
        let Some(app) = apps.entries.get(*index) else {
            continue;
        };
        if y + row_h > rect.bottom() - pad {
            break;
        }
        let row_rect = Rect::new(rect.x + pad * 0.5, y, rect.w - pad, row_h);
        if row == 0 {
            scene.push_solid(row_rect, 12.0 * scale, theme.roles.primary.with_alpha(0.16));
        }
        let name_px = 14.0 * scale;
        quads.clear();
        text.layout(
            &app.name,
            1,
            name_px,
            row_rect.x + row_h,
            row_rect.y + row_h * 0.5 + name_px * 0.35,
            theme.roles.on_surface,
            quads,
        );
        scene.push_text(quads, Some(rect));
        hits.push(Hit {
            id: format!("app-row:{index}"),
            rect: row_rect,
            action: HitAction::App(*index),
        });
        y += row_h + 4.0 * scale;
    }
    if launcher.results.is_empty() {
        quads.clear();
        text.layout(
            "No matches",
            0,
            13.0 * scale,
            rect.x + pad,
            y + row_h * 0.6,
            theme.roles.on_surface_variant,
            quads,
        );
        scene.push_text(quads, Some(rect));
    }
}

/// Single-line fit with an ellipsis, used for notification bodies and titles
/// whose source text (a client app) can be arbitrarily long.
fn fit_line(text: &TextEngine, value: &str, font: u8, px: f32, max_width: f32) -> String {
    if text.measure(value, font, px) <= max_width {
        return value.to_string();
    }
    let mut out = String::new();
    let mut best = "…".to_string();
    for word in value.split_whitespace() {
        let candidate = if out.is_empty() {
            word.to_string()
        } else {
            format!("{out} {word}")
        };
        if text.measure(&format!("{candidate}…"), font, px) > max_width {
            break;
        }
        out = candidate;
        best = format!("{out}…");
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
) {
    let width = (340.0 * scale).min(screen.w * 0.8);
    let mut y = (screen.y + 12.0 * scale).max(top_inset + 8.0 * scale);
    let pad = 14.0 * scale;
    for (index, note) in notifications.iter().rev().take(4).enumerate() {
        let height = 72.0 * scale;
        let rect = Rect::new(screen.right() - width - 12.0 * scale, y, width, height);
        scene.push_shadow(
            Rect::new(rect.x, rect.y + 2.0, rect.w, rect.h),
            18.0 * scale,
            Color::BLACK.with_alpha(0.28),
            18.0 * scale,
        );
        scene.push_glass(rect, corner, Glass::default());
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

fn paint_osd(
    screen: Rect,
    osd: &Osd,
    theme: &Theme,
    text: &mut TextEngine,
    quads: &mut Vec<TextQuad>,
    scene: &mut Scene,
    scale: f32,
) {
    let width = (280.0 * scale).min(screen.w * 0.7);
    let height = 64.0 * scale;
    let rect = Rect::new(
        screen.x + (screen.w - width) * 0.5,
        screen.y + screen.h - height - 80.0 * scale,
        width,
        height,
    );
    scene.push_glass(rect, 22.0 * scale, Glass::default());
    let track = Rect::new(
        rect.x + 18.0 * scale,
        rect.bottom() - 18.0 * scale,
        rect.w - 36.0 * scale,
        5.0 * scale,
    );
    scene.push_solid(
        track,
        2.5 * scale,
        theme.roles.surface_variant.with_alpha(0.6),
    );
    scene.push_solid(
        Rect::new(track.x, track.y, track.w * osd.value, track.h),
        2.5 * scale,
        theme.roles.primary,
    );
    quads.clear();
    text.layout(
        &osd.label,
        1,
        13.0 * scale,
        rect.x + 18.0 * scale,
        rect.y + 26.0 * scale,
        theme.roles.on_surface,
        quads,
    );
    text.layout(
        &format!("{:.0}%", osd.value * 100.0),
        1,
        13.0 * scale,
        rect.right() - 60.0 * scale,
        rect.y + 26.0 * scale,
        theme.roles.on_surface_variant,
        quads,
    );
    scene.push_text(quads, Some(rect));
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
        assert!(top.resolved.widget("launcher").is_some());
        assert_eq!(top.drawn_rect().y, 6.0);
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
        let before = s.theme.roles.primary;
        let (reply, _) = s.handle(&Request::parse("theme seed #ff5500").unwrap());
        assert!(reply.ok);
        assert_ne!(s.theme.roles.primary, before);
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
}
