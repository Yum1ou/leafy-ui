//! Tablet mode (Glitter103 `Tablet.qml`): bottom gesture pill + recents overlay.
//!
//! Thresholds from QML: swipe-up >55dp minimizes the focused window, hold
//! 450ms at >55dp (or a tap) opens recents, swipe >110dp on an empty desktop
//! opens the launcher. LeafyUI simplifies the desktop swipe zone to the
//! bottom 28% of the output (QML uses a separate 28%-height window).

use leafy_core::layout::Rect;
use leafy_core::state::WindowId;
use leafy_core::Color;
use leafy_render::{Scene, TextEngine};
use std::time::{Instant, Duration};

pub const HOLD_MS: u64 = 450;
pub const SWIPE_DP: f32 = 55.0;
pub const DESKTOP_SWIPE_DP: f32 = 110.0;

#[derive(Clone, Debug)]
pub struct Tablet {
    pub recents_open: bool,
    /// Active bottom-bar gesture (press in bottom 36dp zone).
    pub gesture: Option<Gesture>,
    /// 0 closed -> 1 open spring for recents overlay.
    pub recent_anim: leafy_core::spring::SpringState,
    /// Pill press amount 0 idle -> 1 pressed (drives 120->160px + opacity).
    pub pill_anim: leafy_core::spring::SpringState,
    /// A maximized or fullscreen window is on screen (set by the shell).
    pub covered: bool,
    /// Status bar and handle strip background: 0 transparent over the
    /// wallpaper, 1 the app's surface colour.
    pub status_anim: leafy_core::spring::SpringState,
    /// A finger swiping in from a side edge (Android back).
    pub back: Option<BackSwipe>,
    /// The back arrow after the finger left: committed (shrinks and fades)
    /// or cancelled (slides back into the edge), with its progress 0..1.
    pub back_exit: Option<(BackSwipe, bool, f32)>,
    /// A press on the status bar that may become a pull-down.
    pub shade_pull: Option<(f32, f32)>,
    /// A press on the home screen wallpaper that may become a swipe up.
    pub home_swipe: Option<(f32, f32)>,
    /// The transient taskbar is up; when it was last touched or shown.
    pub taskbar_open: bool,
    pub taskbar_at: Option<Instant>,
    pub taskbar_anim: leafy_core::spring::SpringState,
    /// Where the next app window goes (from the app menu): split with the
    /// current app, or into a bubble. Expires after `PLACE_TIMEOUT`.
    pub pending_place: Option<(Placement, std::time::Instant)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Placement {
    Split,
    Bubble,
}

/// A slow app still lands where it was asked to go; later windows do not.
pub const PLACE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(20);
/// Swipe up on the home screen this far to open all apps.
pub const HOME_SWIPE_DP: f32 = 48.0;

/// How far the status bar is pulled before the shade opens.
pub const SHADE_PULL_DP: f32 = 24.0;

/// Android edge back gesture (SystemUI `EdgeBackGestureHandler` and
/// `BackPanelController`). AOSP leaves the edge width to the device
/// (`config_backGestureInset` 0dp); Pixels use about 18dp.
pub const BACK_EDGE_DP: f32 = 18.0;
/// Inward drag that arms the arrow (the panel reaches its active size).
pub const BACK_TRIGGER_DP: f32 = 48.0;
/// Pulling back this far below the trigger disarms it again
/// (`navigation_edge_action_deactivation_drag_threshold`).
pub const BACK_DISARM_DP: f32 = 32.0;
/// Exit animation length (committed or cancelled).
pub const BACK_EXIT_S: f32 = 0.18;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BackSwipe {
    /// From the left edge (else the right one).
    pub left: bool,
    pub start: (f32, f32),
    pub pos: (f32, f32),
    pub armed: bool,
    /// Smoothed 0 (pre-threshold) → 1 (active) shape mix.
    pub active_t: f32,
}

impl BackSwipe {
    pub fn new(left: bool, x: f32, y: f32) -> Self {
        Self { left, start: (x, y), pos: (x, y), armed: false, active_t: 0.0 }
    }

