//! Power/session menu panel: lock (the shell's own PAM lock screen), sleep,
//! log out (ends the LeafyUI session), restart and shut down. Restart and
//! shut down need a second press. The commands work with systemd and with
//! elogind (Artix, Void, Gentoo): elogind's `loginctl` has the power verbs,
//! systemd's does not, so `systemctl` is the fallback.

use leafy_core::layout::Rect;
use leafy_core::theme::Theme;
use leafy_core::Color;
use leafy_render::{Scene, TextEngine, TextQuad};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PowerHit {
    Action(PowerAction),
    Outside,
    Chrome,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PowerAction {
    Lock,
    Suspend,
    Logout,
    Reboot,
    Shutdown,
}

impl PowerAction {
    pub fn label(self) -> &'static str {
        match self {
            PowerAction::Lock => "Lock",
            PowerAction::Suspend => "Sleep",
            PowerAction::Logout => "Log out",
            PowerAction::Reboot => "Restart",
            PowerAction::Shutdown => "Shut down",
        }
    }
    /// Lower-case words search matches the action by, English and Polish.
    pub fn keywords(self) -> &'static [&'static str] {
        match self {
            PowerAction::Lock => &["lock", "lock screen", "zablokuj", "blokada"],
            PowerAction::Suspend => &["sleep", "suspend", "uśpij", "uspij", "wstrzymaj"],
            PowerAction::Logout => &["log out", "logout", "sign out", "wyloguj"],
            PowerAction::Reboot => &["restart", "reboot", "uruchom ponownie", "restartuj"],
            PowerAction::Shutdown => &["shut down", "shutdown", "power off", "wyłącz", "wylacz"],
        }
    }

    /// Shell command for the action; empty for the ones the shell handles
    /// itself (Lock opens the lock screen, Log out quits the compositor so
    /// the display manager takes over — `loginctl terminate-user` killed
    /// every process of the user, including unsaved work in other sessions).
    pub fn command(self) -> &'static str {
        match self {
            PowerAction::Lock | PowerAction::Logout => "",
            PowerAction::Suspend => "loginctl suspend 2>/dev/null || systemctl suspend",
            PowerAction::Reboot => "loginctl reboot 2>/dev/null || systemctl reboot",
            PowerAction::Shutdown => "loginctl poweroff 2>/dev/null || systemctl poweroff",
        }
    }
    pub fn glyph(self) -> char {
        use crate::iconfont::glyph;
        match self {
            PowerAction::Lock => glyph::LOCK,
            PowerAction::Suspend => glyph::MOON,
            PowerAction::Logout => glyph::SIGN_OUT,
            PowerAction::Reboot => glyph::ARROW_CLOCKWISE,
            PowerAction::Shutdown => glyph::POWER,
        }
    }
    pub fn dangerous(self) -> bool {
        matches!(self, PowerAction::Reboot | PowerAction::Shutdown)
    }
}

pub const ACTIONS: &[PowerAction] = &[
    PowerAction::Lock,
    PowerAction::Suspend,
    PowerAction::Logout,
    PowerAction::Reboot,
    PowerAction::Shutdown,
];

#[derive(Default)]
pub struct PowerPanel {
    pub open: bool,
    /// First click on a dangerous action primes it; second click executes.
    pub armed: Option<PowerAction>,
    /// Glitter `Pop` open/close motion.
    pub fx: crate::pop::PopFx,
    /// The buttons' hover and entrance (ids are indexes into `ACTIONS`).
    pub list: crate::notify::ListFx,
    pub hover: Option<PowerAction>,
}

impl PowerPanel {
    pub fn visible(&self) -> bool {
        self.open || self.fx.frame(self.open).alpha > 0.004
    }

    /// Advance the popup and its rows; true while moving.
    pub fn tick(&mut self, dt: f32, screen: Rect, scale: f32, animate: bool) -> bool {
        if self.open && !self.fx.is_open() {
            self.list.reset();
        }
        self.fx.sync(self.open, animate);
        let mut moving = self.fx.advance(dt);
        if self.visible() {
            let layout = layout_for(screen, scale);
            let ids: Vec<u32> = (0..ACTIONS.len() as u32).collect();
            let rects: Vec<Rect> = layout.rows.iter().map(|(_, r)| *r).collect();
            self.list.pinned = self.armed.and_then(|a| ACTIONS.iter().position(|x| *x == a)).map(|i| i as u32);
            self.list.hover = self.hover.and_then(|a| ACTIONS.iter().position(|x| *x == a)).map(|i| i as u32);
            moving |= self.list.tick(dt, &ids, &rects, animate).moving;
        }
        moving
    }

    pub fn is_moving(&self) -> bool {
        self.fx.is_moving() || self.list.is_moving()
    }
}

pub struct Layout {
    pub panel: Rect,
    pub rows: Vec<(PowerAction, Rect)>,
}

