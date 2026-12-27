//! Android's transient taskbar for tablet mode.
//!
//! A short swipe up from the gesture handle (past Launcher3's
//! `taskbar_from_nav_threshold`, 40dp) morphs the handle into a floating
//! bar: the Leafy all-apps button, the pinned apps, a divider and the running
//! apps that are not pinned. It stashes again after five seconds without a
//! touch, on a tap outside, or when the gesture goes on to home or recents.
//! Sizes from Launcher3 `quickstep/res/values/dimens.xml`.

use std::time::{Duration, Instant};

use leafy_core::{theme::Theme, Color};
use leafy_render::{
    scene::Scene,
    text::TextEngine,
    Rect,
};

use crate::{apps::AppIndex, iconcache::IconCache};

/// Launcher3 `taskbar_icon_size` on a tablet.
pub const ICON_DP: f32 = 58.0;
pub const SPACING_DP: f32 = 14.0;
pub const PADDING_DP: f32 = 14.0;
pub const BOTTOM_MARGIN_DP: f32 = 24.0;
pub const MIN_W_DP: f32 = 150.0;
pub const SHADOW_BLUR_DP: f32 = 40.0;
pub const SHADOW_DY_DP: f32 = 10.0;
/// `taskbar_running_app_indicator_*`.
pub const RUNNING_W_DP: f32 = 12.0;
pub const MINIMIZED_W_DP: f32 = 6.0;
pub const RUNNING_H_DP: f32 = 2.0;
/// Shown by the gesture past this lift.
pub const SHOW_DP: f32 = 40.0;
/// `TaskbarStashController` no-touch timeout.
pub const STASH_AFTER: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Item {
    /// Index into `AppIndex::entries`.
    pub app: usize,
    pub pinned: bool,
    pub running: bool,
    pub minimized: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TaskbarLayout {
    pub bar: Rect,
    pub all_apps: Rect,
    pub icons: Vec<Rect>,
    pub divider: Option<Rect>,
}

/// Its height, dp; `size` is `[theme] home_dock`.
pub fn height(size: f32) -> f32 {
    ICON_DP * size + 2.0 * PADDING_DP
}

pub fn layout(screen: Rect, scale: f32, size: f32, items: &[Item]) -> TaskbarLayout {
    let icon = ICON_DP * size * scale;
    let gap = SPACING_DP * scale;
    let pad = PADDING_DP * scale;
    let h = icon + 2.0 * pad;
    let split = items.iter().position(|i| !i.pinned).filter(|&k| k > 0);
    // No Start button in tablet mode: all apps is a swipe up from home.
    let slots = items.len().max(1);
    let divider_w = if split.is_some() { 2.0 * scale + gap } else { 0.0 };
    // Many apps: smaller, not off the screen.
    let room = screen.w - 32.0 * scale - 2.0 * pad - divider_w - (slots as f32 - 1.0) * gap;
    let icon = icon.min(room / slots as f32).max(8.0 * scale);
    let h = h.min(icon + 2.0 * pad);
    let content = slots as f32 * icon + (slots as f32 - 1.0) * gap + divider_w;
    let w = (content + 2.0 * pad).max(MIN_W_DP * scale).min(screen.w - 32.0 * scale);
    let bar = Rect::new(screen.x + (screen.w - w) * 0.5, screen.bottom() - BOTTOM_MARGIN_DP * scale - h, w, h);
    let mut x = bar.x + (w - content) * 0.5;
    let y = bar.y + pad;
    let all_apps = Rect::default();
    let mut icons = Vec::with_capacity(items.len());
    let mut divider = None;
    for k in 0..items.len() {
        if Some(k) == split {
            divider = Some(Rect::new(x, y + icon * 0.25, 2.0 * scale, icon * 0.5));
            x += divider_w;
        }
        icons.push(Rect::new(x, y, icon, icon));
        x += icon + gap;
    }
    if let (Some(d), Some(k)) = (divider.as_mut(), split) {
        // Centred in the gap between the last pin and the first running app.
        let left = icons[k - 1].right();
        let right = icons[k].x;
        d.x = (left + right) * 0.5 - d.w * 0.5;
    }
    TaskbarLayout { bar, all_apps, icons, divider }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    AllApps,
    Item(usize),
    /// Inside the pill but on no icon.
    Bar,
    Outside,
}

pub fn hit(l: &TaskbarLayout, x: f32, y: f32) -> Hit {
    if !l.bar.contains(x, y) {
        return Hit::Outside;
    }
    if l.all_apps.contains(x, y) {
        return Hit::AllApps;
    }
    // Touch targets are at least 48dp: the slot, padding included.
    let slot = |r: &Rect| Rect::new(r.x - SPACING_DP * 0.5, l.bar.y, r.w + SPACING_DP, l.bar.h);
    match l.icons.iter().position(|r| slot(r).contains(x, y)) {
        Some(k) => Hit::Item(k),
        None => Hit::Bar,
    }
}

/// The stashed handle grows into the pill (`t` 0 → 1), icons fade in over
/// the second half, as Launcher3's stash animation does.
#[allow(clippy::too_many_arguments)]
pub fn paint(
    l: &TaskbarLayout,
    handle: Rect,
    t: f32,
    items: &[Item],
    focused: Option<usize>,
    apps: &AppIndex,
    icon_cache: &mut IconCache,
    theme: &Theme,
    text: &mut TextEngine,
    scene: &mut Scene,
    scale: f32,
    _weight: leafy_core::config::IconWeight,
) {
    let t = t.clamp(0.0, 1.0);
    // (Nothing in it: no empty box at the bottom.)
    if t <= 0.001 || items.is_empty() {
        return;
    }
    let e = 1.0 - (1.0 - t).powi(3);
    let lerp = |a: f32, b: f32| a + (b - a) * e;
    let r = Rect::new(lerp(handle.x, l.bar.x), lerp(handle.y, l.bar.y), lerp(handle.w, l.bar.w), lerp(handle.h, l.bar.h));
    // No stroke and a softer shape than Android's pill: the shell's
    // radius = height × 0.3, growing out of the round handle.
    let radius = r.h * (0.5 - 0.2 * e);
    scene.push_shadow_off(r, SHADOW_DY_DP * scale * e, radius, Color::BLACK.with_alpha(0.3 * e), SHADOW_BLUR_DP * scale);
    scene.push_glass(r, radius, crate::panel_glass(theme, theme.roles.container, 0.97));
    let alpha = ((t - 0.45) / 0.55).clamp(0.0, 1.0);
    if alpha <= 0.0 {
        return;
    }
    let start = scene.cmds.len();
    for (k, item) in items.iter().enumerate() {
        let Some(icon) = l.icons.get(k) else { break };
        let Some(app) = apps.entries.get(item.app) else { continue };
        crate::shell::paint_app_icon(*icon, app, icon_cache, theme, text, scene);
        if item.running {
            let w = if item.minimized { MINIMIZED_W_DP } else { RUNNING_W_DP } * scale;
            let h = RUNNING_H_DP * scale;
            let color = if focused == Some(k) { theme.roles.primary } else { theme.roles.on_surface.with_alpha(0.7) };
            scene.push_solid(Rect::new(icon.x + (icon.w - w) * 0.5, icon.bottom() + 4.0 * scale, w, h), h * 0.5, color);
        }
    }
    if let Some(d) = l.divider {
        scene.push_solid(d, d.w * 0.5, theme.roles.outline_variant);
    }
    if alpha < 0.999 {
        scene.fade_from(start, alpha);
    }
}

/// Stash timer: the taskbar hides after `STASH_AFTER` without a touch.
pub fn should_stash(shown_at: Option<Instant>, now: Instant) -> bool {
    shown_at.is_some_and(|t| now.saturating_duration_since(t) >= STASH_AFTER)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn items(pinned: usize, running: usize) -> Vec<Item> {
        (0..pinned)
            .map(|i| Item { app: i, pinned: true, running: i == 0, minimized: false })
            .chain((0..running).map(|i| Item { app: 100 + i, pinned: false, running: true, minimized: false }))
            .collect()
    }

    #[test]
    fn the_pill_follows_launcher3() {
        let screen = Rect::new(0.0, 0.0, 1600.0, 900.0);
        let l = layout(screen, 1.0, 1.0, &items(3, 2));
        assert_eq!(l.bar.h, height(1.0), "icon + padding");
        assert_eq!(l.bar.bottom(), 900.0 - 24.0, "24dp above the bottom");
        assert!((l.bar.x + l.bar.w * 0.5 - 800.0).abs() < 0.5, "centred");
        assert_eq!(l.icons.len(), 5);
        assert_eq!(l.icons[0].x - l.bar.x, PADDING_DP, "no Start button, the first app at the padding");
        let d = l.divider.expect("pins and running apps are divided");
        assert!(l.icons[2].right() < d.x && d.right() < l.icons[3].x);
        // Empty, it still gets the minimum width.
        let empty = layout(screen, 1.0, 1.0, &[]);
        assert_eq!(empty.bar.w, 150.0);
        assert!(empty.divider.is_none());
    }

    #[test]
    fn hits_land_on_icons_with_48dp_targets() {
        let l = layout(Rect::new(0.0, 0.0, 1600.0, 900.0), 1.0, 1.0, &items(2, 0));
        let c = l.icons[1];
        assert_eq!(hit(&l, c.x + 2.0, c.y + 2.0), Hit::Item(1));
        assert_eq!(hit(&l, c.x - 5.0, l.bar.y + 3.0), Hit::Item(1), "the gap belongs to the icon");
        assert_eq!(hit(&l, 10.0, 10.0), Hit::Outside);
    }

    #[test]
    fn it_stashes_after_five_seconds() {
        let t = Instant::now();
        assert!(!should_stash(Some(t), t + Duration::from_secs(4)));
        assert!(should_stash(Some(t), t + Duration::from_secs(5)));
        assert!(!should_stash(None, t));
    }
}
