//! Notifications: the list the clock popup shows and the heads-up card
//! (Glitter `Toast.qml` + the notification part of `Popups.qml`).
//!
//! The compositor runs the `org.freedesktop.Notifications` server and hands
//! every incoming notification to [`crate::Shell::push_notification`]; the
//! shell owns the list, the toast and do-not-disturb. Dismissing a
//! notification or picking one of its actions goes back to the daemon as an
//! `Action`, which turns it into the D-Bus signal the app waits for.

use crate::iconcache::IconCache;
use leafy_core::color::Color;
use leafy_core::layout::Rect;
use leafy_core::theme::Theme;
use leafy_render::{Corners, Scene, TextEngine, TextQuad};
use std::time::{Duration, Instant};

/// Glitter `toastTimer.interval`.
pub const TOAST_TIME: Duration = Duration::from_secs(5);
/// Oldest notifications are dropped beyond this many.
pub const HISTORY_MAX: usize = 100;
/// Sideways drag that dismisses (Toast.qml / Popups.qml: 110 px).
pub const SWIPE_DISMISS: f32 = 110.0;
/// Upward drag that hides the toast but keeps the notification.
pub const SWIPE_HIDE: f32 = 35.0;
/// Ids the shell gives its own notifications; the daemon's ids stay below.
pub const INTERNAL_ID_BASE: u32 = 0x8000_0000;

/// `NotificationClosed` reasons (freedesktop spec).
pub const CLOSED_EXPIRED: u32 = 1;
pub const CLOSED_DISMISSED: u32 = 2;
pub const CLOSED_BY_CALL: u32 = 3;

#[derive(Clone, Debug, PartialEq)]
pub struct Notification {
    pub id: u32,
    /// Sending application's name (`app_name`).
    pub app: String,
    /// Icon name or path (`app_icon`, else `image-path`, else
    /// `desktop-entry`).
    pub icon: String,
    pub title: String,
    pub body: String,
    /// `(key, label)` pairs; `default` is what clicking the card does.
    pub actions: Vec<(String, String)>,
    /// 0 low, 1 normal, 2 critical.
    pub urgency: u8,
    /// Leave the notification in the list after an action (`resident`).
    pub resident: bool,
    pub created: Instant,
    /// How long the heads-up card stays: `expire_timeout`, else
    /// [`TOAST_TIME`]; `None` keeps it until dismissed (critical).
    pub ttl: Option<Duration>,
}

impl Notification {
    /// A notification the shell raises itself (errors, confirmations).
    pub fn internal(id: u32, title: &str, body: &str) -> Self {
        Notification {
            id,
            app: "LeafyUI".into(),
            icon: String::new(),
            title: title.into(),
            body: body.into(),
            actions: Vec::new(),
            urgency: 1,
            resident: false,
            created: Instant::now(),
            ttl: Some(TOAST_TIME),
        }
    }

    pub fn has_default_action(&self) -> bool {
        self.actions.iter().any(|(k, _)| k == "default")
    }
}

/// The heads-up card currently on screen.
#[derive(Clone, Debug)]
pub struct Toast {
    pub id: u32,
    pub shown: Instant,
    pub until: Option<Instant>,
    /// Pointer offset while the card is held (x sideways, y up only).
    pub drag: (f32, f32),
    pub press: Option<(f32, f32)>,
    /// Its time is up: on the way back into the bar.
    pub leaving: Option<Instant>,
    /// Card rectangle from the last paint, for hit tests.
    pub rect: Rect,
    /// Its actions, by key.
    pub buttons: Vec<(Rect, String)>,
}

impl Toast {
    pub fn new(n: &Notification, now: Instant) -> Self {
        Toast { id: n.id, shown: now, until: Some(Toast::until(n, now)), drag: (0.0, 0.0), press: None, leaving: None, rect: Rect::default(), buttons: Vec::new() }
    }

    /// One that is to stay ("critical") leaves the screen after a while too:
    /// it waits in the list.
    pub fn until(n: &Notification, now: Instant) -> Instant {
        now + n.ttl.unwrap_or(Duration::from_secs(30))
    }

    /// The entrance (fade 200 ms, slide 260 ms, spring scale) is running.
    pub fn entering(&self, now: Instant) -> bool {
        self.leaving.is_some() || now.saturating_duration_since(self.shown) < Duration::from_millis(700)
    }
}

/// What a release on the toast means.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToastRelease {
    /// Swiped sideways: remove the notification.
    Dismiss,
    /// Swiped up or tapped without a default action: hide the card, keep the
    /// notification in the list.
    Hide,
    /// Tapped a card that has a default action.
    Activate,
    /// Moved a little and let go: spring back.
    Cancel,
}