    /// Inward drag in dp.
    pub fn drag(&self, scale: f32) -> f32 {
        let dx = self.pos.0 - self.start.0;
        (if self.left { dx } else { -dx }).max(0.0) / scale.max(0.01)
    }

    pub fn update(&mut self, x: f32, y: f32, scale: f32) {
        self.pos = (x, y);
        let d = self.drag(scale);
        if !self.armed && d >= BACK_TRIGGER_DP {
            self.armed = true;
        } else if self.armed && d < BACK_TRIGGER_DP - BACK_DISARM_DP {
            self.armed = false;
        }
    }
}

/// The two side strips the back gesture starts in, between the status bar
/// and the handle strip.
pub fn back_zones(screen: Rect, scale: f32, top: f32) -> [Rect; 2] {
    let w = BACK_EDGE_DP * scale;
    let bottom = screen.bottom() - nav_height(scale);
    let h = (bottom - top).max(0.0);
    [Rect::new(screen.x, top, w, h), Rect::new(screen.right() - w, top, w, h)]
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t.clamp(0.0, 1.0)
}

/// Back panel geometry for a swipe: (background rect, edge-side radius,
/// far-side radius, arrow box, arrow alpha). The AOSP states: entry 0×48 dp
/// at 4dp, pre-threshold 51×46 dp (corners 16 / 20), active 48×48 dp at 14dp
/// (corners 24), arrow 4dp thick; the panel follows the finger's height but
/// stays 64dp below the top.
pub fn back_panel(b: &BackSwipe, screen: Rect, scale: f32) -> (Rect, f32, f32, Rect, f32) {
    let d = b.drag(scale);
    let pre = (d / BACK_TRIGGER_DP).clamp(0.0, 1.0);
    let a = b.active_t.clamp(0.0, 1.0);
    let w = lerp(lerp(0.0, 51.0, pre), 48.0, a);
    let h = lerp(lerp(48.0, 46.0, pre), 48.0, a);
    let margin = lerp(4.0, 14.0, a);
    let edge_r = lerp(lerp(6.0, 16.0, pre), 24.0, a);
    let far_r = lerp(lerp(6.0, 20.0, pre), 24.0, a);
    let arrow_len = lerp(lerp(8.6, 8.0, pre), 6.4, a);
    let arrow_h = lerp(lerp(5.0, 5.6, pre), 7.2, a);
    let arrow_alpha = lerp(0.0, 1.0, pre);
    let cy = b.pos.1.max(screen.y + 64.0 * scale);
    let (w, h, margin) = (w * scale, h * scale, margin * scale);
    let x = if b.left { screen.x + margin } else { screen.right() - margin - w };
    let bg = Rect::new(x, cy - h * 0.5, w, h);
    let aw = arrow_len * 2.0 * scale;
    let ah = arrow_h * 2.0 * scale;
    let arrow = Rect::new(bg.x + (bg.w - aw) * 0.5, cy - ah * 0.5, aw, ah);
    (bg, edge_r * scale, far_r * scale, arrow, arrow_alpha)
}

/// Paint the back arrow (live swipe or exit animation).
pub fn paint_back(scene: &mut Scene, text: &mut TextEngine, tablet: &Tablet, screen: Rect, scale: f32, theme: &leafy_core::theme::Theme) {
    let (b, exit) = match (&tablet.back, &tablet.back_exit) {
        (Some(b), _) => (*b, None),
        (None, Some((b, committed, t))) => (*b, Some((*committed, *t))),
        _ => return,
    };
    let (mut bg, edge_r, far_r, mut arrow, arrow_alpha) = back_panel(&b, screen, scale);
    let mut alpha = 1.0;
    if let Some((committed, t)) = exit {
        let t = t.clamp(0.0, 1.0);
        if committed {
            // `navigation_edge_committed_scale` 0.85, alpha 0.
            let k = lerp(1.0, 0.85, t);
            let (cx, cy) = (bg.x + bg.w * 0.5, bg.y + bg.h * 0.5);
            bg = Rect::new(cx - bg.w * k * 0.5, cy - bg.h * k * 0.5, bg.w * k, bg.h * k);
            arrow = Rect::new(cx - arrow.w * k * 0.5, cy - arrow.h * k * 0.5, arrow.w * k, arrow.h * k);
            alpha = 1.0 - t;
        } else {
            // Cancelled: the panel narrows back into the edge.
            let w = bg.w * (1.0 - t);
            if b.left {
                bg.w = w;
            } else {
                bg.x = bg.right() - w;
                bg.w = w;
            }
            alpha = 1.0 - t;
        }
    }
    if bg.w < 0.5 || alpha <= 0.01 {
        return;
    }
    let corners = if b.left {
        leafy_render::Corners { tl: edge_r, bl: edge_r, tr: far_r, br: far_r }
    } else {
        leafy_render::Corners { tl: far_r, bl: far_r, tr: edge_r, br: edge_r }
    };
    let r = |v: f32| v.min(bg.h * 0.5).min(bg.w * 0.5);
    let corners = leafy_render::Corners { tl: r(corners.tl), tr: r(corners.tr), br: r(corners.br), bl: r(corners.bl) };
    scene.push_solid_corners(bg, corners, theme.roles.primary_container.with_alpha(alpha));
    let a = arrow_alpha * alpha;
    if a > 0.01 && bg.w > arrow.w * 0.6 {
        // Left panel: "<" (Material chevron_left); the right one mirrored.
        let ch = if b.left { crate::iconfont::mat::CHEVRON_LEFT } else { crate::iconfont::material(crate::iconfont::glyph::CARET_RIGHT).unwrap_or('\u{e5cc}') };
        crate::iconfont::draw_mat(scene, text, arrow, ch, true, theme.roles.on_primary_container.with_alpha(a));
    }
}

/// Height of the strip the gesture handle lives in (Launcher3
/// `transient_taskbar_stashed_height`: 32dp), kept free of windows.
pub const NAV_DP: f32 = 32.0;

/// The strip's height and the handle's size as set, dp (from the config
/// each tick, like `iconfont::set_style`).
static LOOK: std::sync::Mutex<(f32, f32, f32)> = std::sync::Mutex::new((NAV_DP, HANDLE_W, HANDLE_H));

fn look() -> (f32, f32, f32) {
    *LOOK.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn set_look(t: &leafy_core::config::ThemeConfig) {
    *LOOK.lock().unwrap_or_else(|e| e.into_inner()) = (t.nav_height, t.handle_width, t.handle_height);
}

pub fn nav_height(scale: f32) -> f32 {
    (look().0 * scale).round()
}

/// The handle's colour; on a strip of a chosen colour one that is seen.
pub fn handle_color(t: &leafy_core::config::ThemeConfig, theme: &leafy_core::theme::Theme, on_strip: bool) -> Color {
    if let Some(c) = crate::widgets::named_color(&t.handle_color, theme) {
        return c;
    }
    match nav_color(t, theme).filter(|_| on_strip) {
        Some(c) if c.luminance() > 0.35 => Color::rgba(0, 0, 0, 0x99),
        Some(_) => Color::WHITE,
        None => single_tone(theme),
    }
}

pub fn nav_color(t: &leafy_core::config::ThemeConfig, theme: &leafy_core::theme::Theme) -> Option<Color> {
    crate::widgets::named_color(&t.nav_color, theme)
}

#[derive(Clone, Debug)]
pub struct Gesture {
    pub start_y: f32,
    pub start_x: f32,
    pub at: Instant,
    pub held_open: bool,
    /// Last finger position and when it was there.
    pub last: (f32, f32, Instant),
    /// Smoothed finger speed, dp/ms (`f32::MAX` before the first sample).
    pub speed: f32,
    /// Since when the finger has been slower than a pause.
    pub slow_since: Option<Instant>,
}

impl Default for Tablet {
    fn default() -> Self {
        Self {
            recents_open: false,
            gesture: None,
            recent_anim: leafy_core::spring::SpringState::at(0.0),
            pill_anim: leafy_core::spring::SpringState::at(0.0),
            covered: false,
            status_anim: leafy_core::spring::SpringState::at(0.0),
            back: None,
            back_exit: None,
            shade_pull: None,
            home_swipe: None,
            taskbar_open: false,
            taskbar_at: None,
            taskbar_anim: leafy_core::spring::SpringState::at(0.0),
            pending_place: None,
        }
    }
}

impl Tablet {
    pub fn tick_anim(&mut self, dt: f32, animations: bool) {
        let spring = leafy_core::spring::Spring::token(leafy_core::spring::tokens::SPATIAL_DEFAULT);
        self.recent_anim.set_target(if self.recents_open { 1.0 } else { 0.0 });
        self.pill_anim.set_target(if self.gesture.is_some() { 1.0 } else { 0.0 });
        self.taskbar_anim.set_target(if self.taskbar_open { 1.0 } else { 0.0 });
        // Back arrow: pre-threshold ↔ active shape, then the exit.
        if let Some(b) = self.back.as_mut() {
            let target = if b.armed { 1.0 } else { 0.0 };
            if animations {
                let k = 1.0 - (-dt * 22.0).exp();
                b.active_t += (target - b.active_t) * k;
            } else {
                b.active_t = target;
            }
        }
        if let Some((_, _, t)) = self.back_exit.as_mut() {
            *t += if animations { dt / BACK_EXIT_S } else { 1.0 };
            if *t >= 1.0 {
                self.back_exit = None;
            }
        }
        let covered = if self.covered { 1.0 } else { 0.0 };
        self.status_anim.set_target(covered);
        if animations {
            self.recent_anim.update(spring, dt);
            self.pill_anim.update(spring, dt);
            self.taskbar_anim.update(spring, dt);
            // Colour change: the M3 effects spring, no overshoot.
            self.status_anim.update(leafy_core::spring::Spring::token(leafy_core::spring::tokens::EFFECTS_DEFAULT), dt);
        } else {
            self.recent_anim.reset_to(if self.recents_open { 1.0 } else { 0.0 });
            self.pill_anim.reset_to(if self.gesture.is_some() { 1.0 } else { 0.0 });
            self.taskbar_anim.reset_to(if self.taskbar_open { 1.0 } else { 0.0 });
            self.status_anim.reset_to(covered);
        }
    }

    pub fn status_fill(&self) -> f32 {
        self.status_anim.position.clamp(0.0, 1.0)
    }

    pub fn is_moving(&self) -> bool {
        self.recent_anim.is_moving()
            || self.pill_anim.is_moving()
            || self.taskbar_anim.is_moving()
            || self.status_anim.is_moving()
            || self.back.is_some()
            || self.back_exit.is_some()
    }

    /// The finger that swiped in from an edge left the screen. Returns
    /// whether back was triggered.
    pub fn end_back(&mut self) -> bool {
        let Some(b) = self.back.take() else { return false };
        self.back_exit = Some((b, b.armed, 0.0));
        b.armed
    }
    pub fn recent_t(&self) -> f32 { self.recent_anim.position.clamp(0.0, 1.0) }
    pub fn pill_t(&self) -> f32 { self.pill_anim.position.clamp(0.0, 1.0) }
}

pub fn gesture_zone(screen: Rect, scale: f32) -> Rect {
    // However thin the strip, the swipe can still be started.
    let h = nav_height(scale).max((12.0 * scale).round());
    Rect::new(screen.x, screen.bottom() - h, screen.w, h)
}

/// Launcher3 tablet handle (`taskbar_stashed_handle_width/height`): 220×4dp,
/// fully round, centred in the 32dp strip. Touched it grows by SystemUI's
/// `navigation_home_handle_additional_width/height_for_animation` (20dp ×
/// 4dp) and follows the finger up by at most 40dp.
pub const HANDLE_W: f32 = 220.0;
pub const HANDLE_H: f32 = 4.0;
pub const HANDLE_GROW_W: f32 = 20.0;
pub const HANDLE_GROW_H: f32 = 4.0;

/// Handle rect at press amount `t` (0 idle, 1 touched) and finger lift.
pub fn handle_rect(screen: Rect, scale: f32, t: f32, lift: f32) -> Rect {
    let t = t.clamp(0.0, 1.0);
    let (_, w, h) = look();
    let w = ((w + HANDLE_GROW_W * t) * scale).min(screen.w * 0.9);
    let h = (h + HANDLE_GROW_H * t) * scale;
    let lift = lift.clamp(0.0, 40.0 * scale);
    let strip = nav_height(scale);
    let cy = screen.bottom() - (strip * 0.5).max(h * 0.5 + 2.0 * scale) - lift;
    Rect::new(screen.x + (screen.w - w) * 0.5, cy - h * 0.5, w, h)
}

pub fn pill_rect(screen: Rect, scale: f32, pressed: bool, lift: f32) -> Rect {
    handle_rect(screen, scale, if pressed { 1.0 } else { 0.0 }, lift * scale)
}

pub struct RecentCard { pub id: WindowId, pub card: Rect, pub close: Rect }

/// Recents cards: 210x280 r+6, spacing 16, centred row (wraps if needed).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GestureOutcome {
    None,
    /// Swipe up and let go: every app goes away (Android home).
    Home,
    /// Swipe up and pause: overview.
    OpenRecents,
    /// Swipe up on an empty desktop: the app drawer.
    OpenLauncher,
    /// A short swipe up over an app: the transient taskbar stays up.
    Taskbar,
    /// Swipe along the handle: `true` = to the previous app (rightwards),
    /// `false` = back to the next one.
    QuickSwitch(bool),
}

/// Quickstep thresholds (AOSP Launcher3 `MotionPauseDetector`, quick switch):
/// a pause is slower than 0.15 dp/ms for `PAUSE_MS`; a quick switch moves at
/// least `SWITCH_DP` along the bar and mostly sideways.
pub const PAUSE_SPEED_DP_MS: f32 = 0.15;
pub const PAUSE_MS: u64 = 120;
pub const SWITCH_DP: f32 = 48.0;
/// Launcher3 `taskbar_app_window_threshold`: past this lift the gesture is
/// about the app (home, recents), below it only shows the taskbar.
pub const HOME_DP: f32 = 88.0;
/// A flick up this fast goes home from as low as the taskbar threshold.
pub const HOME_FLING_DP_MS: f32 = 1.0;

impl Gesture {
    pub fn new(x: f32, y: f32, at: Instant) -> Self {
        Self { start_y: y, start_x: x, at, held_open: false, last: (x, y, at), speed: f32::MAX, slow_since: None }
    }

