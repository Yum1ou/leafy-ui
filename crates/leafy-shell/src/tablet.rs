//! Tablet mode (Glitter103 `Tablet.qml`): bottom gesture pill + recents overlay.
//!
//! Thresholds from QML: swipe-up >55dp minimizes the focused window, hold
//! 450ms at >55dp (or a tap) opens recents, swipe >110dp on an empty desktop
//! opens the launcher. LeafyUI simplifies the desktop swipe zone to the
//! bottom 28% of the output (QML uses a separate 28%-height window).

use leafy_core::layout::Rect;
use leafy_core::state::WindowId;
use leafy_core::Color;
use leafy_render::{Scene, TextEngine, TextQuad};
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
}

#[derive(Clone, Debug)]
pub struct Gesture {
    pub start_y: f32,
    pub start_x: f32,
    pub at: Instant,
    pub held_open: bool,
}

impl Default for Tablet {
    fn default() -> Self { Self { recents_open: false, gesture: None, recent_anim: leafy_core::spring::SpringState::at(0.0), pill_anim: leafy_core::spring::SpringState::at(0.0) } }
}

impl Tablet {
    pub fn tick_anim(&mut self, dt: f32, animations: bool) {
        let spring = leafy_core::spring::Spring::token(leafy_core::spring::tokens::SPATIAL_DEFAULT);
        self.recent_anim.set_target(if self.recents_open { 1.0 } else { 0.0 });
        self.pill_anim.set_target(if self.gesture.is_some() { 1.0 } else { 0.0 });
        if animations {
            self.recent_anim.update(spring, dt);
            self.pill_anim.update(spring, dt);
        } else {
            self.recent_anim.reset_to(if self.recents_open { 1.0 } else { 0.0 });
            self.pill_anim.reset_to(if self.gesture.is_some() { 1.0 } else { 0.0 });
        }
    }
    pub fn recent_t(&self) -> f32 { self.recent_anim.position.clamp(0.0, 1.0) }
    pub fn pill_t(&self) -> f32 { self.pill_anim.position.clamp(0.0, 1.0) }
}

pub fn gesture_zone(screen: Rect, scale: f32) -> Rect {
    Rect::new(screen.x, screen.bottom() - 36.0 * scale, screen.w, 36.0 * scale)
}

/// Pill rect: 120x5 (160 while pressed), lift = clamp(start_y - y, 0, 40).
pub fn pill_rect(screen: Rect, scale: f32, pressed: bool, lift: f32) -> Rect {
    let w = if pressed { 160.0 } else { 120.0 } * scale;
    let h = 5.0 * scale;
    let lift = (lift * scale).clamp(0.0, 40.0 * scale);
    Rect::new(screen.x + (screen.w - w) * 0.5, screen.bottom() - h - 8.0 * scale - lift, w, h)
}

pub struct RecentCard { pub id: WindowId, pub card: Rect, pub close: Rect }

/// Recents cards: 210x280 r+6, spacing 16, centred row (wraps if needed).
pub fn recents_layout(screen: Rect, count: usize, scale: f32) -> Vec<Rect> {
    let cw = 210.0 * scale; let ch = 280.0 * scale; let gap = 16.0 * scale;
    if count == 0 { return Vec::new(); }
    let cols = (((screen.w - 32.0 * scale) / (cw + gap)).floor() as usize).max(1);
    let rows = (count + cols - 1) / cols;
    let total_h = rows as f32 * ch + (rows - 1) as f32 * gap;
    let y0 = screen.y + (screen.h - total_h) * 0.5;
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let col = i % cols; let row = i / cols;
        let in_row = if row == rows - 1 { count - row * cols } else { cols };
        let row_w = in_row as f32 * cw + (in_row - 1) as f32 * gap;
        let x0 = screen.x + (screen.w - row_w) * 0.5;
        out.push(Rect::new(x0 + col as f32 * (cw + gap), y0 + row as f32 * (ch + gap), cw, ch));
    }
    out
}

pub fn close_hit(card: Rect, scale: f32) -> Rect {
    // 32dp circle at top-right, 12dp margin, hitbox expanded by 4dp (QML).
    let s = 32.0 * scale; let m = 12.0 * scale;
    Rect::new(card.right() - m - s - 4.0 * scale, card.y + m - 4.0 * scale, s + 8.0 * scale, s + 8.0 * scale)
}

pub enum GestureOutcome { None, MinimizeFocused, OpenRecents, OpenLauncher }

