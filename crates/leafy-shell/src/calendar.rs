//! Clock popup: month calendar plus the latest notifications.
//!
//! Glitter opens this under the bar when the clock is clicked
//! (`Popups.qml` calendar card: width 380, radius 28, 7×6 day grid, 38px
//! cells, today in an accent circle; notification card below with a Clear
//! pill). Clicking the clock used to toggle the Control Center, which is a
//! different popup with unrelated toggles.

use crate::datetime::{days_from_civil, DateTime};
use crate::Notification;
use leafy_core::layout::Rect;
use leafy_core::theme::Theme;
use leafy_core::Color;
use leafy_render::{Scene, TextEngine, TextQuad};

/// How the notification list under the calendar is drawn.
#[derive(Clone, Copy, Debug)]
pub struct NotifList {
    /// Newest notifications shown (Glitter `notifMax`).
    pub max: usize,
    /// Body lines per row (Glitter `notifLines`, capped at 2 in a row).
    pub lines: usize,
    pub weight: leafy_core::config::IconWeight,
}

#[derive(Default)]
pub struct CalendarPanel {
    pub open: bool,
    /// Tablet: only the notifications, under the control sheet (its rect).
    pub attached: Option<Rect>,
    /// Displayed month, anchored to "today" each time the popup opens.
    pub year: i32,
    pub month: u32,
    /// Glitter `Pop` open/close motion.
    pub fx: crate::pop::PopFx,
    /// Notification rows: corners, swipes, entrance, "Clear".
    pub list: crate::notify::ListFx,
    /// Notification card height as drawn (follows the row count smoothly)
    /// and its fade when the last row goes.
    card_h: Option<f32>,
    card_alpha: f32,
    card_rect: Option<Rect>,
    /// "Clear" pill feedback (0..1, smoothed in `tick`) and its targets.
    pub clear_hover: f32,
    pub clear_press: f32,
    pub clear_hovered: bool,
    pub clear_pressed: bool,
}

impl CalendarPanel {
    pub fn open_at(&mut self, now: DateTime) {
        self.open = true;
        self.year = now.year;
        self.month = now.month;
        self.list.reset();
        self.card_h = None;
    }

    /// True while the card is on screen (open, or still fading out).
    pub fn visible(&self) -> bool {
        self.open || self.fx.frame(self.open).alpha > 0.004
    }

    pub fn is_moving(&self) -> bool {
        let pill = |v: f32, on: bool| v != if on { 1.0 } else { 0.0 };
        self.fx.is_moving()
            || self.list.is_moving()
            || self.card_moving()
            || pill(self.clear_hover, self.clear_hovered)
            || pill(self.clear_press, self.clear_pressed)
    }

    fn card_moving(&self) -> bool {
        let target = self.card_rect.map(|r| r.h);
        match (self.card_h, target) {
            (Some(h), Some(t)) => (h - t).abs() > 0.3 || self.card_alpha < 1.0,
            (_, None) => self.card_alpha > 0.0,
            _ => false,
        }
    }

    /// Advance the popup and its list. `ids` are the shown notification ids
    /// (newest first) for `layout`.
    pub fn tick(&mut self, dt: f32, ids: &[u32], layout: &Layout, animate: bool) -> crate::notify::ListTick {
        self.fx.sync(self.open, animate);
        let mut out = crate::notify::ListTick::default();
        out.moving |= self.fx.advance(dt);
        if !self.visible() {
            return out;
        }
        let k = if animate { 1.0 - (-dt * 18.0).exp() } else { 1.0 };
        for (v, on) in [(&mut self.clear_hover, self.clear_hovered), (&mut self.clear_press, self.clear_pressed)] {
            let target = if on { 1.0 } else { 0.0 };
            *v += (target - *v) * k;
            if (target - *v).abs() < 0.004 {
                *v = target;
            }
            out.moving |= *v != target;
        }
        let list = self.list.tick(dt, ids, &layout.rows, animate);
        out.moving |= list.moving;
        out.gone = list.gone;
        out.cleared = list.cleared;
        match layout.notif {
            Some(r) => {
                let h = self.card_h.get_or_insert(r.h);
                let k = if animate { 1.0 - (-dt * 16.0).exp() } else { 1.0 };
                *h += (r.h - *h) * k;
                if (r.h - *h).abs() < 0.3 {
                    *h = r.h;
                }
                self.card_alpha = if animate { (self.card_alpha + dt / 0.18).min(1.0) } else { 1.0 };
                self.card_rect = Some(r);
            }
            None => {
                self.card_alpha = if animate { (self.card_alpha - dt / 0.18).max(0.0) } else { 0.0 };
                if let Some(r) = self.card_rect.as_mut() {
                    // Keep the last size while it fades; `card_moving` ends
                    // once the fade is done.
                    r.h = self.card_h.unwrap_or(r.h);
                }
                if self.card_alpha == 0.0 {
                    self.card_rect = None;
                    self.card_h = None;
                }
            }
        }
        out.moving |= self.card_moving();
        out
    }

