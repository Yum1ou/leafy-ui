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

#[derive(Default)]
pub struct CalendarPanel {
    pub open: bool,
    /// Displayed month, anchored to "today" each time the popup opens.
    pub year: i32,
    pub month: u32,
}

impl CalendarPanel {
    pub fn open_at(&mut self, now: DateTime) {
        self.open = true;
        self.year = now.year;
        self.month = now.month;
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
    Outside,
    Chrome,
}

pub struct Layout {
    pub panel: Rect,
    pub notif: Option<Rect>,
    pub prev: Rect,
    pub next: Rect,
    pub clear: Option<Rect>,
}

pub fn layout_for(screen: Rect, scale: f32, notif_count: usize) -> Layout {
    let w = (380.0 * scale).min(screen.w * 0.94);
    let pad = 16.0 * scale;
    let header = 38.0 * scale;
    let weekdays = 16.0 * scale;
    let cell = 38.0 * scale;
    let gap = 10.0 * scale;
    let cal_h = pad * 2.0 + header + gap + weekdays + cell * 6.0;
    let panel = Rect::new(
        screen.x + (screen.w - w) * 0.5,
        screen.y + 52.0 * scale,
        w,
        cal_h,
    );
    let btn = 26.0 * scale;
    let next = Rect::new(panel.right() - pad - btn, panel.y + pad + 6.0 * scale, btn, btn);
    let prev = Rect::new(next.x - btn - 6.0 * scale, next.y, btn, btn);

    let notif = if notif_count > 0 {
        let rows = notif_count.min(3) as f32;
        let h = 14.0 * scale * 2.0 + 30.0 * scale + rows * (46.0 * scale) + (rows - 1.0) * 8.0 * scale;
        Some(Rect::new(panel.x, panel.bottom() + 8.0 * scale, panel.w, h))
    } else {
        None
    };
    let clear = notif.map(|n| {
        Rect::new(
            n.right() - 14.0 * scale - 62.0 * scale,
            n.y + 14.0 * scale + 2.0 * scale,
            62.0 * scale,
            26.0 * scale,
        )
    });
    Layout {
        panel,
        notif,
        prev,
        next,
        clear,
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
    CalHit::Chrome
}

fn month_name(month: u32) -> &'static str {
    const NAMES: [&str; 12] = [
        "January", "February", "March", "April", "May", "June", "July", "August",
        "September", "October", "November", "December",
    ];
    NAMES[(month.saturating_sub(1) as usize).min(11)]
}

fn days_in_month(year: i32, month: u32) -> u32 {
    let (ny, nm) = if month == 12 { (year + 1, 1) } else { (year, month + 1) };
    (days_from_civil(ny, nm, 1) - days_from_civil(year, month, 1)) as u32
}

#[allow(clippy::too_many_arguments)]
pub fn paint(
    panel: &CalendarPanel,
    notifications: &[Notification],
    now: DateTime,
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
    let layout = layout_for(screen, scale, notifications.len());
    let rect = layout.panel;
    let corner = (28.0 * scale).max(10.0);
    scene.push_shadow(
        Rect::new(rect.x, rect.y + 8.0 * scale, rect.w, rect.h),
        corner,
        Color::BLACK.with_alpha(0.30),
        24.0 * scale,
    );
    scene.push_glass(rect, corner, crate::panel_glass(theme, theme.roles.container_high, 0.94));

    let pad = 16.0 * scale;
    let header_px = 17.0 * scale;
    quads.clear();
    text.layout(
        &format!("{} {}", month_name(panel.month), panel.year),
        1,
        header_px,
        rect.x + pad,
        rect.y + pad + header_px,
        theme.roles.on_surface,
        quads,
    );
    // Month arrows.
    for (r, glyph) in [(&layout.prev, "‹"), (&layout.next, "›")] {
        scene.push_solid(*r, r.h * 0.5, theme.roles.container_low.with_alpha(0.8));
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
    let names = ["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"];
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

    // Notifications card.
    let Some(notif) = layout.notif else {
        return;
    };
    scene.push_shadow(
        Rect::new(notif.x, notif.y + 8.0 * scale, notif.w, notif.h),
        corner,
        Color::BLACK.with_alpha(0.30),
        24.0 * scale,
    );
    scene.push_glass(notif, corner, crate::panel_glass(theme, theme.roles.container_high, 0.94));
    quads.clear();
    text.layout(
        "Notifications",
        1,
        15.0 * scale,
        notif.x + pad,
        notif.y + pad + 15.0 * scale,
        theme.roles.on_surface,
        quads,
    );
    if let Some(clear) = layout.clear {
        scene.push_solid(clear, clear.h * 0.5, theme.roles.container_low.with_alpha(0.85));
        let label = "Clear";
        let w = text.measure(label, 0, 12.0 * scale);
        text.layout(
            label,
            0,
            12.0 * scale,
            clear.x + (clear.w - w) * 0.5,
            clear.y + clear.h * 0.5 + 4.0 * scale,
            theme.roles.on_surface_variant,
            quads,
        );
    }
    scene.push_text(quads, Some(notif));

    let mut y = notif.y + 14.0 * scale + 30.0 * scale + 4.0 * scale;
    for n in notifications.iter().rev().take(3) {
        let row = Rect::new(notif.x + 14.0 * scale, y, notif.w - 28.0 * scale, 46.0 * scale);
        scene.push_solid(row, 12.0 * scale, theme.roles.container_low.with_alpha(0.55));
        quads.clear();
        text.layout(
            &n.title,
            1,
            12.5 * scale,
            row.x + 10.0 * scale,
            row.y + 18.0 * scale,
            theme.roles.on_surface,
            quads,
        );
        text.layout(
            &n.body,
            0,
            11.5 * scale,
            row.x + 10.0 * scale,
            row.y + 34.0 * scale,
            theme.roles.on_surface_variant,
            quads,
        );
        scene.push_text(quads, Some(row));
        y += 46.0 * scale + 8.0 * scale;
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