impl Tablet {
    /// Feed pointer motion during a gesture. Returns an outcome when a
    /// threshold is crossed (hold handled in `tick_gesture`).
    pub fn on_move(&mut self, x: f32, y: f32, scale: f32, has_windows: bool) -> GestureOutcome {
        let Some(g) = &self.gesture else { return GestureOutcome::None };
        let dy = g.start_y - y; // up is positive
        let thr = SWIPE_DP * scale;
        if dy > thr && g.at.elapsed() >= Duration::from_millis(HOLD_MS) && !g.held_open {
            self.gesture.as_mut().unwrap().held_open = true;
            return GestureOutcome::OpenRecents;
        }
        let _ = (x, has_windows);
        GestureOutcome::None
    }

    /// Release outcome: tap=pill tap -> recents; swipe>55 -> minimize (or
    /// recents if hold already opened it, then just close gesture);
    /// swipe>110 with no windows -> launcher.
    pub fn on_release(&mut self, x: f32, y: f32, screen: Rect, scale: f32, has_windows: bool) -> GestureOutcome {
        let Some(g) = self.gesture.take() else { return GestureOutcome::None };
        let dy = g.start_y - y;
        if g.held_open { return GestureOutcome::None; }
        if !has_windows && dy > DESKTOP_SWIPE_DP * scale && y > screen.y + screen.h * 0.72 - 110.0 * scale {
            return GestureOutcome::OpenLauncher;
        }
        if dy > SWIPE_DP * scale { return GestureOutcome::MinimizeFocused; }
        // tap (small movement): recents (QML tap on pill)
        if dy.abs() < 12.0 * scale { return GestureOutcome::OpenRecents; }
        let _ = x;
        GestureOutcome::None
    }

    pub fn tick_gesture(&mut self, y: f32, scale: f32) -> GestureOutcome {
        let Some(g) = &self.gesture else { return GestureOutcome::None };
        let dy = g.start_y - y;
        if dy > SWIPE_DP * scale && g.at.elapsed() >= Duration::from_millis(HOLD_MS) && !g.held_open {
            self.gesture.as_mut().unwrap().held_open = true;
            return GestureOutcome::OpenRecents;
        }
        GestureOutcome::None
    }
}

pub fn paint_pill(scene: &mut Scene, screen: Rect, scale: f32, pressed: bool, lift: f32, col: Color) {
    paint_pill_t(scene, screen, scale, pressed, lift, col, if pressed { 1.0 } else { 0.0 });
}

pub fn paint_pill_t(scene: &mut Scene, screen: Rect, scale: f32, pressed: bool, lift: f32, col: Color, t: f32) {
    let t = t.clamp(0.0, 1.0);
    let r = pill_rect(screen, scale, pressed, lift);
    // Interpolate 120->160 width by spring t (QML pressed width springs).
    let w = (120.0 + 40.0 * t) * scale;
    let r2 = Rect::new(screen.x + (screen.w - w) * 0.5, r.y, w, r.h);
    let a = 0.55 + 0.40 * t;
    scene.push_solid(r2, r2.h * 0.5, col.with_alpha(a));
}

#[allow(clippy::too_many_arguments)]
pub fn paint_recents(scene: &mut Scene, screen: Rect, scale: f32, wins: &[(WindowId, String, String)], focused: Option<WindowId>, theme: &leafy_core::theme::Theme, text: &mut TextEngine, quads: &mut Vec<TextQuad>) {
    paint_recents_t(scene, screen, scale, wins, focused, theme, text, quads, 1.0);
}