    pub fn step(&mut self, delta: i32) {
        let mut y = self.year;
        let mut m = self.month as i32 + delta;
        while m < 1 {
            m += 12;
            y -= 1;
        }
        while m > 12 {
            m -= 12;
            y += 1;
        }
        self.year = y;
        self.month = m as u32;
    }

    pub fn is_current(&self, now: DateTime) -> bool {
        self.year == now.year && self.month == now.month
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CalHit {
    Prev,
    Next,
    Clear,
    /// A notification row (0 = newest).
    Row(usize),
    Outside,
    Chrome,
}

pub struct Layout {
    pub panel: Rect,
    pub notif: Option<Rect>,
    pub prev: Rect,
    pub next: Rect,
    pub clear: Option<Rect>,
    /// Notification rows, newest first; only as many as fit on screen.
    pub rows: Vec<Rect>,
}

pub fn layout_for(screen: Rect, scale: f32, notif_count: usize) -> Layout {
    layout_in(screen, scale, notif_count, None)
}

/// `attached`: the tablet sheet's card; then there is no month, only the
/// notifications, as wide as the sheet and right under it.
pub fn layout_in(screen: Rect, scale: f32, notif_count: usize, attached: Option<Rect>) -> Layout {
    let w = (380.0 * scale).min(screen.w * 0.94);
    let pad = 16.0 * scale;
    let header = 38.0 * scale;
    let weekdays = 16.0 * scale;
    let cell = 38.0 * scale;
    let gap = 10.0 * scale;
    let cal_h = pad * 2.0 + header + gap + weekdays + cell * 6.0;
    let panel = match attached {
        Some(sheet) => Rect::new(sheet.x, sheet.bottom(), sheet.w, 0.0),
        None => crate::pop::place(
            crate::pop::Pop::Calendar,
            Rect::new(screen.x + (screen.w - w) * 0.5, screen.y + 52.0 * scale, w, cal_h),
            screen,
            scale,
        ),
    };
    let btn = 26.0 * scale;
    let next = Rect::new(panel.right() - pad - btn, panel.y + pad + 6.0 * scale, btn, btn);
    let prev = Rect::new(next.x - btn - 6.0 * scale, next.y, btn, btn);

    // Glitter: 14 px padding, a 34 px header, 76 px rows 2 px apart; as
    // many rows as fit above the bottom of the screen.
    let row_h = 76.0 * scale;
    let row_gap = 2.0 * scale;
    let head = 14.0 * scale + 34.0 * scale + 10.0 * scale;
    let notif_y = panel.bottom() + 8.0 * scale;
    // The notifications go under the month, or over it when it hangs low
    // (a bar along the bottom, as on Windows).
    let (under, over) = (screen.bottom() - 12.0 * scale - notif_y, panel.y - 8.0 * scale - screen.y - 12.0 * scale);
    let above = attached.is_none() && over > under;
    let room = if above { over } else { under } - head - 14.0 * scale;
    let fit = ((room + row_gap) / (row_h + row_gap)).floor().max(1.0) as usize;
    let count = notif_count.min(fit);
    let notif = if count > 0 {
        let rows = count as f32;
        let h = head + rows * row_h + (rows - 1.0) * row_gap + 14.0 * scale;
        Some(Rect::new(panel.x, if above { panel.y - 8.0 * scale - h } else { notif_y }, panel.w, h))
    } else {
        None
    };
    let rows: Vec<Rect> = notif
        .map(|n| {
            (0..count)
                .map(|i| Rect::new(n.x + 14.0 * scale, n.y + head + i as f32 * (row_h + row_gap), n.w - 28.0 * scale, row_h))
                .collect()
        })
        .unwrap_or_default();
    // "Clear": a full 34 px pill (the header's height) with a broom, roomy
    // enough for the Polish label.
    let clear = notif.map(|n| {
        let w = 108.0 * scale;
        Rect::new(n.right() - 14.0 * scale - w, n.y + 14.0 * scale, w, 34.0 * scale)
    });
    Layout {
        panel,
        notif,
        prev,
        next,
        clear,
        rows,
    }
}

pub fn hit(layout: &Layout, x: f32, y: f32) -> CalHit {
    let inside = layout.panel.contains(x, y)
        || layout.notif.is_some_and(|n| n.contains(x, y));
    if !inside {
        return CalHit::Outside;
    }
    if layout.prev.contains(x, y) {
        return CalHit::Prev;
    }
    if layout.next.contains(x, y) {
        return CalHit::Next;
    }
    if layout.clear.is_some_and(|r| r.contains(x, y)) {
        return CalHit::Clear;
    }
    if let Some(i) = layout.rows.iter().position(|r| r.contains(x, y)) {
        return CalHit::Row(i);
    }
    CalHit::Chrome
}

pub(crate) fn days_in_month(year: i32, month: u32) -> u32 {
    let (ny, nm) = if month == 12 { (year + 1, 1) } else { (year, month + 1) };
    (days_from_civil(ny, nm, 1) - days_from_civil(year, month, 1)) as u32
}

#[allow(clippy::too_many_arguments)]
pub fn paint(
    panel: &CalendarPanel,
    notifications: &[Notification],
    list: NotifList,
    now: DateTime,
    screen: Rect,
    theme: &Theme,
    text: &mut TextEngine,
    quads: &mut Vec<TextQuad>,
    scene: &mut Scene,
    icons: &mut crate::iconcache::IconCache,
    scale: f32,
) {
    if !panel.visible() && panel.attached.is_none() {
        return;
    }
    let shown = notifications.len().min(list.max.max(1));
    let layout = layout_in(screen, scale, shown, panel.attached);
    if let Some(sheet) = panel.attached {
        // The shell slides and fades it with the sheet. Under the tiles,
        // Android 17's notification area (`classicShadeNotificationScrimBg`):
        // the same blurred shade, tinted, to the screen's edges, with 32 dp
        // corners at the top.
        let top = sheet.bottom() + 8.0 * scale;
        let back = Rect::new(screen.x, top, screen.w, (screen.bottom() - top).max(0.0));
        let c = 32.0 * scale;
        // (Further down than the screen: no lower edge while it slides.)
        let far = Rect::new(back.x, back.y, back.w, back.h + screen.h);
        scene.push_solid_corners(far, leafy_render::Corners { tl: c, tr: c, br: 0.0, bl: 0.0 }, theme.roles.primary_container.with_alpha(0.36));
        if shown == 0 && panel.card_rect.is_none() {
            // Android 17: a cup over the words, both quiet.
            let label = leafy_core::i18n::t("No more notifications");
            // Together in the middle of their panel, above the gesture strip.
            let block = 60.0 * scale;
            let top = back.y + ((back.h - crate::tablet::nav_height(scale) - block) * 0.5).max(16.0 * scale);
            let px = 14.0 * scale;
            let w = text.measure(label, 1, px);
            quads.clear();
            text.layout(label, 1, px, back.x + (back.w - w) * 0.5, top + 54.0 * scale, theme.roles.on_surface_variant, quads);
            scene.push_text(quads, Some(back));
            let d = 30.0 * scale;
            crate::iconfont::draw_outline(scene, text, Rect::new(back.x + (back.w - d) * 0.5, top, d, d), crate::iconfont::glyph::TROPHY, theme.roles.on_surface_variant);
            return;
        }
        paint_notifications(panel, notifications, list, &layout, theme, text, quads, scene, icons, scale);
        return;
    }
    let rect = layout.panel;
    let pop = panel.fx.frame(panel.open);
    let pop_start = scene.cmds.len();
    let corner = (28.0 * scale).max(10.0);
    scene.push_shadow_off(rect, 8.0 * scale,
        corner,
        Color::BLACK.with_alpha(0.30),
        24.0 * scale,
    );
    scene.push_glass(rect, corner, crate::panel_glass(theme, theme.roles.container, 0.96));

    let pad = 16.0 * scale;
    let header_px = 17.0 * scale;
    quads.clear();
    text.layout(
        &format!("{} {}", leafy_core::i18n::month(leafy_core::i18n::current(), panel.month, false, true), panel.year),
        1,
        header_px,
        rect.x + pad,
        rect.y + pad + header_px,
        theme.roles.on_surface,
        quads,
    );
    // Month arrows.
    for (r, glyph) in [(&layout.prev, "‹"), (&layout.next, "›")] {
        crate::pane(scene, theme, *r, leafy_render::Corners::uniform(r.h * 0.5), theme.control());
        let gw = text.measure(glyph, 1, 15.0 * scale);
        text.layout(
            glyph,
            1,
            15.0 * scale,
            r.x + (r.w - gw) * 0.5,
            r.y + r.h * 0.5 + 5.0 * scale,
            theme.roles.on_surface,
            quads,
        );
    }
    scene.push_text(quads, Some(rect));

    // Weekday header.
    let grid_y = rect.y + pad + 38.0 * scale + 10.0 * scale;
    let col_w = (rect.w - pad * 2.0) / 7.0;
    let day_px = 11.0 * scale;
    let names = leafy_core::i18n::calendar_heads(leafy_core::i18n::current());
    quads.clear();
    for (i, name) in names.iter().enumerate() {
        let w = text.measure(name, 0, day_px);
        text.layout(
            name,
            0,
            day_px,
            rect.x + pad + i as f32 * col_w + (col_w - w) * 0.5,
            grid_y + day_px,
            theme.roles.on_surface_variant,
            quads,
        );
    }
    scene.push_text(quads, Some(rect));

    // 42 cells, Monday first.
    let first = days_from_civil(panel.year, panel.month, 1);
    let weekday_sun = (first + 4).rem_euclid(7) as u32; // 0 = Sunday
    let offset = ((weekday_sun + 6) % 7) as i64;
    let total = days_in_month(panel.year, panel.month) as i64;
    let cell_top = grid_y + 16.0 * scale;
    let cell_h = 38.0 * scale;
    let day_px = 13.0 * scale;
    quads.clear();
    for index in 0..42i64 {
        let day = index - offset + 1;
        let in_month = day >= 1 && day <= total;
        let (d_year, d_month, d_day) = if in_month {
            (panel.year, panel.month, day as u32)
        } else if day < 1 {
            let days = days_from_civil(panel.year, panel.month, 1) + day;
            let (y, m, d) = crate::datetime::civil_from_days(days);
            (y, m, d)
        } else {
            let days = days_from_civil(panel.year, panel.month, 1) + day - 1;
            let (y, m, d) = crate::datetime::civil_from_days(days);
            (y, m, d)
        };
        let today = d_year == now.year && d_month == now.month && d_day == now.day;
        let row = index / 7;
        let col = index % 7;
        let cx = rect.x + pad + col as f32 * col_w + col_w * 0.5;
        let cy = cell_top + row as f32 * cell_h + cell_h * 0.5;
        if today {
            scene.push_solid(
                Rect::new(cx - 17.0 * scale, cy - 17.0 * scale, 34.0 * scale, 34.0 * scale),
                17.0 * scale,
                theme.roles.primary,
            );
        }
        let color = if today {
            theme.roles.on_primary
        } else if in_month {
            theme.roles.on_surface
        } else {
            theme.roles.on_surface_variant.with_alpha(0.45)
        };
        let label = d_day.to_string();
        let w = text.measure(&label, 0, day_px);
        text.layout(
            &label,
            0,
            day_px,
            cx - w * 0.5,
            cy + day_px * 0.35,
            color,
            quads,
        );
    }
    scene.push_text(quads, Some(rect));

    paint_notifications(panel, notifications, list, &layout, theme, text, quads, scene, icons, scale);
    crate::pop::PopFx::apply(pop, scene, pop_start, (rect.x + rect.w * 0.5, rect.y), -crate::pop::SLIDE * scale);
}

/// The card under the calendar: header, Clear pill and the rows.
#[allow(clippy::too_many_arguments)]
fn paint_notifications(
    panel: &CalendarPanel,
    notifications: &[Notification],
    list: NotifList,
    layout: &Layout,
    theme: &Theme,
    text: &mut TextEngine,
    quads: &mut Vec<TextQuad>,
    scene: &mut Scene,
    icons: &mut crate::iconcache::IconCache,
    scale: f32,
) {
    let pad = 16.0 * scale;
    let corner = (28.0 * scale).max(10.0);
    // The card follows the row count smoothly and fades with its last row.
    let Some(mut notif) = layout.notif.or(panel.card_rect) else {
        return;
    };
    let card_alpha = if layout.notif.is_some() && panel.card_h.is_none() { 1.0 } else { panel.card_alpha };
    if let Some(h) = panel.card_h {
        notif.h = h;
    }
    if card_alpha <= 0.004 {
        return;
    }
    let card_start = scene.cmds.len();
    // In the tablet sheet the rows sit on the shade itself, each on its own
    // darker rounded card (Android); the popup keeps its glass card.
    let sheet = panel.attached.is_some();
    if !sheet {
        scene.push_shadow_off(notif, 8.0 * scale, corner, Color::BLACK.with_alpha(0.30), 24.0 * scale);
        scene.push_glass(notif, corner, crate::panel_glass(theme, theme.roles.container, 0.96));
    }
    quads.clear();
    text.layout(
        leafy_core::i18n::t("Notifications"),
        1,
        15.0 * scale,
        notif.x + pad,
        // Centred on the 34 px header row, level with the Clear pill.
        notif.y + 14.0 * scale + 17.0 * scale + 15.0 * scale * 0.36,
        theme.roles.on_surface,
        quads,
    );
    scene.push_text(quads, Some(notif));
    if let Some(clear) = layout.clear {
        // Inactive button: fully round; pressed it morphs towards the
        // active 0.3 × height (M3 Expressive shape morph).
        let radius = clear.h * (0.5 - 0.2 * panel.clear_press);
        let base = theme.roles.container_high.with_alpha(0.8);
        let lit = theme.roles.container_highest.with_alpha(0.95);
        crate::pane(scene, theme, clear, leafy_render::Corners::uniform(radius), base.mix(lit, panel.clear_hover.max(panel.clear_press)));
        let label = leafy_core::i18n::t("Clear");
        let px = 13.0 * scale;
        let icon = 16.0 * scale;
        let gap = 7.0 * scale;
        let lw = text.measure(label, 1, px);
        let x0 = clear.x + (clear.w - (icon + gap + lw)) * 0.5;
        let icon_rect = Rect::new(x0, clear.y + (clear.h - icon) * 0.5, icon, icon);
        crate::iconfont::draw(scene, text, icon_rect, crate::iconfont::glyph::BROOM, crate::iconfont::stroke_weight(list.weight), theme.roles.on_surface);
        quads.clear();
        text.layout(label, 1, px, icon_rect.right() + gap, clear.y + clear.h * 0.5 + px * 0.36, theme.roles.on_surface, quads);
        scene.push_text(quads, Some(clear));
    }

    let count = layout.rows.len();
    let (big, small) = crate::notify::row_radii(layout.rows.first().map_or(76.0 * scale, |r| r.h), scale, theme);
    for (i, (n, row)) in notifications.iter().rev().zip(layout.rows.iter()).enumerate() {
        let mut style = panel.list.style(i, n.id, count, big, small);
        if sheet {
            // Quieter cards on the tinted panel.
            style.bg = Some(theme.roles.container_lowest.with_alpha(0.5));
        }
        crate::notify::paint_row(n, *row, style, list.lines, theme, text, quads, scene, icons, list.weight, scale);
    }
    if card_alpha < 1.0 {
        scene.fade_from(card_start, card_alpha);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn month_stepping_wraps_years() {
        let mut p = CalendarPanel::default();
        p.open_at(DateTime { year: 2026, month: 12, day: 11, hour: 12, minute: 0, second: 0, weekday: 5, utc_offset: 0 });
        p.step(1);
        assert_eq!((p.year, p.month), (2027, 1));
        p.step(-2);
        assert_eq!((p.year, p.month), (2026, 11));
    }

    #[test]
    fn hit_outside_and_arrows() {
        let screen = Rect::new(0.0, 0.0, 1600.0, 900.0);
        let l = layout_for(screen, 1.0, 2);
        assert_eq!(hit(&l, 2.0, 2.0), CalHit::Outside);
        assert_eq!(hit(&l, l.next.x + 2.0, l.next.y + 2.0), CalHit::Next);
        assert_eq!(hit(&l, l.prev.x + 2.0, l.prev.y + 2.0), CalHit::Prev);
    }
}
