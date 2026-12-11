//! Power/session menu panel (real actions, no fake lock).
//!
//! "Lock" is only shown as unavailable when there is no lock screen wired
//! (Leafy has no session-lock/PAM UI yet). Other actions call system tools.

use leafy_core::layout::Rect;
use leafy_core::theme::Theme;
use leafy_core::Color;
use leafy_render::{Scene, TextEngine, TextQuad};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PowerHit {
    Action(PowerAction),
    Close,
    Outside,
    Chrome,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PowerAction {
    Lock,
    Logout,
    Reboot,
    Shutdown,
}

impl PowerAction {
    pub fn label(self) -> &'static str {
        match self {
            PowerAction::Lock => "Lock",
            PowerAction::Logout => "Log out",
            PowerAction::Reboot => "Restart",
            PowerAction::Shutdown => "Shut down",
        }
    }
    pub fn command(self) -> &'static str {
        match self {
            // No Leafy lock screen yet; compositor maps this to a truthful notice.
            PowerAction::Lock => "",
            PowerAction::Logout => "loginctl terminate-user \"$USER\"",
            PowerAction::Reboot => "systemctl reboot",
            PowerAction::Shutdown => "systemctl poweroff",
        }
    }
    pub fn dangerous(self) -> bool {
        matches!(self, PowerAction::Reboot | PowerAction::Shutdown)
    }
}

const ACTIONS: &[PowerAction] = &[
    PowerAction::Lock,
    PowerAction::Logout,
    PowerAction::Reboot,
    PowerAction::Shutdown,
];

#[derive(Default)]
pub struct PowerPanel {
    pub open: bool,
    /// First click on a dangerous action primes it; second click executes.
    pub armed: Option<PowerAction>,
}

pub struct Layout {
    pub panel: Rect,
    pub close: Rect,
    pub rows: Vec<(PowerAction, Rect)>,
}

pub fn layout_for(screen: Rect, scale: f32) -> Layout {
    let w = (320.0 * scale).min(screen.w * 0.9);
    let pad = 16.0 * scale;
    let header = 44.0 * scale;
    let row_h = 44.0 * scale;
    let gap = 8.0 * scale;
    let h = header + pad + ACTIONS.len() as f32 * row_h + (ACTIONS.len() as f32 - 1.0) * gap + pad;
    let panel = Rect::new(
        screen.right() - w - 12.0 * scale,
        screen.y + 52.0 * scale,
        w,
        h,
    );
    let close = Rect::new(panel.right() - 36.0 * scale, panel.y + 10.0 * scale, 26.0 * scale, 26.0 * scale);
    let mut rows = Vec::new();
    for (i, action) in ACTIONS.iter().enumerate() {
        let y = panel.y + header + i as f32 * (row_h + gap);
        rows.push((*action, Rect::new(panel.x + pad, y, panel.w - pad * 2.0, row_h)));
    }
    Layout { panel, close, rows }
}

pub fn hit(layout: &Layout, x: f32, y: f32) -> PowerHit {
    if !layout.panel.contains(x, y) {
        return PowerHit::Outside;
    }
    if layout.close.contains(x, y) {
        return PowerHit::Close;
    }
    for (action, rect) in &layout.rows {
        if rect.contains(x, y) {
            return PowerHit::Action(*action);
        }
    }
    PowerHit::Chrome
}

#[allow(clippy::too_many_arguments)]
pub fn paint(
    panel: &PowerPanel,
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
    let layout = layout_for(screen, scale);
    let rect = layout.panel;
    let corner = (24.0 * scale).max(10.0);
    scene.push_shadow(Rect::new(rect.x, rect.y + 8.0 * scale, rect.w, rect.h), corner, Color::BLACK.with_alpha(0.28), 18.0 * scale);
    scene.push_glass(rect, corner, crate::panel_glass(theme, theme.roles.container_high, 0.88));

    quads.clear();
    text.layout("Power", 1, 14.0 * scale, rect.x + 16.0 * scale, rect.y + 28.0 * scale, theme.roles.on_surface, quads);
    scene.push_text(quads, Some(rect));
    scene.push_solid(layout.close, layout.close.h * 0.5, theme.roles.container_low.with_alpha(0.8));
    quads.clear();
    text.layout("x", 1, 12.0 * scale, layout.close.x + 9.0 * scale, layout.close.y + 17.0 * scale, theme.roles.on_surface, quads);
    scene.push_text(quads, Some(rect));

    for (action, row) in &layout.rows {
        let danger = action.dangerous();
        let is_armed2 = panel.armed == Some(*action);
        let bg = if is_armed2 { theme.roles.error.with_alpha(0.28) } else if danger { theme.roles.error.with_alpha(0.10) } else { theme.roles.container_low.with_alpha(0.75) };
        scene.push_solid(*row, 12.0 * scale, bg);
        quads.clear();
        let fg = if danger { theme.roles.error } else { theme.roles.on_surface };
        let is_armed = panel.armed == Some(*action);
        let label = if is_armed { "Tap again to confirm" } else { action.label() };
        text.layout(label, 0, 12.5 * scale, row.x + 14.0 * scale, row.y + row.h * 0.5 + 4.5 * scale, fg, quads);
        // Sub-label for lock (honest).
        if *action == PowerAction::Lock {
            let hint = "not available yet";
            let hw = text.measure(hint, 0, 10.0 * scale);
            text.layout(hint, 0, 10.0 * scale, row.right() - hw - 12.0 * scale, row.y + row.h * 0.5 + 4.0 * scale, theme.roles.on_surface_variant, quads);
        }
        scene.push_text(quads, Some(*row));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dangerous_needs_arm() {
        assert!(PowerAction::Reboot.dangerous() && PowerAction::Shutdown.dangerous());
        assert!(!PowerAction::Logout.dangerous() && !PowerAction::Lock.dangerous());
    }
    #[test]
    fn layout_hits_actions() {
        let screen = Rect::new(0.0, 0.0, 1600.0, 900.0);
        let l = layout_for(screen, 1.0);
        assert_eq!(hit(&l, 1.0, 1.0), PowerHit::Outside);
        let (action, rect) = l.rows[0];
        assert_eq!(hit(&l, rect.x + 4.0, rect.y + 4.0), PowerHit::Action(action));
    }
}