    /// Finger moved: track its speed (dp/ms, smoothed) and when it slowed.
    fn sample(&mut self, x: f32, y: f32, now: Instant, scale: f32) {
        let (lx, ly, lt) = self.last;
        let ms = now.saturating_duration_since(lt).as_secs_f32() * 1000.0;
        if ms <= 0.5 {
            self.last = (x, y, lt);
            return;
        }
        // The lift arrives where the last move was: not a stop.
        if (x - lx).abs() < 0.01 && (y - ly).abs() < 0.01 && ms < 40.0 {
            return;
        }
        let dist = ((x - lx).powi(2) + (y - ly).powi(2)).sqrt() / scale.max(0.01);
        let v = dist / ms;
        self.speed = if self.speed == f32::MAX { v } else { self.speed * 0.5 + v * 0.5 };
        if self.speed < PAUSE_SPEED_DP_MS {
            self.slow_since.get_or_insert(now);
        } else {
            self.slow_since = None;
        }
        self.last = (x, y, now);
    }

    fn lifted(&self, scale: f32) -> f32 {
        (self.start_y - self.last.1) / scale.max(0.01)
    }

    fn paused(&self, now: Instant) -> bool {
        self.slow_since.map_or(false, |t| now.saturating_duration_since(t) >= Duration::from_millis(PAUSE_MS))
    }
}

impl Tablet {
    /// Feed finger motion during a gesture. Returns `OpenRecents` once the
    /// finger is lifted past the threshold and pauses there.
    pub fn on_move(&mut self, x: f32, y: f32, now: Instant, scale: f32) -> GestureOutcome {
        let Some(g) = self.gesture.as_mut() else { return GestureOutcome::None };
        g.sample(x, y, now, scale);
        self.tick_gesture(now, scale)
    }