#[allow(clippy::too_many_arguments)]
pub fn paint_recents_t(scene: &mut Scene, screen: Rect, scale: f32, wins: &[(WindowId, String, String)], focused: Option<WindowId>, theme: &leafy_core::theme::Theme, text: &mut TextEngine, quads: &mut Vec<TextQuad>, t: f32) {
    let t = t.clamp(0.0, 1.0);
    if t <= 0.001 { return; }
    // overlay crust @ .62 * t (fade-in), cards slide up + fade by t.
    scene.push_solid(screen, 0.0, theme.roles.surface_dim.with_alpha(0.62 * t));
    let cards = recents_layout(screen, wins.len(), scale);
    if wins.is_empty() {
        quads.clear();
        let msg = "Brak otwartych aplikacji";
        let px = 16.0 * scale;
        let w = text.measure(msg, 0, px);
        text.layout(msg, 0, px, screen.x + (screen.w - w) * 0.5, screen.y + screen.h * 0.5, theme.roles.on_surface, quads);
        scene.push_text(quads, Some(screen));
        return;
    }
    for (i, (id, _app, title)) in wins.iter().enumerate() {
        let base = cards[i];
        let card = Rect::new(base.x, base.y + (1.0 - t) * 36.0 * scale, base.w, base.h);
        let r = (theme.r(24.0) + 6.0) * scale;
        scene.push_shadow(Rect::new(card.x, card.y + 8.0 * scale, card.w, card.h), r, Color::BLACK.with_alpha(0.35), 24.0 * scale);
        scene.push_glass(card, r, theme.panel_glass(theme.roles.container_high, 0.88 * t));
        if focused == Some(*id) {
            // 2dp accent border as 4 thin rects (no stroke primitive)
            let t = 2.0 * scale; let c = theme.roles.primary;
            scene.push_solid(Rect::new(card.x, card.y, card.w, t), 0.0, c);
            scene.push_solid(Rect::new(card.x, card.bottom() - t, card.w, t), 0.0, c);
            scene.push_solid(Rect::new(card.x, card.y, t, card.h), 0.0, c);
            scene.push_solid(Rect::new(card.right() - t, card.y, t, card.h), 0.0, c);
        }
        // app glyph square 84 r28 centred upper area
        let g = 84.0 * scale;
        let grect = Rect::new(card.x + (card.w - g) * 0.5, card.y + 48.0 * scale, g, g);
        scene.push_solid(grect, 28.0 * scale, theme.roles.primary_container);
        // close X (two bars approximating X without rotation)
        let ch = close_hit(card, scale);
        scene.push_solid(Rect::new(ch.x + ch.w * 0.5 - 6.0 * scale, ch.y + ch.h * 0.5 - 1.0 * scale, 12.0 * scale, 2.0 * scale), 1.0 * scale, theme.roles.on_surface);
        scene.push_solid(Rect::new(ch.x + ch.w * 0.5 - 1.0 * scale, ch.y + ch.h * 0.5 - 6.0 * scale, 2.0 * scale, 12.0 * scale), 1.0 * scale, theme.roles.on_surface);
        // title 14px max 2 lines (single clipped line here; second line = app id fallback omitted)
        quads.clear();
        let px = 14.0 * scale;
        let label: String = title.chars().take(28).collect();
        let w = text.measure(&label, 1, px);
        let tx = card.x + ((card.w - w) * 0.5).max(4.0 * scale);
        text.layout(&label, 1, px, tx, card.y + 48.0 * scale + g + 28.0 * scale, theme.roles.on_surface, quads);
        scene.push_text(quads, Some(card));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn scr() -> Rect { Rect::new(0.0, 0.0, 1600.0, 900.0) }
    #[test]
    fn pill_dims_and_zone() {
        assert_eq!(gesture_zone(scr(), 1.0).h, 36.0);
        let p = pill_rect(scr(), 1.0, false, 0.0);
        assert!((p.w - 120.0).abs() < 0.01 && (p.h - 5.0).abs() < 0.01);
        assert!((pill_rect(scr(), 1.0, true, 0.0).w - 160.0).abs() < 0.01);
        assert!(pill_rect(scr(), 1.0, false, 999.0).y < p.y); // lift clamped upward
    }
    #[test]
    fn recents_centred_row() {
        let cards = recents_layout(scr(), 2, 1.0);
        assert_eq!(cards.len(), 2);
        assert!((cards[0].w - 210.0).abs() < 0.01 && (cards[0].h - 280.0).abs() < 0.01);
        assert!(cards[1].x > cards[0].right());
        assert!(recents_layout(scr(), 0, 1.0).is_empty());
    }
    #[test]
    fn swipe_release_minimizes_and_tap_opens() {
        let mut t = Tablet::default();
        t.gesture = Some(Gesture { start_y: 880.0, start_x: 800.0, at: Instant::now(), held_open: false });
        assert!(matches!(t.on_release(800.0, 800.0, scr(), 1.0, true), GestureOutcome::MinimizeFocused));
        let mut t2 = Tablet::default();
        t2.gesture = Some(Gesture { start_y: 880.0, start_x: 800.0, at: Instant::now(), held_open: false });
        assert!(matches!(t2.on_release(800.0, 878.0, scr(), 1.0, true), GestureOutcome::OpenRecents));
    }
}