pub fn release_kind(drag: (f32, f32), has_default: bool) -> ToastRelease {
    if drag.0.abs() > SWIPE_DISMISS {
        ToastRelease::Dismiss
    } else if drag.1 < -SWIPE_HIDE {
        ToastRelease::Hide
    } else if drag.0.abs() < 5.0 && drag.1 > -5.0 {
        if has_default { ToastRelease::Activate } else { ToastRelease::Hide }
    } else {
        ToastRelease::Cancel
    }
}

/// Word-wrap `value` into at most `max_lines` lines of `max_width`; the
/// last line ends in "…" when text was cut. `max_lines == 0` = no limit.
pub fn wrap_lines(text: &TextEngine, value: &str, font: u8, px: f32, max_width: f32, max_lines: usize) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for paragraph in value.lines() {
        let mut line = String::new();
        for word in paragraph.split_whitespace() {
            let candidate = if line.is_empty() { word.to_string() } else { format!("{line} {word}") };
            if text.measure(&candidate, font, px) <= max_width || line.is_empty() {
                line = candidate;
                // A single word wider than the line is cut by characters.
                if text.measure(&line, font, px) > max_width {
                    let mut cut = String::new();
                    for ch in line.chars() {
                        if text.measure(&format!("{cut}{ch}"), font, px) > max_width {
                            lines.push(std::mem::take(&mut cut));
                        }
                        cut.push(ch);
                    }
                    line = cut;
                }
            } else {
                lines.push(std::mem::replace(&mut line, word.to_string()));
            }
        }
        lines.push(line);
    }
    while lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    if max_lines > 0 && lines.len() > max_lines {
        lines.truncate(max_lines);
        let last = lines.last_mut().expect("max_lines > 0");
        while !last.is_empty() && text.measure(&format!("{last}…"), font, px) > max_width {
            last.pop();
        }
        let trimmed = last.trim_end().to_string();
        *last = format!("{trimmed}…");
    }
    lines
}