    /// How far the finger on the handle has lifted, dp.
    pub fn gesture_lift(&self, scale: f32) -> Option<f32> {
        self.gesture.as_ref().map(|g| g.lifted(scale))
    }

    pub fn show_taskbar(&mut self, now: Instant) {
        self.taskbar_open = true;
        self.taskbar_at = Some(now);
    }

    pub fn hide_taskbar(&mut self) {
        self.taskbar_open = false;
        self.taskbar_at = None;
    }

    pub fn taskbar_t(&self) -> f32 {
        self.taskbar_anim.position.clamp(0.0, 1.0)
    }

    /// The finger may rest without motion events: check the pause by time.
    pub fn tick_gesture(&mut self, now: Instant, scale: f32) -> GestureOutcome {
        let Some(g) = self.gesture.as_mut() else { return GestureOutcome::None };
        if g.held_open || g.lifted(scale) <= HOME_DP {
            return GestureOutcome::None;
        }
        // No motion event for a while is a pause too.
        let idle = now.saturating_duration_since(g.last.2) >= Duration::from_millis(PAUSE_MS);
        if g.paused(now) || idle {
            g.held_open = true;
            return GestureOutcome::OpenRecents;
        }
        GestureOutcome::None
    }

    /// The finger left the screen.
    pub fn on_release(&mut self, x: f32, y: f32, now: Instant, scale: f32, has_windows: bool) -> GestureOutcome {
        let Some(mut g) = self.gesture.take() else { return GestureOutcome::None };
        g.sample(x, y, now, scale);
        if g.held_open {
            return GestureOutcome::None;
        }
        let dx = (x - g.start_x) / scale.max(0.01);
        let up = g.lifted(scale);
        if dx.abs() >= SWITCH_DP && dx.abs() > up.abs() * 2.0 {
            return GestureOutcome::QuickSwitch(dx > 0.0);
        }
        let flick = up > crate::taskbar::SHOW_DP && g.speed != f32::MAX && g.speed >= HOME_FLING_DP_MS;
        if !has_windows && up > DESKTOP_SWIPE_DP {
            return GestureOutcome::OpenLauncher;
        }
        if has_windows && (up > HOME_DP || flick) {
            return GestureOutcome::Home;
        }
        if has_windows && up >= crate::taskbar::SHOW_DP {
            return GestureOutcome::Taskbar;
        }
        GestureOutcome::None
    }
}

pub fn paint_pill(scene: &mut Scene, screen: Rect, scale: f32, pressed: bool, lift: f32, col: Color) {
    paint_pill_t(scene, screen, scale, pressed, lift, col, if pressed { 1.0 } else { 0.0 });
}

pub fn paint_pill_t(scene: &mut Scene, screen: Rect, scale: f32, pressed: bool, lift: f32, col: Color, t: f32) {
    let _ = pressed;
    let r = handle_rect(screen, scale, t, lift);
    scene.push_solid(r, r.h * 0.5, col);
}

/// The strip under the handle: the app's surface colour while one is full
/// screen (like a non edge-to-edge Android app), transparent otherwise.
pub fn paint_strip(scene: &mut Scene, screen: Rect, scale: f32, fill: Color, t: f32) {
    if t <= 0.002 {
        return;
    }
    let h = nav_height(scale);
    scene.push_solid(Rect::new(screen.x, screen.bottom() - h, screen.w, h), 0.0, fill.with_alpha(t * fill.a as f32 / 255.0));
}

/// SystemUI single-tone colour of the handle and the status icons.
pub fn single_tone(theme: &leafy_core::theme::Theme) -> Color {
    if theme.mode == leafy_core::color::Mode::Dark {
        Color::WHITE
    } else {
        Color::rgba(0, 0, 0, 0x99)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn scr() -> Rect { Rect::new(0.0, 0.0, 1600.0, 900.0) }
    #[test]
    fn handle_matches_launcher3_and_sits_in_its_strip() {
        assert_eq!(gesture_zone(scr(), 1.0).h, 32.0);
        let p = handle_rect(scr(), 1.0, 0.0, 0.0);
        assert!((p.w - 220.0).abs() < 0.01 && (p.h - 4.0).abs() < 0.01, "{p:?}");
        assert!(((p.y + p.h * 0.5) - (900.0 - 16.0)).abs() < 0.01, "centred in the strip: {p:?}");
        let touched = handle_rect(scr(), 1.0, 1.0, 0.0);
        assert!((touched.w - 240.0).abs() < 0.01 && (touched.h - 8.0).abs() < 0.01);
        let lifted = handle_rect(scr(), 1.0, 0.0, 999.0);
        assert!((p.y - lifted.y - 40.0).abs() < 0.01, "lift is capped at 40dp");
        assert_eq!(handle_rect(scr(), 2.0, 0.0, 0.0).w, 440.0);
    }
    /// A finger that moves from (x0,y0) in `steps` events `ms` apart.
    fn swipe(t: &mut Tablet, t0: Instant, from: (f32, f32), to: (f32, f32), steps: u32, ms: u64) -> (Instant, Vec<GestureOutcome>) {
        t.gesture = Some(Gesture::new(from.0, from.1, t0));
        let mut out = Vec::new();
        let mut now = t0;
        for i in 1..=steps {
            now = t0 + Duration::from_millis(ms * i as u64);
            let k = i as f32 / steps as f32;
            let r = t.on_move(from.0 + (to.0 - from.0) * k, from.1 + (to.1 - from.1) * k, now, 1.0);
            out.push(r);
        }
        (now, out)
    }

    #[test]
    fn a_quick_swipe_up_goes_home_and_a_tap_does_nothing() {
        let t0 = Instant::now();
        let mut t = Tablet::default();
        let (now, during) = swipe(&mut t, t0, (800.0, 885.0), (800.0, 700.0), 10, 8);
        assert!(during.iter().all(|o| *o == GestureOutcome::None), "no pause: {during:?}");
        assert_eq!(t.on_release(800.0, 700.0, now, 1.0, true), GestureOutcome::Home);
        // Android: tapping the handle does nothing.
        let mut t = Tablet::default();
        t.gesture = Some(Gesture::new(800.0, 885.0, t0));
        assert_eq!(t.on_release(800.0, 884.0, t0 + Duration::from_millis(80), 1.0, true), GestureOutcome::None);
        // No apps: a long swipe opens the drawer, a short one nothing.
        let mut t = Tablet::default();
        let (now, _) = swipe(&mut t, t0, (800.0, 885.0), (800.0, 700.0), 10, 8);
        assert_eq!(t.on_release(800.0, 700.0, now, 1.0, false), GestureOutcome::OpenLauncher);
    }

    #[test]
    fn a_short_swipe_raises_the_taskbar_and_a_flick_still_goes_home() {
        let t0 = Instant::now();
        // 60dp, slowly (8ms per 6dp ≈ 0.75 dp/ms), then held 30 ms: taskbar.
        let mut t = Tablet::default();
        let (now, _) = swipe(&mut t, t0, (800.0, 885.0), (800.0, 825.0), 10, 8);
        assert!(t.gesture_lift(1.0).unwrap() >= crate::taskbar::SHOW_DP);
        assert_eq!(t.on_release(800.0, 825.0, now + Duration::from_millis(30), 1.0, true), GestureOutcome::Taskbar);
        // The same 60dp as a flick (2 ms per step): home.
        let mut t = Tablet::default();
        let (now, _) = swipe(&mut t, t0, (800.0, 885.0), (800.0, 825.0), 10, 2);
        assert_eq!(t.on_release(800.0, 825.0, now, 1.0, true), GestureOutcome::Home);
        // Under 40dp: nothing.
        let mut t = Tablet::default();
        let (now, _) = swipe(&mut t, t0, (800.0, 885.0), (800.0, 860.0), 5, 20);
        assert_eq!(t.on_release(800.0, 860.0, now, 1.0, true), GestureOutcome::None);
        // Past `taskbar_app_window_threshold` (88dp), slowly: home.
        let mut t = Tablet::default();
        let (now, _) = swipe(&mut t, t0, (800.0, 885.0), (800.0, 785.0), 10, 8);
        assert_eq!(t.on_release(800.0, 785.0, now, 1.0, true), GestureOutcome::Home);
    }

    #[test]
    fn swipe_up_and_pause_opens_recents_once() {
        let t0 = Instant::now();
        let mut t = Tablet::default();
        let (now, _) = swipe(&mut t, t0, (800.0, 885.0), (800.0, 760.0), 10, 10);
        // The finger rests: no motion events, only frames.
        assert_eq!(t.tick_gesture(now + Duration::from_millis(60), 1.0), GestureOutcome::None);
        assert_eq!(t.tick_gesture(now + Duration::from_millis(130), 1.0), GestureOutcome::OpenRecents);
        assert_eq!(t.tick_gesture(now + Duration::from_millis(200), 1.0), GestureOutcome::None, "once");
        assert_eq!(t.on_release(800.0, 760.0, now + Duration::from_millis(300), 1.0, true), GestureOutcome::None, "recents stay");
        // A pause below the threshold is not recents.
        let mut t = Tablet::default();
        let (now, _) = swipe(&mut t, t0, (800.0, 885.0), (800.0, 860.0), 5, 10);
        assert_eq!(t.tick_gesture(now + Duration::from_millis(400), 1.0), GestureOutcome::None);
    }

    #[test]
    fn the_back_arrow_arms_past_the_threshold_and_disarms_when_pulled_back() {
        let mut b = BackSwipe::new(true, 2.0, 400.0);
        b.update(30.0, 402.0, 1.0);
        assert!(!b.armed);
        b.update(52.0, 405.0, 1.0);
        assert!(b.armed, "48dp in");
        b.update(40.0, 405.0, 1.0);
        assert!(b.armed, "hysteresis: still armed 10dp under the trigger");
        b.update(15.0, 405.0, 1.0);
        assert!(!b.armed, "pulled back 32dp under it");
        // From the right edge the drag counts leftwards.
        let mut r = BackSwipe::new(false, 1598.0, 400.0);
        r.update(1540.0, 400.0, 1.0);
        assert!(r.armed);
        let mut t = Tablet::default();
        t.back = Some(r);
        assert!(t.end_back());
        assert!(t.back.is_none() && matches!(t.back_exit, Some((_, true, _))));
        for _ in 0..30 {
            t.tick_anim(1.0 / 60.0, true);
        }
        assert!(t.back_exit.is_none(), "exit animation ends");
    }

    #[test]
    fn the_back_panel_follows_aosp_states() {
        let screen = scr();
        let mut b = BackSwipe::new(true, 0.0, 30.0);
        let (bg, ..) = back_panel(&b, screen, 1.0);
        assert_eq!(bg.w, 0.0, "entry: no width yet");
        assert!((bg.y + bg.h * 0.5 - 64.0).abs() < 0.01, "kept 64dp below the top");
        b.update(24.0, 300.0, 1.0);
        let (bg, edge, far, _, alpha) = back_panel(&b, screen, 1.0);
        assert!((bg.w - 25.5).abs() < 0.01 && (bg.x - 4.0).abs() < 0.01, "{bg:?}");
        assert!(far > edge && alpha > 0.4);
        b.update(60.0, 300.0, 1.0);
        b.active_t = 1.0;
        let (bg, edge, far, ..) = back_panel(&b, screen, 1.0);
        assert_eq!((bg.x, bg.w, bg.h, edge, far), (14.0, 48.0, 48.0, 24.0, 24.0));
        let zones = back_zones(screen, 1.0, 24.0);
        assert_eq!(zones[0], Rect::new(0.0, 24.0, 18.0, 900.0 - 32.0 - 24.0));
        assert_eq!(zones[1].x, 1600.0 - 18.0);
    }

    #[test]
    fn sliding_along_the_handle_switches_apps() {
        let t0 = Instant::now();
        let mut t = Tablet::default();
        let (now, _) = swipe(&mut t, t0, (800.0, 885.0), (920.0, 870.0), 8, 8);
        assert_eq!(t.on_release(920.0, 870.0, now, 1.0, true), GestureOutcome::QuickSwitch(true));
        let mut t = Tablet::default();
        let (now, _) = swipe(&mut t, t0, (800.0, 885.0), (690.0, 880.0), 8, 8);
        assert_eq!(t.on_release(690.0, 880.0, now, 1.0, true), GestureOutcome::QuickSwitch(false));
    }
}