/// Android's power menu: big round buttons in a card, each with its name
/// under it. Three beside each other, the rest centred below; the card is a
/// panel by the power button, not a screen of its own.
pub fn layout_for(screen: Rect, scale: f32) -> Layout {
    const COLS: usize = 3;
    let pad = 22.0 * scale;
    let (cell_w, cell_h) = (104.0 * scale, 112.0 * scale);
    let gap = 10.0 * scale;
    let lines = ACTIONS.len().div_ceil(COLS);
    let w = COLS as f32 * cell_w + pad * 2.0;
    let h = lines as f32 * cell_h + (lines as f32 - 1.0) * gap + pad * 2.0;
    let panel = Rect::new(screen.right() - w - 12.0 * scale, screen.y + 52.0 * scale, w, h);
    let panel = crate::pop::place(crate::pop::Pop::Power, panel, screen, scale);
    let mut rows = Vec::new();
    for (i, action) in ACTIONS.iter().enumerate() {
        let (line, col) = (i / COLS, i % COLS);
        let here = (ACTIONS.len() - line * COLS).min(COLS) as f32;
        let x = panel.x + (panel.w - here * cell_w) * 0.5 + col as f32 * cell_w;
        rows.push((*action, Rect::new(x, panel.y + pad + line as f32 * (cell_h + gap), cell_w, cell_h)));
    }
    Layout { panel, rows }
}

pub fn hit(layout: &Layout, x: f32, y: f32) -> PowerHit {
    if !layout.panel.contains(x, y) {
        return PowerHit::Outside;
    }
    for (action, rect) in &layout.rows {
        if rect.contains(x, y) {
            return PowerHit::Action(*action);
        }
    }
    PowerHit::Chrome
}

/// One round button with its name under it; the lock screen and Leafy Login
/// have the same ones.
#[allow(clippy::too_many_arguments)]
pub(crate) fn paint_button(action: PowerAction, cell: Rect, armed: bool, hover: f32, clip: Rect, theme: &Theme, text: &mut TextEngine, quads: &mut Vec<TextQuad>, scene: &mut Scene, scale: f32) {
    let r = &theme.roles;
    let d = 76.0 * scale;
    let disc = Rect::new(cell.x + (cell.w - d) * 0.5, cell.y, d, d);
    let (bg, fg) = match armed {
        true => (r.error, r.on_error),
        false => (theme.control().mix(r.container_highest, hover), r.on_surface),
    };
    // A circle; under the pointer and once armed it takes the shape of
    // an active button.
    let to = if armed { 1.0 } else { hover.clamp(0.0, 1.0) };
    crate::pane(scene, theme, disc, leafy_render::Corners::uniform(d * (0.5 - 0.2 * to)), bg);
    let icon = 28.0 * scale;
    let place = Rect::new(disc.x + (d - icon) * 0.5, disc.y + (d - icon) * 0.5, icon, icon);
    crate::iconfont::draw(scene, text, place, action.glyph(), leafy_core::config::IconWeight::Fill, fg);
    let label = leafy_core::i18n::t(if armed { "Confirm" } else { action.label() });
    let ink = if armed { r.error } else { r.on_surface };
    let mut px = 13.5 * scale;
    let long = text.measure(label, 1, px);
    px *= ((cell.w - 4.0 * scale) / long.max(1.0)).min(1.0);
    let w = text.measure(label, 1, px);
    quads.clear();
    text.layout(label, 1, px, cell.x + (cell.w - w) * 0.5, disc.bottom() + 22.0 * scale, ink, quads);
    scene.push_text(quads, Some(clip));
}

/// The card for `actions` in one line, its right bottom corner at `at`.
pub(crate) fn line_above(actions: &[PowerAction], at: (f32, f32), scale: f32) -> Layout {
    let pad = 22.0 * scale;
    let (cell_w, cell_h) = (104.0 * scale, 112.0 * scale);
    let (w, h) = (actions.len() as f32 * cell_w + pad * 2.0, cell_h + pad * 2.0);
    let panel = Rect::new(at.0 - w, at.1 - h, w, h);
    let rows = actions.iter().enumerate().map(|(i, a)| (*a, Rect::new(panel.x + pad + i as f32 * cell_w, panel.y + pad, cell_w, cell_h))).collect();
    Layout { panel, rows }
}

/// The glass they lie on.
pub(crate) fn paint_card(rect: Rect, theme: &Theme, scene: &mut Scene, scale: f32) {
    let corner = (32.0 * scale).max(10.0);
    scene.push_shadow_off(rect, 8.0 * scale, corner, Color::BLACK.with_alpha(0.28), 18.0 * scale);
    // Android 17: blurred and tinted with the theme, not a solid slab.
    scene.push_glass(rect, corner, crate::panel_glass(theme, theme.roles.container, 0.9));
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
    if !panel.visible() {
        return;
    }
    let layout = layout_for(screen, scale);
    let rect = layout.panel;
    let pop = panel.fx.frame(panel.open);
    let pop_start = scene.cmds.len();
    paint_card(rect, theme, scene, scale);

    let count = layout.rows.len();
    for (i, (action, cell)) in layout.rows.iter().enumerate() {
        let style = panel.list.style(i, i as u32, count, 1.0, 1.0);
        if style.alpha <= 0.004 {
            continue;
        }
        let start = scene.cmds.len();
        paint_button(*action, *cell, panel.armed == Some(*action), style.hover, rect, theme, text, quads, scene, scale);
        if style.alpha < 1.0 {
            scene.fade_from(start, style.alpha);
        }
    }
    crate::pop::PopFx::apply(pop, scene, pop_start, (rect.right() - 40.0 * scale, rect.y), -crate::pop::SLIDE * scale);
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
        // The second line is centred, and all of it is in the card.
        let (a, b) = (l.rows[3].1, l.rows[4].1);
        assert!(((a.x + b.right()) * 0.5 - (l.panel.x + l.panel.w * 0.5)).abs() < 0.5);
        assert!(l.rows.iter().all(|r| r.1.x >= l.panel.x && r.1.right() <= l.panel.right() && r.1.bottom() <= l.panel.bottom()));
    }
}