/// Strip the small markup subset apps send even when the server does not
/// announce `body-markup` (`<b>`, `<i>`, `<a href>`, `&amp;`…).
pub fn plain_text(body: &str) -> String {
    let mut out = String::with_capacity(body.len());
    let mut in_tag = false;
    for ch in body.chars() {
        match ch {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
}

/// Icon disc with the app icon, or a bell glyph while it loads / when the app
/// sent none.
#[allow(clippy::too_many_arguments)]
pub fn paint_icon(
    scene: &mut Scene,
    text: &mut TextEngine,
    icons: &mut IconCache,
    disc: Rect,
    icon: &str,
    app: &str,
    theme: &Theme,
    weight: leafy_core::config::IconWeight,
) {
    crate::shell::paint_plate(disc, theme, scene);
    let size = disc.w * crate::shell::icon_fill();
    let inner = Rect::new(disc.x + (disc.w - size) * 0.5, disc.y + (disc.h - size) * 0.5, size, size);
    let lookup = if icon.is_empty() { app.to_ascii_lowercase() } else { icon.to_string() };
    if let Some(img) = icons.get(&lookup) {
        scene.push_image(inner, size * 0.2, img);
    } else {
        crate::iconfont::draw(scene, text, inner, crate::iconfont::glyph::BELL, weight, crate::shell::icon_color(theme));
    }
}

/// Glitter `Toast.qml`: one card by the bar for the newest notification.
/// `chip`: the bar element it comes out of, `None` when no bar shows one.
#[allow(clippy::too_many_arguments)]
pub fn paint_toast(
    toast: &mut Toast,
    n: &Notification,
    anchor: (f32, f32),
    chip: Option<Rect>,
    screen: Rect,
    now: Instant,
    animations: bool,
    lines: usize,
    theme: &Theme,
    text: &mut TextEngine,
    quads: &mut Vec<TextQuad>,
    scene: &mut Scene,
    icons: &mut IconCache,
    weight: leafy_core::config::IconWeight,
    scale: f32,
) {
    let s = scale;
    let width = (400.0 * s).min(screen.w - 16.0 * s);
    let text_x = 14.0 * s + 46.0 * s + 12.0 * s;
    let text_w = width - text_x - 16.0 * s;
    let title = wrap_lines(text, &n.title, 1, 15.0 * s, text_w, 2);
    let body = wrap_lines(text, &n.body, 0, 14.0 * s, text_w, lines);
    let line_h = |px: f32| px * 1.3;
    let texts_h = line_h(12.0 * s) + title.len() as f32 * line_h(15.0 * s) + body.len() as f32 * line_h(14.0 * s) + 4.0 * s;
    let named: Vec<&(String, String)> = n.actions.iter().filter(|(k, l)| k != "default" && !l.trim().is_empty()).take(3).collect();
    let actions_h = if named.is_empty() { 0.0 } else { 44.0 * s };
    let height = (80.0 * s).max(texts_h + 30.0 * s) + actions_h;
    let x = (anchor.0 - width * 0.5).clamp(screen.x + 8.0 * s, (screen.right() - width - 8.0 * s).max(screen.x));
    let mut rect = Rect::new(x, anchor.1 + 8.0 * s, width, height);
    if chip.is_some() {
        rect = crate::pop::place(crate::pop::Pop::Calendar, rect, screen, s);
    }
    toast.rect = rect;

    let start = scene.cmds.len();
    let radius = 26.0 * s;
    scene.push_shadow_off(rect, 8.0 * s, radius, Color::BLACK.with_alpha(0.28), 18.0 * s);
    scene.push_glass(rect, radius, crate::panel_glass(theme, theme.roles.container, 0.96));
    let disc = Rect::new(rect.x + 14.0 * s, rect.y + 14.0 * s, 46.0 * s, 46.0 * s);
    paint_icon(scene, text, icons, disc, &n.icon, &n.app, theme, weight);
    quads.clear();
    let tx = rect.x + text_x;
    let mut y = rect.y + 14.0 * s + 12.0 * s;
    text.layout(&n.app, 0, 12.0 * s, tx, y, theme.roles.on_surface_variant, quads);
    y += line_h(12.0 * s) - 12.0 * s + 15.0 * s + 2.0 * s;
    for l in &title {
        text.layout(l, 1, 15.0 * s, tx, y, theme.roles.on_surface, quads);
        y += line_h(15.0 * s);
    }
    y += 14.0 * s - 15.0 * s;
    for l in &body {
        text.layout(l, 0, 14.0 * s, tx, y, theme.roles.on_surface_variant, quads);
        y += line_h(14.0 * s);
    }
    scene.push_text(quads, Some(rect));
    toast.buttons.clear();
    if !named.is_empty() {
        let gap = 6.0 * s;
        let w = (text_w - gap * (named.len() as f32 - 1.0)) / named.len() as f32;
        for (i, (key, label)) in named.into_iter().enumerate() {
            let r = Rect::new(tx + i as f32 * (w + gap), rect.bottom() - 50.0 * s, w, 36.0 * s);
            crate::pane(scene, theme, r, leafy_render::scene::Corners::uniform(r.h * 0.5), theme.roles.container_highest);
            let label = text.fit(label, 1, 13.5 * s, w - 16.0 * s);
            let lw = text.measure(&label, 1, 13.5 * s);
            quads.clear();
            text.layout(&label, 1, 13.5 * s, r.x + (w - lw) * 0.5, r.y + r.h * 0.5 + 4.8 * s, theme.roles.primary, quads);
            scene.push_text(quads, Some(r));
            toast.buttons.push((r, key.clone()));
        }
    }

    let drag_fade = (1.0 - toast.drag.0.abs() / (width * 0.9)).clamp(0.0, 1.0);
    let since = |at: Instant| now.saturating_duration_since(at).as_secs_f32();
    if let Some(chip) = chip.filter(|_| animations) {
        // As the popups: poured out of the bar and drawn back into it.
        let p = crate::morph::spring_progress(true, 0.0, toast.leaving.map_or_else(|| since(toast.shown), |l| l.saturating_duration_since(toast.shown).as_secs_f32()));
        let p = toast.leaving.map_or(p, |l| crate::morph::spring_progress(false, p, since(l)));
        crate::morph::emerge(scene, start, chip, p);
        if toast.drag != (0.0, 0.0) {
            scene.transform_from(start, (rect.x + rect.w * 0.5, rect.y), 1.0, toast.drag.0, toast.drag.1);
            scene.fade_from(start, drag_fade);
        }
        return;
    }
    // Entrance: opacity 200 ms and y −12 → 0 over 260 ms (easeDecel), scale
    // 0.95 → 1 on a spring; the held card follows the pointer.
    let t = now.saturating_duration_since(toast.shown).as_secs_f32();
    let (alpha, dy, sc) = if animations {
        let fade = theme.ease_decel.eval((t / 0.200).clamp(0.0, 1.0));
        let slide = theme.ease_decel.eval((t / 0.260).clamp(0.0, 1.0));
        // Under-damped like SpringAnimation { spring: 4.5; damping: 0.3 }.
        let k = (t * 9.0).min(40.0);
        let spring = 1.0 - (-k * 0.55).exp() * (k * 1.6).cos();
        (fade, -12.0 * s * (1.0 - slide), 0.95 + 0.05 * spring)
    } else {
        (1.0, 0.0, 1.0)
    };
    let alpha = alpha * toast.leaving.map_or(1.0, |l| 1.0 - (since(l) / 0.2).min(1.0));
    scene.transform_from(start, (rect.x + rect.w * 0.5, rect.y), sc, toast.drag.0, dy + toast.drag.1);
    scene.fade_from(start, alpha * drag_fade);
}

/// `ListRow` corners: big where the list meets the card, small where two
/// rows touch (Android 16 grouped list). Values for a 58 px row, a little
/// rounder than Glitter's 22/6, which read as square at rest.
pub const ROW_BIG: f32 = 24.0;
pub const ROW_SMALL: f32 = 10.0;

/// Corner radii for a row `row_h` tall (already scaled). They follow the
/// height, so a taller row (notifications, 76 px) looks as round as a
/// shorter one (power menu, 58 px); the outer one stops at the card's 28.
pub fn row_radii(row_h: f32, scale: f32, theme: &Theme) -> (f32, f32) {
    let k = row_h / 58.0;
    let big = (ROW_BIG * k).min(28.0 * scale);
    (theme.r(big), theme.r(ROW_SMALL * k))
}
/// Fling out after a swipe or "Clear" (Glitter 300 ms InCubic).
pub const ROW_FLING: f32 = 0.30;
/// "Clear": each row leaves 45 ms after the one above it; the list is
/// emptied 650 ms after the click (Glitter `flingT`, `clearT`).
pub const CLEAR_STAGGER: f32 = 0.045;
pub const CLEAR_TIME: f32 = 0.65;
/// Rows enter one after another when the popup opens (38 ms apart, at
/// most 8 steps), fading in 260 ms and growing from 94 % with OutBack.
pub const ENTER_STAGGER: f32 = 0.038;
const ENTER_FADE: f32 = 0.26;
const ENTER_GROW: f32 = 0.38;
/// Horizontal travel before a press becomes a swipe.
const DRAG_SLOP: f32 = 6.0;

#[derive(Clone, Copy, Debug)]
struct Fling {
    t: f32,
    dir: f32,
    from: f32,
}

/// Motion state of one notification row, keyed by notification id.
#[derive(Clone, Debug)]
pub struct RowFx {
    pub id: u32,
    /// 0 = small, 1 = big top / bottom corners.
    top: f32,
    bottom: f32,
    pub dx: f32,
    fling: Option<Fling>,
    /// Seconds since the row started entering (negative = still waiting).
    age: f32,
    /// Last laid-out y and the offset still to travel after a row above it
    /// went away (rows slide up instead of jumping).
    y: Option<f32>,
    y_off: f32,
    hover: f32,
    w: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RowPress {
    pub id: u32,
    pub x: f32,
    pub dx: f32,
    pub dragging: bool,
}

/// What letting go of a row means.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowRelease {
    /// A tap: run the default action (or dismiss).
    Activate(u32),
    /// Swiped far enough: it flies out and is dismissed when gone.
    Fling(u32),
    Cancel,
}

#[derive(Debug, Default)]
pub struct ListTick {
    pub moving: bool,
    /// Rows whose fling ended: dismiss these.
    pub gone: Vec<u32>,
    /// "Clear" finished: empty the list.
    pub cleared: bool,
}

/// How one row is drawn this frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RowStyle {
    pub corners: Corners,
    pub dx: f32,
    pub dy: f32,
    pub alpha: f32,
    pub grow: f32,
    pub hover: f32,
    /// Its own background instead of Glitter's soft one (Android's shade:
    /// a darker, solid rounded card per notification).
    pub bg: Option<Color>,
    /// Android 17's shade: each card is frosted glass over the backdrop,
    /// tinted with the dynamic colours.
    pub glass: Option<leafy_core::glass::Glass>,
}

impl RowStyle {
    pub fn plain(radius: f32) -> RowStyle {
        RowStyle { corners: Corners::uniform(radius), dx: 0.0, dy: 0.0, alpha: 1.0, grow: 1.0, hover: 0.0, bg: None, glass: None }
    }
}

/// The notification list's motion: dynamic corners, swipe to dismiss,
/// staggered entrance, slide-up on removal and the "Clear" cascade.
#[derive(Debug, Default)]
pub struct ListFx {
    pub rows: Vec<RowFx>,
    pub press: Option<RowPress>,
    pub hover: Option<u32>,
    /// A row shown detached without a press (an armed power action).
    pub pinned: Option<u32>,
    clearing: Option<f32>,
    stagger_next: bool,
    moving: bool,
}

fn approach(v: &mut f32, target: f32, rate: f32, dt: f32) {
    let next = *v + (target - *v) * (1.0 - (-dt * rate).exp());
    *v = if (target - next).abs() < 0.002 { target } else { next };
}

impl ListFx {
    /// Popup (re)opened: forget old motion; the rows enter one by one.
    pub fn reset(&mut self) {
        *self = ListFx { stagger_next: true, ..ListFx::default() };
    }

    pub fn clear_all(&mut self) {
        if self.clearing.is_none() {
            self.clearing = Some(0.0);
            self.press = None;
        }
    }

    pub fn clearing(&self) -> bool {
        self.clearing.is_some()
    }

    pub fn is_moving(&self) -> bool {
        // A release starts a fling or a spring-back before the next tick.
        self.moving
            || self.clearing.is_some()
            || self.press.is_some_and(|p| p.dragging)
            || self.rows.iter().any(|f| f.fling.is_some() || f.dx != 0.0)
    }

    fn active(&self, fx: &RowFx) -> bool {
        fx.fling.is_some() || self.press.is_some_and(|p| p.id == fx.id) || self.pinned == Some(fx.id)
    }

    /// Advance the row motion; `ids` and `rects` are the shown rows in
    /// order (newest first) at their resting positions.
    pub fn tick(&mut self, dt: f32, ids: &[u32], rects: &[Rect], animate: bool) -> ListTick {
        let mut out = ListTick::default();
        self.rows.retain(|fx| ids.contains(&fx.id));
        if self.press.is_some_and(|p| !ids.contains(&p.id)) {
            self.press = None;
        }
        if self.hover.is_some_and(|h| !ids.contains(&h)) {
            self.hover = None;
        }
        // New rows, in list order.
        let mut ordered = Vec::with_capacity(ids.len());
        for (i, &id) in ids.iter().enumerate() {
            let fx = match self.rows.iter().position(|f| f.id == id) {
                Some(at) => self.rows[at].clone(),
                None => RowFx {
                    id,
                    top: (i == 0) as u8 as f32,
                    bottom: (i + 1 == ids.len()) as u8 as f32,
                    dx: 0.0,
                    fling: None,
                    age: if self.stagger_next && animate { -(i.min(8) as f32) * ENTER_STAGGER } else if animate { 0.0 } else { 1.0 },
                    y: None,
                    y_off: 0.0,
                    hover: 0.0,
                    w: rects.get(i).map_or(0.0, |r| r.w),
                },
            };
            ordered.push(fx);
        }
        self.rows = ordered;
        self.stagger_next = false;

        if let Some(t) = self.clearing.as_mut() {
            *t += dt;
            let t = *t;
            for (i, fx) in self.rows.iter_mut().enumerate() {
                if fx.fling.is_none() && t >= i as f32 * CLEAR_STAGGER {
                    fx.fling = Some(Fling { t: 0.0, dir: 1.0, from: fx.dx });
                }
            }
            if t >= CLEAR_TIME || self.rows.is_empty() {
                self.clearing = None;
                out.cleared = true;
            }
        }

        let n = self.rows.len();
        let act: Vec<bool> = self.rows.iter().map(|fx| self.active(fx)).collect();
        let press = self.press;
        let hover = self.hover;
        let mut moving = false;
        for (i, fx) in self.rows.iter_mut().enumerate() {
            let rect = rects.get(i).copied().unwrap_or_default();
            fx.w = rect.w;
            if let Some(old) = fx.y {
                if (old - rect.y).abs() > 0.5 && animate {
                    fx.y_off += old - rect.y;
                }
            }
            fx.y = Some(rect.y);
            let top = if i == 0 || act[i] || (i > 0 && act[i - 1]) { 1.0 } else { 0.0 };
            let bottom = if i + 1 == n || act[i] || act.get(i + 1).copied().unwrap_or(false) { 1.0 } else { 0.0 };
            let hover_t = if hover == Some(fx.id) { 1.0 } else { 0.0 };
            if !animate {
                fx.age = 1.0;
                fx.y_off = 0.0;
                fx.top = top;
                fx.bottom = bottom;
                fx.hover = hover_t;
                if fx.fling.is_some() {
                    out.gone.push(fx.id);
                }
                fx.dx = press.filter(|p| p.id == fx.id && p.dragging).map_or(0.0, |p| p.dx);
                continue;
            }
            fx.age += dt;
            approach(&mut fx.y_off, 0.0, 14.0, dt);
            if fx.y_off.abs() < 0.3 {
                fx.y_off = 0.0;
            }
            approach(&mut fx.top, top, 18.0, dt);
            approach(&mut fx.bottom, bottom, 18.0, dt);
            approach(&mut fx.hover, hover_t, 16.0, dt);
            if let Some(f) = fx.fling.as_mut() {
                f.t += dt;
                let p = f.t / ROW_FLING;
                fx.dx = f.from + (f.dir * (rect.w + 40.0) - f.from) * crate::pop::in_cubic(p);
                if p >= 1.0 {
                    out.gone.push(fx.id);
                }
            } else if let Some(p) = press.filter(|p| p.id == fx.id && p.dragging) {
                fx.dx = p.dx;
            } else {
                approach(&mut fx.dx, 0.0, 14.0, dt);
                if fx.dx.abs() < 0.3 {
                    fx.dx = 0.0;
                }
            }
            moving |= fx.age < ENTER_GROW
                || fx.y_off != 0.0
                || fx.dx != 0.0
                || fx.fling.is_some()
                || fx.top != top
                || fx.bottom != bottom
                || fx.hover != hover_t;
        }
        self.moving = moving;
        out.moving = moving || self.clearing.is_some();
        out
    }

    /// Style for the `i`-th of `count` shown rows. `big`/`small` are the
    /// scaled radii (`Theme::r` already applied).
    pub fn style(&self, i: usize, id: u32, count: usize, big: f32, small: f32) -> RowStyle {
        let Some(fx) = self.rows.iter().find(|f| f.id == id) else {
            let top = if i == 0 { big } else { small };
            let bottom = if i + 1 == count { big } else { small };
            return RowStyle { corners: Corners { tl: top, tr: top, br: bottom, bl: bottom }, ..RowStyle::plain(small) };
        };
        let top = small + (big - small) * fx.top;
        let bottom = small + (big - small) * fx.bottom;
        let enter = (fx.age / ENTER_FADE).clamp(0.0, 1.0);
        let fade_in = 1.0 - (1.0 - enter).powi(3);
        let grow = if fx.age >= ENTER_GROW { 1.0 } else { 0.94 + 0.06 * crate::pop::out_back((fx.age / ENTER_GROW).max(0.0)) };
        let swipe = if fx.w > 0.0 { (1.0 - fx.dx.abs() / fx.w).clamp(0.0, 1.0) } else { 1.0 };
        let fling = fx.fling.map_or(1.0, |f| 1.0 - crate::pop::out_cubic(f.t / ENTER_FADE));
        RowStyle {
            corners: Corners { tl: top, tr: top, br: bottom, bl: bottom },
            dx: fx.dx,
            dy: fx.y_off,
            alpha: fade_in * swipe.min(fling),
            grow,
            hover: fx.hover,
            bg: None,
            glass: None,
        }
    }

    pub fn press_row(&mut self, id: u32, x: f32) {
        if self.clearing.is_none() {
            self.press = Some(RowPress { id, x, dx: 0.0, dragging: false });
        }
    }

    /// Pointer motion while a row is held; true when it was consumed.
    pub fn drag(&mut self, x: f32) -> bool {
        let Some(p) = self.press.as_mut() else { return false };
        let dx = x - p.x;
        if !p.dragging && dx.abs() > DRAG_SLOP {
            p.dragging = true;
        }
        if p.dragging {
            p.dx = dx;
        }
        true
    }

    pub fn release(&mut self) -> RowRelease {
        let Some(p) = self.press.take() else { return RowRelease::Cancel };
        if !p.dragging {
            return RowRelease::Activate(p.id);
        }
        if p.dx.abs() > SWIPE_DISMISS {
            if let Some(fx) = self.rows.iter_mut().find(|f| f.id == p.id) {
                fx.dx = p.dx;
                fx.fling = Some(Fling { t: 0.0, dir: p.dx.signum(), from: p.dx });
            }
            return RowRelease::Fling(p.id);
        }
        // Not far enough: it springs back (from where it was dragged to).
        if let Some(fx) = self.rows.iter_mut().find(|f| f.id == p.id) {
            fx.dx = p.dx;
        }
        RowRelease::Cancel
    }
}

/// One 76 px row of the notification list (Glitter `nrow`): disc 42,
/// summary 14 medium, body 13 in `on_surface_variant`.
#[allow(clippy::too_many_arguments)]
pub fn paint_row(
    n: &Notification,
    row: Rect,
    style: RowStyle,
    lines: usize,
    theme: &Theme,
    text: &mut TextEngine,
    quads: &mut Vec<TextQuad>,
    scene: &mut Scene,
    icons: &mut IconCache,
    weight: leafy_core::config::IconWeight,
    scale: f32,
) {
    if style.alpha <= 0.004 {
        return;
    }
    let s = scale;
    let start = scene.cmds.len();
    // Glitter `ListRow`: soft(surface0, 0.6), hover soft(surface1, 0.6).
    let base = style.bg.unwrap_or(theme.roles.container_high.with_alpha(0.6));
    let lit = theme.roles.container_highest.with_alpha(0.7);
    if let Some(glass) = style.glass {
        scene.push_glass_corners(row, style.corners, glass);
        if style.hover > 0.01 {
            scene.push_solid_corners(row, style.corners, lit.with_alpha(0.25 * style.hover));
        }
    } else {
        scene.push_solid_corners(row, style.corners, base.mix(lit, style.hover * 0.6));
        crate::rim(scene, theme, row, style.corners, 1.0);
    }
    let disc = Rect::new(row.x + 12.0 * s, row.y + (row.h - 42.0 * s) * 0.5, 42.0 * s, 42.0 * s);
    paint_icon(scene, text, icons, disc, &n.icon, &n.app, theme, weight);
    let tx = disc.right() + 12.0 * s;
    let tw = row.right() - 14.0 * s - tx;
    let title = wrap_lines(text, &n.title, 1, 14.0 * s, tw, 1);
    let body = wrap_lines(text, &n.body, 0, 13.0 * s, tw, lines.clamp(1, 2));
    let total = 14.0 * s * 1.3 + body.len() as f32 * 13.0 * s * 1.3;
    let mut y = row.y + (row.h - total) * 0.5 + 14.0 * s;
    quads.clear();
    for l in &title {
        text.layout(l, 1, 14.0 * s, tx, y, theme.roles.on_surface, quads);
        y += 14.0 * s * 1.3;
    }
    y += 13.0 * s - 14.0 * s;
    for l in &body {
        text.layout(l, 0, 13.0 * s, tx, y, theme.roles.on_surface_variant, quads);
        y += 13.0 * s * 1.3;
    }
    scene.push_text(quads, Some(row));
    if style.dx != 0.0 || style.dy != 0.0 || style.grow != 1.0 {
        // Glitter grows rows from their left edge.
        scene.transform_from(start, (row.x, row.y + row.h * 0.5), style.grow, style.dx, style.dy);
    }
    if style.alpha < 1.0 {
        scene.fade_from(start, style.alpha);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn swipes_and_taps_map_to_glitter_gestures() {
        assert_eq!(release_kind((130.0, 0.0), true), ToastRelease::Dismiss);
        assert_eq!(release_kind((-111.0, -3.0), false), ToastRelease::Dismiss);
        assert_eq!(release_kind((10.0, -40.0), true), ToastRelease::Hide);
        assert_eq!(release_kind((1.0, 0.0), true), ToastRelease::Activate);
        assert_eq!(release_kind((1.0, 0.0), false), ToastRelease::Hide);
        assert_eq!(release_kind((40.0, 0.0), true), ToastRelease::Cancel);
    }

    fn rects(n: usize) -> Vec<Rect> {
        (0..n).map(|i| Rect::new(0.0, i as f32 * 78.0, 352.0, 76.0)).collect()
    }

    fn settle(list: &mut ListFx, ids: &[u32]) -> ListTick {
        let mut all = ListTick::default();
        for _ in 0..240 {
            let t = list.tick(1.0 / 120.0, ids, &rects(ids.len()), true);
            all.gone.extend(t.gone);
            all.cleared |= t.cleared;
        }
        all
    }

    #[test]
    fn rows_round_only_the_outside_of_the_list() {
        let mut list = ListFx::default();
        let ids = [3, 2, 1];
        settle(&mut list, &ids);
        let c = |i: usize| list.style(i, ids[i], 3, ROW_BIG, ROW_SMALL).corners;
        assert_eq!((c(0).tl, c(0).bl), (ROW_BIG, ROW_SMALL));
        assert_eq!((c(1).tl, c(1).bl), (ROW_SMALL, ROW_SMALL));
        assert_eq!((c(2).tl, c(2).bl), (ROW_SMALL, ROW_BIG));
        let mut one = ListFx::default();
        settle(&mut one, &[9]);
        assert_eq!(one.style(0, 9, 1, ROW_BIG, ROW_SMALL).corners, Corners::uniform(ROW_BIG));
    }

    #[test]
    fn a_held_row_and_its_neighbours_round_up_smoothly() {
        let mut list = ListFx::default();
        let ids = [3, 2, 1];
        settle(&mut list, &ids);
        list.press_row(2, 100.0);
        list.drag(160.0);
        list.tick(1.0 / 120.0, &ids, &rects(3), true);
        let mid = list.style(1, 2, 3, ROW_BIG, ROW_SMALL).corners.tl;
        assert!(mid > ROW_SMALL && mid < ROW_BIG, "morphs, does not jump: {mid}");
        settle(&mut list, &ids);
        assert_eq!(list.style(1, 2, 3, ROW_BIG, ROW_SMALL).corners, Corners::uniform(ROW_BIG));
        assert_eq!(list.style(0, 3, 3, ROW_BIG, ROW_SMALL).corners.bl, ROW_BIG, "the row above detaches");
        assert_eq!(list.style(2, 1, 3, ROW_BIG, ROW_SMALL).corners.tl, ROW_BIG, "the row below detaches");
        assert_eq!(list.style(1, 2, 3, ROW_BIG, ROW_SMALL).dx, 60.0, "the row follows the pointer");
        // A short swipe springs back and the corners close up again.
        assert_eq!(list.release(), RowRelease::Cancel);
        settle(&mut list, &ids);
        let st = list.style(1, 2, 3, ROW_BIG, ROW_SMALL);
        assert_eq!((st.dx, st.corners.tl), (0.0, ROW_SMALL));
    }

    #[test]
    fn a_long_swipe_flings_the_row_and_reports_it_gone() {
        let mut list = ListFx::default();
        let ids = [3, 2, 1];
        settle(&mut list, &ids);
        list.press_row(1, 100.0);
        list.drag(-30.0);
        assert_eq!(list.release(), RowRelease::Fling(1));
        let t = settle(&mut list, &ids);
        assert_eq!(t.gone.first(), Some(&1));
        let st = list.style(2, 1, 3, ROW_BIG, ROW_SMALL);
        assert!(st.dx < -352.0 && st.alpha < 0.01, "{st:?}");
    }

    #[test]
    fn a_tap_activates_and_rows_below_a_removed_one_slide_up() {
        let mut list = ListFx::default();
        settle(&mut list, &[3, 2, 1]);
        list.press_row(3, 50.0);
        list.drag(52.0);
        assert_eq!(list.release(), RowRelease::Activate(3));
        // Row 3 is gone: 2 and 1 move up by one row, smoothly.
        list.tick(1.0 / 120.0, &[2, 1], &rects(2), true);
        let st = list.style(0, 2, 2, ROW_BIG, ROW_SMALL);
        assert!(st.dy > 60.0, "starts where it was: {}", st.dy);
        settle(&mut list, &[2, 1]);
        assert_eq!(list.style(0, 2, 2, ROW_BIG, ROW_SMALL).dy, 0.0);
        assert_eq!(list.style(0, 2, 2, ROW_BIG, ROW_SMALL).corners.tl, ROW_BIG, "new first row rounds its top");
    }

    #[test]
    fn clear_flings_rows_one_after_another() {
        let mut list = ListFx::default();
        let ids = [3, 2, 1];
        settle(&mut list, &ids);
        list.clear_all();
        for _ in 0..6 {
            list.tick(1.0 / 120.0, &ids, &rects(3), true);
        }
        let dx = |list: &ListFx, i: usize| list.style(i, ids[i], 3, ROW_BIG, ROW_SMALL).dx;
        assert!(dx(&list, 0) > 0.0 && dx(&list, 2) == 0.0, "staggered: {} {}", dx(&list, 0), dx(&list, 2));
        let t = settle(&mut list, &ids);
        assert!(t.cleared);
        assert!(!list.clearing());
    }

    #[test]
    fn rows_enter_one_by_one_after_opening() {
        let mut list = ListFx::default();
        list.reset();
        list.tick(1.0 / 120.0, &[3, 2, 1], &rects(3), true);
        let a = |list: &ListFx, i: usize, id: u32| list.style(i, id, 3, ROW_BIG, ROW_SMALL).alpha;
        assert!(a(&list, 0, 3) > a(&list, 2, 1), "{} {}", a(&list, 0, 3), a(&list, 2, 1));
        settle(&mut list, &[3, 2, 1]);
        assert_eq!(a(&list, 2, 1), 1.0);
        assert!(!list.is_moving());
    }

    #[test]
    fn markup_is_stripped() {
        assert_eq!(plain_text("<b>Bold</b> &amp; <a href=\"x\">link</a>"), "Bold & link");
        assert_eq!(plain_text("2 &lt; 3"), "2 < 3");
    }
}
