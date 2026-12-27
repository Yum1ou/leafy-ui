//! Tablet recents (overview) in three styles, with live window thumbnails.
//!
//! The shell lays the cards out and paints what is around them (the blurred
//! backdrop, icons, names, Clear all); the compositor draws every window
//! scaled into its card ([`Thumb`], `Shell::window_thumbs`), so the pictures
//! are live, like Android's.
//!
//! - Android 17 on a tablet (Launcher3 grid overview): the last app big on the
//!   right, older ones in two rows to its left; above each card a pill with
//!   the app's icon and name, joined to one with its options (split screen,
//!   keep, close). "Clear all" past the last column. Flick a card up to close it.
//! - iOS / iPadOS: a deck of overlapping cards that fans out as it scrolls and
//!   snaps card by card, icon and name above each. Flick up to close.
//! - MIUI / HyperOS: a vertical grid, icon and name on a header strip of each
//!   card, a lock (long press) that keeps a card from Clear all, the free
//!   memory on top and a round × at the bottom. Swipe a card sideways to close.
//!
//! Opening recents shrinks the current app into its card; tapping a card
//! grows it back into the window (the compositor fades the real windows out
//! meanwhile, `Shell::windows_alpha`).

use leafy_core::spring::lerp;
use leafy_core::config::{IconWeight, RecentsStyle};
use leafy_core::layout::Rect;
use leafy_core::state::WindowId;
use leafy_core::theme::Theme;
use leafy_core::Color;
use leafy_render::{Scene, TextEngine, TextQuad};
use std::time::{Duration, Instant};

/// Status bar height (tablet status bar, AOSP 24dp).
const STATUS_DP: f32 = 24.0;
/// Finger travel before a press becomes a scroll or a dismiss.
const SLOP_DP: f32 = 8.0;
/// The pills with an app's name and options.
const CHIP_DP: f32 = 36.0;
/// How far in from the corner.
const CHIP_IN: f32 = 8.0;
/// Held this long without moving, a card toggles its lock (MIUI).
const LONG_PRESS_MS: u64 = 500;

/// One app in recents, as the shell hands it over (newest first).
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub id: WindowId,
    /// The app's name (or the window title when no app matches).
    pub name: String,
    /// The window's client area: the thumbnail's aspect and where the
    /// open/close morph starts and ends.
    pub rect: Rect,
    /// Two apps in split screen share a card: each one's id, name and place
    /// (none for an app on its own).
    pub parts: Vec<(WindowId, String, Rect)>,
}

impl Entry {
    /// The apps on this card.
    fn apps(&self) -> Vec<(WindowId, &str, Rect)> {
        if self.parts.is_empty() {
            return vec![(self.id, &self.name, self.rect)];
        }
        self.parts.iter().map(|(id, name, r)| (*id, name.as_str(), *r)).collect()
    }
}

/// The pills over a card (one pair per app): icon and name, and the options.
#[derive(Clone, Debug, PartialEq)]
pub struct Chip {
    /// Index in `Layout::cards`, and which of the card's apps.
    pub card: usize,
    pub part: usize,
    pub id: WindowId,
    /// Empty where the style names the app itself.
    pub name: Rect,
    pub label: String,
    pub options: Rect,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row {
    Split,
    Unsplit,
    Bubble,
    Keep,
    Close,
}

/// The options of one app, open.
#[derive(Clone, Debug)]
pub struct Menu {
    card: WindowId,
    app: WindowId,
    rect: Rect,
    rows: Vec<(Rect, Row)>,
    at: Instant,
}

const MENU_IN: Duration = Duration::from_millis(170);

impl Menu {
    fn t(&self) -> f32 {
        ease(self.at.elapsed().as_secs_f32() / MENU_IN.as_secs_f32())
    }

    /// Unfolds downwards.
    fn shown(&self) -> Rect {
        Rect { h: self.rect.h * (0.3 + 0.7 * self.t()), ..self.rect }
    }
}

/// Where a press landed besides the cards.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Spot {
    Card,
    /// On an app's options (or its name): opens them.
    Chip(WindowId, WindowId),
    Row(Row),
    /// Outside the open options: only closes them.
    Away,
    AllApps,
    Cancel,
}

/// A card as painted (hit tests use the same rects).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Card {
    pub id: WindowId,
    /// Index in the entry list.
    pub index: usize,
    /// The whole card, rounded by `radius` (MIUI: header + picture).
    pub card: Rect,
    /// Where the window's picture goes.
    pub pic: Rect,
    pub radius: f32,
    pub icon: Rect,
    /// Name baseline start, when the style shows it.
    pub label: Option<(f32, f32)>,
    /// The whole card's opacity.
    pub alpha: f32,
    /// Icon, name and header on top of `alpha` (the hero grows out of them).
    pub chrome: f32,
}

/// What the compositor draws for one card: window `id` scaled so its client
/// area fills `rect`, over a `backing` fill of `pic`, all clipped to `clip`
/// (rounded by `radius`) and to the square `bounds`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Thumb {
    pub id: WindowId,
    pub rect: Rect,
    pub pic: Rect,
    pub clip: Rect,
    pub radius: f32,
    pub bounds: Rect,
    pub alpha: f32,
    pub backing: Color,
    /// The window's glass under the picture (blurred wallpaper and tint,
    /// as on screen); `backing` is then left out.
    pub glass: Option<leafy_core::glass::Glass>,
    /// Left out of the picture (the options menu, painted under it) and its
    /// corner radius; `w` 0: none.
    pub hole: (Rect, f32),
    /// The same for the app's pill.
    pub pill: (Rect, f32),
}

/// What a release did.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    None,
    /// Bring this app back (tap on its card).
    Open(WindowId),
    /// The card was flicked away.
    Close(WindowId),
    /// Clear all: these close (locked cards stay).
    CloseAll(Vec<WindowId>),
    /// A tap on the empty backdrop: to the home screen.
    Home,
    /// Both share the screen.
    Pair(WindowId, WindowId),
    /// This app alone on the screen again.
    Unsplit(WindowId),
    /// In a bubble over the others.
    Bubble(WindowId),
    /// The other half comes from all apps.
    AllApps(WindowId),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Axis {
    Scroll,
    Dismiss,
}

#[derive(Clone, Debug)]
struct Press {
    x: f32,
    y: f32,
    at: Instant,
    card: Option<WindowId>,
    clear: bool,
    spot: Spot,
    axis: Option<Axis>,
    scroll0: f32,
    /// Last sample along the active axis, for the release velocity.
    last: (f32, Instant),
    /// Px/s along the active axis.
    vel: f32,
    /// The long press already fired.
    held: bool,
}

/// A card flying off after a dismiss.
#[derive(Clone, Copy, Debug)]
struct Gone {
    id: WindowId,
    /// Where it was, without the offset.
    base: Card,
    off: f32,
    vel: f32,
    since: Instant,
}

/// Geometry of one style for one screen, before scrolling.
#[derive(Clone, Copy, Debug)]
struct Geom {
    style: RecentsStyle,
    area: Rect,
    s: f32,
    /// Android: the big card; iOS: the deck card; MIUI: one grid card.
    main: Rect,
    /// Android: one grid card.
    grid: (f32, f32),
    /// Android: row gap (an icon fits), column gap; MIUI: both gaps.
    gap: (f32, f32),
    /// MIUI: columns and header height.
    cols: usize,
    header: f32,
    /// Where cards are visible (MIUI: between the memory line and the ×).
    bounds: Rect,
}

#[derive(Clone, Debug, Default)]
pub struct Layout {
    pub cards: Vec<Card>,
    /// Android "Clear all" pill or MIUI round ×.
    pub clear: Option<Rect>,
    /// MIUI free-memory line: centre x and baseline.
    pub memory: Option<(f32, f32)>,
    pub bounds: Rect,
    pub max_scroll: f32,
    /// iOS: finger px per card.
    pub step: f32,
    /// Back-to-front paint order (indices into `cards`).
    pub order: Vec<usize>,
    pub chips: Vec<Chip>,
    /// Picking the other half: the whole pill, "All apps" and the ×.
    pub banner: Option<(Rect, Rect, Rect)>,
}

#[derive(Clone, Debug, Default)]
pub struct Recents {
    /// Px along the scroll axis (Android/iOS: rightwards reveals older apps;
    /// MIUI: downwards).
    pub scroll: f32,
    vel: f32,
    /// iOS: the card position the deck is settling on.
    snap: Option<f32>,
    press: Option<Press>,
    /// The card under the finger and how far it was dragged off.
    drag: Option<(WindowId, f32)>,
    /// Cards let go short of the threshold, sliding back.
    settle: Vec<(WindowId, f32)>,
    gone: Vec<Gone>,
    /// Shown (continuous) index of every card: they glide into the gap a
    /// closed card leaves.
    shown: Vec<(WindowId, f32)>,
    /// Kept from Clear all (MIUI lock).
    pub pinned: Vec<WindowId>,
    /// The app that grows out of (or shrinks into) its card while recents
    /// opens or closes.
    pub hero: Option<WindowId>,
    /// GB available and total, read when recents opens.
    memory: Option<(f32, f32)>,
    pub layout: Layout,
    clear_down: bool,
    menu: Option<Menu>,
    /// This app waits for the other half of the split screen.
    pub picking: Option<WindowId>,
}

fn lerp_rect(a: Rect, b: Rect, t: f32) -> Rect {
    Rect::new(lerp(a.x, b.x, t), lerp(a.y, b.y, t), lerp(a.w, b.w, t), lerp(a.h, b.h, t))
}

/// `r` moved with the transform that takes `from` onto `to`.
fn map_rect(r: Rect, from: Rect, to: Rect) -> Rect {
    let k = if from.w > 0.0 { to.w / from.w } else { 1.0 };
    Rect::new(to.x + (r.x - from.x) * k, to.y + (r.y - from.y) * k, r.w * k, r.h * k)
}

fn ease(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t) * (1.0 - t)
}

impl Geom {
    fn new(style: RecentsStyle, screen: Rect, scale: f32) -> Self {
        let s = scale;
        let top = screen.y + STATUS_DP * s;
        let bottom = screen.bottom() - crate::tablet::nav_height(s);
        let area = Rect::new(screen.x, top, screen.w, (bottom - top).max(1.0));
        let aspect = (area.w / area.h).clamp(0.4, 3.0);
        let mut g = Geom {
            style,
            area,
            s,
            main: Rect::default(),
            grid: (0.0, 0.0),
            gap: (0.0, 0.0),
            cols: 1,
            header: 0.0,
            bounds: screen,
        };
        match style {
            RecentsStyle::Android => {
                // The split screen's prompt is kept free under the big one.
                let above = 26.0 * s;
                let below = 56.0 * s;
                let h0 = (area.h - above - below).max(40.0 * s);
                let (mut w, mut h) = (h0 * aspect, h0);
                if w > area.w * 0.6 {
                    w = area.w * 0.6;
                    h = w / aspect;
                }
                let y = area.y + above + (h0 - h) * 0.5;
                g.main = Rect::new(area.right() - 64.0 * s - w, y, w, h);
                // Two rows in the same height.
                let row_gap = 24.0 * s;
                let gh = ((h - row_gap) * 0.5).max(20.0 * s);
                g.grid = (gh * aspect, gh);
                g.gap = (row_gap, 24.0 * s);
            }
            RecentsStyle::Ios => {
                let label = 44.0 * s;
                let mut h = (area.h - label - 64.0 * s) * 0.88;
                let mut w = h * aspect;
                if w > area.w * 0.56 {
                    w = area.w * 0.56;
                    h = w / aspect;
                }
                let x = area.x + (area.w - w) * 0.5 + w * 0.18;
                let y = area.y + (area.h - h) * 0.5 + label * 0.5;
                g.main = Rect::new(x, y, w, h);
            }
            RecentsStyle::Miui => {
                let side = 32.0 * s;
                let gap = 20.0 * s;
                let cols = (((area.w - 2.0 * side + gap) / (300.0 * s + gap)).floor() as usize).clamp(2, 4);
                let w = (area.w - 2.0 * side - (cols - 1) as f32 * gap) / cols as f32;
                let header = 40.0 * s;
                g.cols = cols;
                g.header = header;
                g.gap = (gap, gap);
                g.main = Rect::new(area.x + side, 0.0, w, header + w / aspect);
                let top = 48.0 * s;
                let bottom = (56.0 + 48.0) * s;
                g.bounds = Rect::new(area.x, area.y + top, area.w, (area.h - top - bottom).max(1.0));
            }
        }
        g
    }

    /// Card of slot `i` of `n`, before scrolling (Android and MIUI).
    fn slot(&self, i: usize, n: usize) -> Rect {
        let s = self.s;
        match self.style {
            RecentsStyle::Android => {
                let m = if n <= 1 {
                    Rect::new(self.area.x + (self.area.w - self.main.w) * 0.5, self.main.y, self.main.w, self.main.h)
                } else {
                    self.main
                };
                if i == 0 {
                    return m;
                }
                let k = ((i - 1) / 2) as f32;
                let row = ((i - 1) % 2) as f32;
                let (gw, gh) = self.grid;
                Rect::new(m.x - 32.0 * s - (k + 1.0) * gw - k * self.gap.1, m.y + row * (gh + self.gap.0), gw, gh)
            }
            RecentsStyle::Miui => {
                let cols = self.cols.min(n.max(1));
                let row_w = cols as f32 * self.main.w + (cols - 1) as f32 * self.gap.0;
                let x0 = self.area.x + (self.area.w - row_w) * 0.5;
                let (col, row) = ((i % self.cols) as f32, (i / self.cols) as f32);
                Rect::new(
                    x0 + col * (self.main.w + self.gap.0),
                    self.bounds.y + 8.0 * s + row * (self.main.h + self.gap.1),
                    self.main.w,
                    self.main.h,
                )
            }
            RecentsStyle::Ios => self.main,
        }
    }

    /// The slot for a continuous index (a card gliding between places).
    fn place(&self, f: f32, n: usize) -> Rect {
        let f = f.max(0.0);
        let a = f.floor() as usize;
        let t = f - a as f32;
        if t < 0.001 {
            self.slot(a, n)
        } else {
            lerp_rect(self.slot(a, n), self.slot(a + 1, n), t)
        }
    }

    /// iOS deck: the card at depth `p` (0 in front, older ones to the left,
    /// each showing less of itself) and its opacity.
    fn deck(&self, p: f32) -> (Rect, f32) {
        const R: f32 = 0.62;
        let m = self.main;
        let x = if p >= 0.0 { m.x - 0.5 * m.w * (1.0 - R.powf(p)) / (1.0 - R) } else { m.x - p * m.w * 1.1 };
        let sc = 1.0 - 0.035 * p.clamp(0.0, 4.0);
        let (w, h) = (m.w * sc, m.h * sc);
        let alpha = if p > 3.0 { (4.0 - p).clamp(0.0, 1.0) } else { 1.0 };
        (Rect::new(x + (m.w - w) * 0.5, m.y + (m.h - h) * 0.5, w, h), alpha)
    }

    fn step(&self) -> f32 {
        (self.main.w * 0.5).max(1.0)
    }

    fn radius(&self, card: Rect) -> f32 {
        let s = self.s;
        match self.style {
            RecentsStyle::Android => (card.w / self.area.w * 48.0 * s).clamp(12.0 * s, 24.0 * s),
            RecentsStyle::Ios => 22.0 * s * (card.w / self.main.w.max(1.0)),
            RecentsStyle::Miui => 18.0 * s,
        }
    }

    fn horizontal(&self) -> bool {
        self.style != RecentsStyle::Miui
    }

    /// Icon, name and picture of a card at `card`.
    fn decorate(&self, card: Rect, alpha: f32, index: usize, id: WindowId) -> Card {
        let s = self.s;
        let radius = self.radius(card);
        let base = Card { id, index, card, pic: card, radius, icon: Rect::default(), label: None, alpha, chrome: 1.0 };
        match self.style {
            RecentsStyle::Android => {
                let i = CHIP_DP * s;
                Card { icon: Rect::new(card.x + CHIP_IN * s, card.y + CHIP_IN * s, i, i), ..base }
            }
            RecentsStyle::Ios => {
                let i = 28.0 * s;
                let icon = Rect::new(card.x, card.y - 10.0 * s - i, i, i);
                Card { icon, label: Some((icon.right() + 8.0 * s, icon.y + i * 0.5 + 5.5 * s)), ..base }
            }
            RecentsStyle::Miui => {
                let h = self.header;
                let i = 22.0 * s;
                let icon = Rect::new(card.x + 12.0 * s, card.y + (h - i) * 0.5, i, i);
                Card {
                    icon,
                    label: Some((icon.right() + 8.0 * s, card.y + h * 0.5 + 5.0 * s)),
                    pic: Rect::new(card.x, card.y + h, card.w, (card.h - h).max(1.0)),
                    ..base
                }
            }
        }
    }
}

impl Recents {
    pub fn is_pressed(&self) -> bool {
        self.press.is_some()
    }

    /// Recents opened: start at the current app (the `hero`).
    pub fn opened(&mut self, hero: Option<WindowId>) {
        let pinned = std::mem::take(&mut self.pinned);
        // (The options and the picking go too.)
        *self = Recents { pinned, hero, memory: read_memory(), ..Default::default() };
    }

    fn offset(&self, id: WindowId) -> f32 {
        if let Some((d, off)) = self.drag {
            if d == id {
                return off;
            }
        }
        self.settle.iter().find(|s| s.0 == id).map(|s| s.1).unwrap_or(0.0)
    }

    /// Lay the cards out (and keep them for hits). `t` is the open
    /// animation, 0 closed … 1 open.
    pub fn update(&mut self, style: RecentsStyle, screen: Rect, scale: f32, entries: &[Entry], t: f32) {
        let g = Geom::new(style, screen, scale);
        let live: Vec<&Entry> = entries.iter().filter(|e| Some(e.id) != self.picking && !self.gone.iter().any(|g| g.id == e.id)).collect();
        let n = live.len();
        let e = ease(t);
        let mut cards = Vec::with_capacity(entries.len());
        for (i, entry) in live.iter().enumerate() {
            let f = self.shown.iter().find(|s| s.0 == entry.id).map(|s| s.1).unwrap_or(i as f32);
            let (mut card, mut alpha) = match style {
                RecentsStyle::Ios => g.deck(f - self.scroll / g.step()),
                RecentsStyle::Android => {
                    let r = g.place(f, n);
                    (Rect::new(r.x + self.scroll, r.y, r.w, r.h), 1.0)
                }
                RecentsStyle::Miui => {
                    let r = g.place(f, n);
                    (Rect::new(r.x, r.y - self.scroll, r.w, r.h), 1.0)
                }
            };
            let off = self.offset(entry.id);
            let span = if g.horizontal() { card.h } else { card.w };
            if g.horizontal() {
                card.y += off;
            } else {
                card.x += off;
            }
            alpha *= 1.0 - (off.abs() / (span * 1.2)).clamp(0.0, 1.0);
            // Its place in the whole list: icons and names go by it.
            let index = entries.iter().position(|e| e.id == entry.id).unwrap_or(i);
            cards.push(Card { index, ..g.decorate(card, alpha, i, entry.id) });
        }
        for gone in &self.gone {
            let b = gone.base;
            let (dx, dy) = if g.horizontal() { (0.0, gone.off) } else { (gone.off, 0.0) };
            let shift = |r: Rect| Rect::new(r.x + dx, r.y + dy, r.w, r.h);
            let span = if g.horizontal() { b.card.h } else { b.card.w };
            cards.push(Card {
                card: shift(b.card),
                pic: shift(b.pic),
                icon: shift(b.icon),
                label: b.label.map(|(x, y)| (x + dx, y + dy)),
                alpha: 1.0 - (gone.off.abs() / (span * 1.2)).clamp(0.0, 1.0),
                ..b
            });
        }
        let mut clear = None;
        let mut memory = None;
        let mut max_scroll = 0.0;
        match style {
            RecentsStyle::Android if n > 0 => {
                let cols = n.saturating_sub(1).div_ceil(2) as f32;
                let first = g.slot(0, n);
                let left = if n > 1 { first.x - 32.0 * scale - cols * g.grid.0 - (cols - 1.0).max(0.0) * g.gap.1 } else { first.x };
                let (cw, ch) = (148.0 * scale, 40.0 * scale);
                let x = left - 48.0 * scale - cw;
                clear = Some(Rect::new(x + self.scroll, first.y + (first.h - ch) * 0.5, cw, ch));
                max_scroll = (g.area.x + 32.0 * scale - x).max(0.0);
            }
            RecentsStyle::Ios => max_scroll = n.saturating_sub(1) as f32 * g.step(),
            RecentsStyle::Miui if n > 0 => {
                let d = 56.0 * scale;
                clear = Some(Rect::new(g.area.x + (g.area.w - d) * 0.5, g.area.bottom() - 24.0 * scale - d, d, d));
                let rows = n.div_ceil(g.cols) as f32;
                let content = rows * g.main.h + (rows - 1.0).max(0.0) * g.gap.1 + 16.0 * scale;
                max_scroll = (content - g.bounds.h).max(0.0);
            }
            _ => {}
        }
        if style == RecentsStyle::Miui {
            memory = Some((g.area.x + g.area.w * 0.5, g.area.y + 30.0 * scale));
        }
        // Opening / closing: the hero morphs between its window and its
        // card, the others slide in and fade.
        if e < 0.999 {
            for c in cards.iter_mut() {
                if self.hero == Some(c.id) {
                    if let Some(entry) = entries.iter().find(|en| en.id == c.id) {
                        let pic = lerp_rect(entry.rect, c.pic, e);
                        let from = c.pic;
                        c.card = map_rect(c.card, from, pic);
                        c.icon = map_rect(c.icon, from, pic);
                        c.label = c.label.map(|(x, y)| {
                            let p = map_rect(Rect::new(x, y, 0.0, 0.0), from, pic);
                            (p.x, p.y)
                        });
                        c.pic = pic;
                        c.radius *= e;
                        c.chrome = e;
                    }
                } else if g.horizontal() {
                    let d = (1.0 - e) * 0.3 * c.card.w;
                    c.card.x -= d;
                    c.pic.x -= d;
                    c.icon.x -= d;
                    c.label = c.label.map(|(x, y)| (x - d, y));
                    c.alpha *= e;
                } else {
                    let d = (1.0 - e) * 48.0 * scale;
                    c.card.y += d;
                    c.pic.y += d;
                    c.icon.y += d;
                    c.label = c.label.map(|(x, y)| (x, y + d));
                    c.alpha *= e;
                }
            }
        }
        // iOS paints by depth (older behind); a dragged card goes on top.
        let mut order: Vec<usize> = (0..cards.len()).collect();
        if style == RecentsStyle::Ios {
            order.sort_by(|&a, &b| cards[b].index.cmp(&cards[a].index));
        }
        let lifted = self.drag.map(|d| d.0).or(self.hero.filter(|_| e < 0.999));
        if let Some(id) = lifted {
            if let Some(pos) = order.iter().position(|&k| cards[k].id == id) {
                let k = order.remove(pos);
                order.push(k);
            }
        }
        if self.picking.is_some() {
            clear = None;
        }
        if self.menu.as_ref().is_some_and(|m| !cards.iter().any(|c| c.id == m.card)) {
            self.menu = None;
        }
        self.layout = Layout { cards, clear, memory, bounds: g.bounds, max_scroll, step: g.step(), order, chips: Vec::new(), banner: None };
    }

    /// The pills over the cards and the split screen's prompt (their widths
    /// follow the text), after `update`.
    pub fn update_chips(&mut self, style: RecentsStyle, screen: Rect, scale: f32, entries: &[Entry], text: &TextEngine) {
        let s = scale;
        let mut chips = Vec::new();
        for (k, c) in self.layout.cards.iter().enumerate() {
            let Some(entry) = entries.get(c.index) else { continue };
            let apps = entry.apps();
            for (part, (id, name, r)) in apps.iter().enumerate() {
                if style != RecentsStyle::Android {
                    // Icon and name are the card's own: only the options.
                    if part > 0 {
                        continue;
                    }
                    let d = 32.0 * s;
                    let options = Rect::new(c.card.right() - d - 4.0 * s, c.icon.y + (c.icon.h - d) * 0.5, d, d);
                    chips.push(Chip { card: k, part, id: *id, name: Rect::default(), label: String::new(), options });
                    continue;
                }
                let over = part_rect(*r, entry.rect, c.pic);
                let (h, joint, ow) = (CHIP_DP * s, 2.0 * s, 34.0 * s);
                let lead = (8.0 + 22.0 + 7.0) * s;
                let tail = 12.0 * s;
                let max = (over.w - ow - joint - 2.0 * CHIP_IN * s).max(h + 2.0 * s);
                let label = if max > lead + tail + 24.0 * s { text.fit(name, 1, 14.0 * s, max - lead - tail) } else { String::new() };
                let w = if label.is_empty() { h + 2.0 * s } else { lead + text.measure(&label, 1, 14.0 * s) + tail };
                // On the picture's top left corner, as Android 17.
                let x = over.x.max(c.card.x) + CHIP_IN * s;
                let y = over.y.max(c.card.y) + CHIP_IN * s;
                chips.push(Chip { card: k, part, id: *id, name: Rect::new(x, y, w, h), label, options: Rect::new(x + w + joint, y, ow, h) });
            }
        }
        self.layout.chips = chips;
        if self.picking.is_some() {
            let h = 48.0 * s;
            let msg = text.measure(leafy_core::i18n::t("Choose the other app"), 1, 14.0 * s);
            let all_w = text.measure(leafy_core::i18n::t("All apps"), 1, 14.0 * s) + 32.0 * s;
            let w = (12.0 + 28.0 + 10.0) * s + msg + 14.0 * s + all_w + 4.0 * s + 40.0 * s + 4.0 * s;
            let r = Rect::new(screen.x + (screen.w - w) * 0.5, screen.bottom() - crate::tablet::nav_height(s) - 4.0 * s - h, w, h);
            let x = Rect::new(r.right() - 44.0 * s, r.y + 4.0 * s, 40.0 * s, 40.0 * s);
            self.layout.banner = Some((r, Rect::new(x.x - 4.0 * s - all_w, r.y + 4.0 * s, all_w, 40.0 * s), x));
        }
    }

    fn open_menu(&mut self, card: WindowId, app: WindowId, scale: f32) {
        let s = scale;
        let Some(chip) = self.layout.chips.iter().find(|c| c.id == app) else { return };
        let whole = if chip.name.is_empty() { chip.options } else { Rect::new(chip.name.x, chip.name.y, chip.options.right() - chip.name.x, chip.name.h) };
        let pair = self.layout.chips.iter().filter(|c| c.card == chip.card).count() > 1;
        let rows = [if pair { Row::Unsplit } else { Row::Split }, Row::Bubble, Row::Keep, Row::Close];
        let (w, h, gap) = (232.0 * s, 52.0 * s, 4.0 * s);
        let b = self.layout.bounds;
        let x = whole.x.clamp(b.x + 8.0 * s, (b.right() - w - 8.0 * s).max(b.x));
        let full = (h + gap) * rows.len() as f32 - gap;
        let y = (whole.bottom() + 6.0 * s).min(b.bottom() - full - 8.0 * s);
        self.menu = Some(Menu {
            card,
            app,
            rect: Rect::new(x, y, w, full),
            rows: rows.into_iter().enumerate().map(|(i, r)| (Rect::new(x, y + i as f32 * (h + gap), w, h), r)).collect(),
            at: Instant::now(),
        });
    }

    /// This card is flying off after a flick.
    pub fn flew(&self, id: WindowId) -> bool {
        self.gone.iter().any(|g| g.id == id)
    }

    /// Back: out of the options, then out of picking. `false`: nothing to leave.
    pub fn back(&mut self) -> bool {
        self.menu.take().is_some() || self.picking.take().is_some()
    }

    fn spot_at(&self, x: f32, y: f32) -> Spot {
        if let Some(m) = &self.menu {
            return m.rows.iter().find(|(r, _)| r.contains(x, y)).map_or(Spot::Away, |r| Spot::Row(r.1));
        }
        if let Some((all, all_apps, cross)) = self.layout.banner {
            if all_apps.contains(x, y) {
                return Spot::AllApps;
            }
            if cross.contains(x, y) {
                return Spot::Cancel;
            }
            if all.contains(x, y) {
                return Spot::Away;
            }
        }
        // Picking: the whole card is the choice.
        if self.picking.is_none() {
            for c in &self.layout.chips {
                let Some(card) = self.layout.cards.get(c.card) else { continue };
                if card.alpha > 0.3 && (c.options.contains(x, y) || c.name.contains(x, y)) && !self.gone.iter().any(|g| g.id == card.id) {
                    return Spot::Chip(card.id, c.id);
                }
            }
        }
        Spot::Card
    }

    fn act(&mut self, row: Row) -> Event {
        let Some(m) = self.menu.take() else { return Event::None };
        match row {
            Row::Split => {
                self.scroll = 0.0;
                self.vel = 0.0;
                // Nothing else is open: the other one from all apps.
                if self.layout.cards.iter().all(|c| c.id == m.card) {
                    return Event::AllApps(m.app);
                }
                self.picking = Some(m.app);
                Event::None
            }
            Row::Unsplit => Event::Unsplit(m.app),
            Row::Bubble => Event::Bubble(m.app),
            Row::Keep => {
                match self.pinned.iter().position(|x| *x == m.card) {
                    Some(i) => {
                        self.pinned.remove(i);
                    }
                    None => self.pinned.push(m.card),
                }
                Event::None
            }
            Row::Close => Event::Close(m.app),
        }
    }

    /// Thumbnails for the compositor, back to front.
    pub fn thumbs(&self, entries: &[Entry], backing: Color, glass: Option<leafy_core::glass::Glass>) -> Vec<Thumb> {
        let mut out = Vec::with_capacity(self.layout.order.len());
        for &k in &self.layout.order {
            let c = &self.layout.cards[k];
            if c.alpha <= 0.004 {
                continue;
            }
            let Some(entry) = entries.iter().find(|e| e.id == c.id) else { continue };
            // The options open over the pictures.
            let menu = self.menu.as_ref().map(Menu::shown);
            let hole = |over: Rect| menu.filter(|m| m.intersects(&over)).map_or((Rect::default(), 0.0), |m| (m, MENU_ROUND * m.w / 232.0));
            // The pill too; it grows out of the picture as the names come.
            let pill = |id: WindowId| {
                let none = (Rect::default(), 0.0);
                self.layout.chips.iter().find(|h| h.card == k && h.id == id && !h.name.is_empty()).map_or(none, |h| {
                    let t = (c.alpha * c.chrome).clamp(0.0, 1.0);
                    let r = Rect::new(h.name.x, h.name.y, h.options.right() - h.name.x, h.name.h);
                    let r = Rect::new(r.x + r.w * (1.0 - t) * 0.5, r.y + r.h * (1.0 - t) * 0.5, r.w * t, r.h * t);
                    if t < 0.05 { none } else { (r, r.h * 0.5) }
                })
            };
            if !entry.parts.is_empty() {
                for (id, _, r) in &entry.parts {
                    let rect = part_rect(*r, entry.rect, c.pic);
                    let x = rect.x.max(c.pic.x);
                    let y = rect.y.max(c.pic.y);
                    let clip = Rect::new(x, y, (rect.right().min(c.pic.right()) - x).max(0.0), (rect.bottom().min(c.pic.bottom()) - y).max(0.0));
                    let hole = hole(clip);
                    let glass = glass.filter(|_| hole.0.is_empty());
                    out.push(Thumb { id: *id, rect, pic: clip, clip, radius: c.radius * 0.7, bounds: self.layout.bounds, alpha: c.alpha, backing, glass, hole, pill: pill(*id) });
                }
                continue;
            }
            let (ww, wh) = (entry.rect.w.max(1.0), entry.rect.h.max(1.0));
            // The whole window, centred in its picture.
            let f = (c.pic.w / ww).min(c.pic.h / wh);
            let (w, h) = (ww * f, wh * f);
            let rect = Rect::new(c.pic.x + (c.pic.w - w) * 0.5, c.pic.y + (c.pic.h - h) * 0.5, w, h);
            let hole = hole(c.card);
            let glass = glass.filter(|_| hole.0.is_empty());
            out.push(Thumb { id: c.id, rect, pic: c.pic, clip: c.card, radius: c.radius, bounds: self.layout.bounds, alpha: c.alpha, backing, glass, hole, pill: pill(c.id) });
        }
        out
    }

    fn card_at(&self, x: f32, y: f32) -> Option<WindowId> {
        if !self.layout.bounds.contains(x, y) {
            return None;
        }
        self.layout
            .order
            .iter()
            .rev()
            .map(|&k| &self.layout.cards[k])
            .find(|c| c.alpha > 0.3 && !self.gone.iter().any(|g| g.id == c.id) && (c.card.contains(x, y) || c.icon.contains(x, y)))
            .map(|c| c.id)
    }

    pub fn press(&mut self, x: f32, y: f32, now: Instant) {
        let spot = self.spot_at(x, y);
        let clear = spot == Spot::Card && self.layout.clear.is_some_and(|r| r.contains(x, y));
        self.clear_down = clear;
        self.vel = 0.0;
        self.snap = None;
        self.press = Some(Press {
            x,
            y,
            at: now,
            card: match spot {
                Spot::Card if !clear => self.card_at(x, y),
                Spot::Chip(card, _) => Some(card),
                _ => None,
            },
            clear,
            spot,
            axis: None,
            scroll0: self.scroll,
            last: (0.0, now),
            vel: 0.0,
            held: false,
        });
    }

    pub fn motion(&mut self, style: RecentsStyle, x: f32, y: f32, now: Instant, scale: f32) {
        let horizontal = style != RecentsStyle::Miui;
        let max = self.layout.max_scroll;
        let Some(p) = self.press.as_mut() else { return };
        // The options and the prompt hold still.
        if !matches!(p.spot, Spot::Card | Spot::Chip(..)) {
            return;
        }
        let (dx, dy) = (x - p.x, y - p.y);
        let (along, across) = if horizontal { (dx, dy) } else { (dy, dx) };
        if p.axis.is_none() {
            if p.held || dx.abs().max(dy.abs()) < SLOP_DP * scale {
                return;
            }
            p.axis = Some(if across.abs() > along.abs() && p.card.is_some() { Axis::Dismiss } else { Axis::Scroll });
            p.clear = false;
            self.clear_down = false;
            let v = if p.axis == Some(Axis::Dismiss) { across } else { along };
            p.last = (v, now);
        }
        let value = if p.axis == Some(Axis::Dismiss) { across } else { along };
        let dt = now.duration_since(p.last.1).as_secs_f32();
        if dt > 0.004 {
            let v = (value - p.last.0) / dt;
            p.vel = p.vel * 0.3 + v * 0.7;
            p.last = (value, now);
        }
        match p.axis {
            Some(Axis::Scroll) => {
                // MIUI scrolls with the finger going up; the rest rightwards.
                let raw = if horizontal { p.scroll0 + along } else { p.scroll0 - along };
                self.scroll = rubber(raw, max, 120.0 * scale);
            }
            Some(Axis::Dismiss) => {
                if let Some(id) = p.card {
                    // Up on Android/iOS (down only resists); either side on MIUI.
                    let off = if horizontal && across > 0.0 { across * 0.2 } else { across };
                    self.settle.retain(|s| s.0 != id);
                    self.drag = Some((id, off));
                }
            }
            None => {}
        }
    }

    pub fn release(&mut self, style: RecentsStyle, x: f32, y: f32, now: Instant, scale: f32) -> Event {
        let Some(p) = self.press.take() else { return Event::None };
        self.clear_down = false;
        let horizontal = style != RecentsStyle::Miui;
        if p.axis.is_none() && !p.held {
            match p.spot {
                Spot::Card => {}
                Spot::Chip(card, app) => {
                    self.open_menu(card, app, scale);
                    return Event::None;
                }
                Spot::Row(row) => return if self.spot_at(x, y) == p.spot { self.act(row) } else { Event::None },
                Spot::Away => {
                    self.menu = None;
                    return Event::None;
                }
                Spot::AllApps => return self.picking.take().map_or(Event::None, Event::AllApps),
                Spot::Cancel => {
                    self.picking = None;
                    return Event::None;
                }
            }
        }
        match p.axis {
            None if p.held => Event::None,
            None => {
                if p.clear && self.layout.clear.is_some_and(|r| r.contains(x, y)) {
                    let ids = self.layout.cards.iter().map(|c| c.id).filter(|id| !self.pinned.contains(id)).collect();
                    return Event::CloseAll(ids);
                }
                match p.card {
                    Some(id) => {
                        self.hero = Some(id);
                        if let Some(first) = self.picking.take() {
                            return Event::Pair(first, id);
                        }
                        Event::Open(id)
                    }
                    None if self.picking.take().is_some() => Event::None,
                    None => Event::Home,
                }
            }
            Some(Axis::Scroll) => {
                let v = if horizontal { p.vel } else { -p.vel };
                let v = v.clamp(-6000.0 * scale, 6000.0 * scale);
                if style == RecentsStyle::Ios {
                    // Card by card, thrown a few cards at most.
                    let step = self.layout.step.max(1.0);
                    let target = ((self.scroll + v * 0.18) / step).round() * step;
                    self.snap = Some(target.clamp(0.0, self.layout.max_scroll));
                } else {
                    self.vel = v;
                }
                Event::None
            }
            Some(Axis::Dismiss) => {
                let Some((id, off)) = self.drag.take() else { return Event::None };
                let Some(base) = self.layout.cards.iter().find(|c| c.id == id).copied() else { return Event::None };
                let span = if horizontal { base.card.h } else { base.card.w };
                let toward = p.vel.signum() == off.signum() && off != 0.0;
                let allowed = off < 0.0 || !horizontal;
                if allowed && ((toward && p.vel.abs() > 900.0 * scale) || off.abs() > span * 0.35) {
                    let speed = if toward { p.vel.abs() } else { 0.0 }.max(2400.0 * scale);
                    let mut base = base;
                    // Without the drag offset: `off` carries it.
                    if horizontal {
                        base.card.y -= off;
                        base.pic.y -= off;
                        base.icon.y -= off;
                        base.label = base.label.map(|(x, y)| (x, y - off));
                    } else {
                        base.card.x -= off;
                        base.pic.x -= off;
                        base.icon.x -= off;
                        base.label = base.label.map(|(x, y)| (x - off, y));
                    }
                    base.alpha = 1.0;
                    self.gone.push(Gone { id, base, off, vel: off.signum() * speed, since: now });
                    self.shown.retain(|s| s.0 != id);
                    return Event::Close(id);
                }
                self.settle.push((id, off));
                Event::None
            }
        }
    }

    /// Advance flings, snaps, flying cards and gliding slots; `true` while
    /// anything moves.
    pub fn tick(&mut self, style: RecentsStyle, entries: &[Entry], now: Instant, dt: f32, scale: f32, animate: bool) -> bool {
        let dt = dt.clamp(0.0, 0.05);
        let k = if animate { 1.0 - (-dt * 14.0).exp() } else { 1.0 };
        let mut moving = self.menu.as_ref().is_some_and(|m| m.at.elapsed() < MENU_IN + Duration::from_millis(40));
        if let Some(p) = self.press.as_mut() {
            moving = true;
            if style == RecentsStyle::Miui
                && p.axis.is_none()
                && p.spot == Spot::Card
                && !p.held
                && now.duration_since(p.at) >= Duration::from_millis(LONG_PRESS_MS)
            {
                if let Some(id) = p.card {
                    p.held = true;
                    match self.pinned.iter().position(|x| *x == id) {
                        Some(i) => {
                            self.pinned.remove(i);
                        }
                        None => self.pinned.push(id),
                    }
                }
            }
        } else {
            let max = self.layout.max_scroll;
            if self.vel != 0.0 {
                self.scroll += self.vel * dt;
                let out = self.scroll < 0.0 || self.scroll > max;
                self.vel *= (-dt * if out { 20.0 } else { 3.5 }).exp();
                if self.vel.abs() < 40.0 * scale {
                    self.vel = 0.0;
                }
                moving = true;
            }
            let target = match self.snap {
                Some(t) => Some(t),
                None if self.vel.abs() < 300.0 * scale && (self.scroll < 0.0 || self.scroll > max) => Some(self.scroll.clamp(0.0, max)),
                None => None,
            };
            if let Some(target) = target {
                self.vel = 0.0;
                let ks = if animate { 1.0 - (-dt * 12.0).exp() } else { 1.0 };
                self.scroll += (target - self.scroll) * ks;
                if (self.scroll - target).abs() < 0.5 {
                    self.scroll = target;
                    self.snap = None;
                } else {
                    moving = true;
                }
            }
        }
        for s in self.settle.iter_mut() {
            s.1 -= s.1 * k;
        }
        self.settle.retain(|s| s.1.abs() > 0.5);
        moving |= !self.settle.is_empty();
        for g in self.gone.iter_mut() {
            g.off += g.vel * dt;
        }
        // Gone once the window is; one that refused to close comes back.
        let live: Vec<WindowId> = entries.iter().map(|e| e.id).collect();
        self.gone.retain(|g| live.contains(&g.id) && now.duration_since(g.since) < Duration::from_millis(1500));
        moving |= !self.gone.is_empty();
        let order: Vec<WindowId> = live.iter().copied().filter(|id| !self.gone.iter().any(|g| g.id == *id)).collect();
        for (i, id) in order.iter().enumerate() {
            match self.shown.iter_mut().find(|s| s.0 == *id) {
                Some(s) => {
                    s.1 += (i as f32 - s.1) * k;
                    if (s.1 - i as f32).abs() < 0.002 {
                        s.1 = i as f32;
                    } else {
                        moving = true;
                    }
                }
                None => self.shown.push((*id, i as f32)),
            }
        }
        self.shown.retain(|s| order.contains(&s.0));
        self.pinned.retain(|id| live.contains(id));
        moving
    }

    /// The backdrop, icons, names and buttons (the compositor adds the
    /// pictures on top). `icon` paints an app's icon into a rect.
    #[allow(clippy::too_many_arguments)]
    pub fn paint(
        &self,
        style: RecentsStyle,
        scene: &mut Scene,
        text: &mut TextEngine,
        quads: &mut Vec<TextQuad>,
        theme: &Theme,
        screen: Rect,
        scale: f32,
        weight: IconWeight,
        entries: &[Entry],
        icon: &mut dyn FnMut(&mut Scene, &mut TextEngine, Rect, WindowId, &str),
        t: f32,
    ) {
        let t = t.clamp(0.0, 1.0);
        if t <= 0.001 {
            return;
        }
        let s = scale;
        let r = &theme.roles;
        // Android 12+: the screen behind blurs (the glass sliders, like
        // every other panel).
        scene.push_glass(screen, 0.0, theme.panel_glass(r.surface_dim, 0.96 * t));
        if entries.is_empty() {
            quads.clear();
            let msg = leafy_core::i18n::t("No open apps");
            let px = 16.0 * s;
            let w = text.measure(msg, 0, px);
            text.layout(msg, 0, px, screen.x + (screen.w - w) * 0.5, screen.y + screen.h * 0.5, r.on_surface.with_alpha(t), quads);
            scene.push_text(quads, Some(screen));
            return;
        }
        if let (Some((cx, base)), Some((free, total))) = (self.layout.memory, self.memory) {
            quads.clear();
            let line = format!("{free:.1} GB {} · {total:.0} GB", leafy_core::i18n::t("free"));
            let px = 13.0 * s;
            let w = text.measure(&line, 1, px);
            text.layout(&line, 1, px, cx - w * 0.5, base, r.on_surface_variant.with_alpha(t), quads);
            scene.push_text(quads, Some(screen));
        }
        let bounds = self.layout.bounds;
        for &k in &self.layout.order {
            let c = &self.layout.cards[k];
            if c.alpha <= 0.004 || c.card.bottom() < bounds.y || c.card.y > bounds.bottom() {
                continue;
            }
            let start = scene.cmds.len();
            let chrome = c.alpha * c.chrome;
            scene.push_shadow_off(c.card, 6.0 * s, c.radius, Color::BLACK.with_alpha(0.28 * c.alpha), 22.0 * s);
            if style == RecentsStyle::Miui {
                scene.push_glass(c.card, c.radius, theme.panel_glass(r.container_high, 0.96 * c.alpha));
            }
            let icon_start = scene.cmds.len();
            if style != RecentsStyle::Android {
                if let Some(entry) = entries.get(c.index) {
                    icon(scene, text, c.icon, entry.id, &entry.name);
                }
            }
            for chip in self.layout.chips.iter().filter(|h| h.card == k) {
                let down = self.press.as_ref().is_some_and(|p| p.axis.is_none() && p.spot == Spot::Chip(c.id, chip.id)) || self.menu.as_ref().is_some_and(|m| m.app == chip.id);
                let o = chip.options;
                let (full, joint) = (o.h * 0.5, 6.0 * s);
                if !chip.name.is_empty() {
                    // Two joined pills: the app, and its options.
                    let n = chip.name;
                    crate::pane(scene, theme, n, leafy_render::Corners { tl: full, bl: full, tr: joint, br: joint }, r.container_high);
                    let i = 22.0 * s;
                    let ix = if chip.label.is_empty() { n.x + (n.w - i) * 0.5 } else { n.x + 8.0 * s };
                    let name = entries.get(c.index).and_then(|e| e.apps().get(chip.part).map(|a| a.1.to_string())).unwrap_or_default();
                    icon(scene, text, Rect::new(ix, n.y + (n.h - i) * 0.5, i, i), chip.id, &name);
                    if !chip.label.is_empty() {
                        quads.clear();
                        text.layout(&chip.label, 1, 14.0 * s, ix + i + 7.0 * s, n.y + n.h * 0.5 + 5.0 * s, r.on_surface, quads);
                        scene.push_text(quads, Some(bounds));
                    }
                }
                let (fill, ink) = if down { (r.primary, r.on_primary) } else { (r.container_high, r.on_surface) };
                let corners = match (chip.name.is_empty(), down) {
                    (_, true) => leafy_render::Corners::uniform(o.h * 0.3),
                    (true, _) => leafy_render::Corners::uniform(full),
                    (false, _) => leafy_render::Corners { tl: joint, bl: joint, tr: full, br: full },
                };
                crate::pane(scene, theme, o, corners, fill);
                for d in [-1.0f32, 0.0, 1.0] {
                    crate::icons::dot(scene, o.x + o.w * 0.5, o.y + o.h * 0.5 + d * 5.0 * s, 1.6 * s, ink);
                }
            }
            if let (Some((x, base)), Some(entry)) = (c.label, entries.get(c.index)) {
                quads.clear();
                let (px, fg) = match style {
                    RecentsStyle::Ios => (15.0 * s, Color::WHITE),
                    _ => (14.0 * s, r.on_surface),
                };
                let max_w = c.card.right() - x - if style == RecentsStyle::Miui { 66.0 * s } else { 44.0 * s };
                let name = text.fit(&entry.name, 1, px, max_w);
                text.layout(&name, 1, px, x, base, fg, quads);
                scene.push_text(quads, Some(bounds));
            }
            if style == RecentsStyle::Miui && self.pinned.contains(&c.id) {
                let i = 18.0 * s;
                let lock = Rect::new(c.card.right() - 42.0 * s - i, c.card.y + (40.0 * s - i) * 0.5, i, i);
                crate::iconfont::draw(scene, text, lock, crate::iconfont::glyph::LOCK, weight, r.primary);
            }
            if chrome < 0.999 {
                scene.fade_from(icon_start, chrome / c.alpha.max(0.001));
            }
            if c.alpha < 0.999 {
                scene.fade_from(start, c.alpha);
            }
        }
        if let Some(b) = self.layout.clear {
            let start = scene.cmds.len();
            match style {
                RecentsStyle::Miui => {
                    scene.push_shadow_off(b, 4.0 * s, b.w * 0.5, Color::BLACK.with_alpha(0.25), 16.0 * s);
                    let fill = if self.clear_down { r.secondary_container } else { r.container_high };
                    scene.push_glass(b, b.w * 0.5, theme.panel_glass(fill, 0.96));
                    let i = 24.0 * s;
                    let cross = Rect::new(b.x + (b.w - i) * 0.5, b.y + (b.h - i) * 0.5, i, i);
                    crate::iconfont::draw(scene, text, cross, crate::iconfont::glyph::X, crate::iconfont::stroke_weight(weight), r.on_surface);
                }
                _ => {
                    // Active (pressed): radius 0.3 × height; at rest fully round.
                    let radius = if self.clear_down { b.h * 0.3 } else { b.h * 0.5 };
                    scene.push_solid(b, radius, r.secondary_container);
                    quads.clear();
                    let label = leafy_core::i18n::t("Clear all");
                    let px = 14.0 * s;
                    let w = text.measure(label, 1, px);
                    text.layout(label, 1, px, b.x + (b.w - w) * 0.5, b.y + b.h * 0.5 + 5.0 * s, r.on_secondary_container, quads);
                    scene.push_text(quads, Some(b));
                }
            }
            if t < 0.999 {
                scene.fade_from(start, t);
            }
        }
        if let (Some((all, apps, cross)), Some(id)) = (self.layout.banner, self.picking) {
            let start = scene.cmds.len();
            scene.push_shadow_off(all, 4.0 * s, all.h * 0.5, Color::BLACK.with_alpha(0.25), 16.0 * s);
            crate::pane(scene, theme, all, leafy_render::Corners::uniform(all.h * 0.5), r.container_high);
            let i = 28.0 * s;
            let at = Rect::new(all.x + 12.0 * s, all.y + (all.h - i) * 0.5, i, i);
            icon(scene, text, at, id, "");
            quads.clear();
            let (px, base) = (14.0 * s, all.y + all.h * 0.5 + 5.0 * s);
            text.layout(leafy_core::i18n::t("Choose the other app"), 1, px, at.right() + 10.0 * s, base, r.on_surface, quads);
            crate::pane(scene, theme, apps, leafy_render::Corners::uniform(apps.h * 0.5), r.primary);
            text.layout(leafy_core::i18n::t("All apps"), 1, px, apps.x + 16.0 * s, base, r.on_primary, quads);
            scene.push_text(quads, Some(all));
            let i = 18.0 * s;
            crate::iconfont::draw(scene, text, Rect::new(cross.x + (cross.w - i) * 0.5, cross.y + (cross.h - i) * 0.5, i, i), crate::iconfont::glyph::X, crate::iconfont::stroke_weight(weight), r.on_surface_variant);
            scene.fade_from(start, t);
        }
        if let Some(m) = &self.menu {
            let (shown, mt) = (m.shown(), m.t());
            let round = MENU_ROUND * s;
            let start = scene.cmds.len();
            scene.push_shadow_off(shown, 3.0 * s, round, Color::BLACK.with_alpha(0.2), 10.0 * s);
            let n = m.rows.len();
            for (k, (at, row)) in m.rows.iter().enumerate() {
                if at.bottom() > shown.bottom() + 1.0 {
                    continue;
                }
                let down = self.press.as_ref().is_some_and(|p| p.spot == Spot::Row(*row));
                // Each its own piece, round where the menu ends.
                let (big, small) = (round, 8.0 * s);
                let (top, bottom) = (if k == 0 { big } else { small }, if k + 1 == n { big } else { small });
                let corners = if down { leafy_render::Corners::uniform(at.h * 0.3) } else { leafy_render::Corners { tl: top, tr: top, br: bottom, bl: bottom } };
                crate::pane(scene, theme, *at, corners, if down { r.secondary_container } else { r.container_high.with_alpha(1.0) });
                let kept = self.pinned.contains(&m.card);
                use crate::iconfont::{glyph, mat};
                let (ch, label) = match row {
                    Row::Split => (mat::VERTICAL_SPLIT, "Split screen"),
                    Row::Unsplit => (mat::OPEN_IN_NEW, "Leave split screen"),
                    Row::Bubble => (mat::BUBBLE, "Open in a bubble"),
                    Row::Keep if kept => (glyph::LOCK, "Let Clear all close it"),
                    Row::Keep => (glyph::LOCK, "Keep open"),
                    Row::Close => (glyph::X, "Close"),
                };
                let ink = if down { r.on_secondary_container } else { r.on_surface };
                let i = 20.0 * s;
                let face = Rect::new(at.x + 18.0 * s, at.y + (at.h - i) * 0.5, i, i);
                if matches!(row, Row::Split | Row::Unsplit | Row::Bubble) {
                    crate::iconfont::draw_mat(scene, text, face, ch, true, ink);
                } else {
                    crate::iconfont::draw(scene, text, face, ch, if ch == glyph::X { crate::iconfont::stroke_weight(weight) } else { weight }, ink);
                }
                quads.clear();
                let line = text.fit(leafy_core::i18n::t(label), 1, 14.0 * s, at.right() - face.right() - 20.0 * s);
                text.layout(&line, 1, 14.0 * s, face.right() + 12.0 * s, at.y + at.h * 0.5 + 5.0 * s, ink, quads);
                scene.push_text(quads, Some(shown));
            }
            scene.fade_from(start, (mt * 2.0).min(1.0) * t);
        }
    }
}

/// Corner radius of the options menu.
const MENU_ROUND: f32 = 20.0;

/// Where a part of the screen `from` shows in its picture `to`.
fn part_rect(r: Rect, from: Rect, to: Rect) -> Rect {
    let (kx, ky) = (to.w / from.w.max(1.0), to.h / from.h.max(1.0));
    Rect::new(to.x + (r.x - from.x) * kx, to.y + (r.y - from.y) * ky, r.w * kx, r.h * ky)
}

/// Past the ends the content follows the finger less and less.
fn rubber(v: f32, max: f32, limit: f32) -> f32 {
    let over = |d: f32| limit * (1.0 - 1.0 / (d / limit + 1.0));
    if v < 0.0 {
        -over(-v)
    } else if v > max {
        max + over(v - max)
    } else {
        v
    }
}

/// MemAvailable and MemTotal in GB.
fn read_memory() -> Option<(f32, f32)> {
    let text = std::fs::read_to_string("/proc/meminfo").ok()?;
    let field = |name: &str| -> Option<f32> {
        let line = text.lines().find(|l| l.starts_with(name))?;
        let kb: f32 = line.split_whitespace().nth(1)?.parse().ok()?;
        Some(kb / 1024.0 / 1024.0)
    };
    Some((field("MemAvailable:")?, field("MemTotal:")?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen() -> Rect {
        Rect::new(0.0, 0.0, 1600.0, 900.0)
    }

    fn entries(n: usize) -> Vec<Entry> {
        (0..n)
            .map(|i| Entry { id: (i as u64 + 1) as WindowId, name: format!("App {i}"), rect: Rect::new(0.0, 24.0, 1600.0, 844.0), parts: Vec::new() })
            .collect()
    }

    fn open(style: RecentsStyle, n: usize) -> (Recents, Vec<Entry>) {
        let mut r = Recents::default();
        let e = entries(n);
        r.opened(Some(e[0].id));
        r.tick(style, &e, Instant::now(), 0.016, 1.0, false);
        r.update(style, screen(), 1.0, &e, 1.0);
        (r, e)
    }

    #[test]
    fn android_puts_the_last_app_big_and_the_rest_in_two_rows_to_its_left() {
        let (r, _) = open(RecentsStyle::Android, 5);
        let c = &r.layout.cards;
        assert_eq!(c.len(), 5);
        assert!(c[0].card.w > c[1].card.w * 1.5, "the last app is the big card");
        assert!(c[1].card.right() < c[0].card.x && c[2].card.right() < c[0].card.x);
        assert!((c[1].card.x - c[2].card.x).abs() < 0.5 && c[2].card.y > c[1].card.bottom(), "two rows");
        assert!(c[3].card.right() < c[1].card.x, "the next column further left");
        for card in c {
            assert!(card.card.contains(card.icon.x, card.icon.y), "the pill on its corner");
            let aspect = card.card.w / card.card.h;
            assert!((aspect - 1600.0 / 844.0).abs() < 0.05, "screen aspect: {aspect}");
        }
        let clear = r.layout.clear.expect("Clear all");
        assert!(clear.right() < c[3].card.x, "past the last column");
        assert!(r.layout.max_scroll > 0.0, "scrolls to reach it");
    }

    #[test]
    fn the_ios_deck_fans_out_to_the_left_and_snaps_card_by_card() {
        let (mut r, e) = open(RecentsStyle::Ios, 4);
        let c = r.layout.cards.clone();
        assert!(c[1].card.x < c[0].card.x && c[2].card.x < c[1].card.x);
        let first = c[0].card.x - c[1].card.x;
        let second = c[1].card.x - c[2].card.x;
        assert!(second < first, "older cards show less of themselves");
        assert_eq!(*r.layout.order.last().unwrap(), 0, "the newest is in front");
        assert!(c.iter().all(|c| c.label.is_some()), "name above each card");
        // Drag right a bit more than half a card and let go: the next card.
        let t0 = Instant::now();
        let y = c[0].card.y + 100.0;
        r.press(800.0, y, t0);
        r.motion(RecentsStyle::Ios, 820.0, y, t0 + Duration::from_millis(16), 1.0);
        r.motion(RecentsStyle::Ios, 800.0 + r.layout.step * 0.7, y, t0 + Duration::from_millis(400), 1.0);
        assert_eq!(r.release(RecentsStyle::Ios, 800.0 + r.layout.step * 0.7, y, t0 + Duration::from_millis(420), 1.0), Event::None);
        for i in 0..60 {
            r.tick(RecentsStyle::Ios, &e, t0 + Duration::from_millis(420 + i * 16), 0.016, 1.0, true);
        }
        assert!((r.scroll - r.layout.step).abs() < 1.0, "snapped to one card: {} vs {}", r.scroll, r.layout.step);
    }

    #[test]
    fn miui_is_a_grid_with_a_round_clear_button_and_a_lock() {
        let (mut r, e) = open(RecentsStyle::Miui, 5);
        let c = r.layout.cards.clone();
        let cols = c.iter().filter(|k| (k.card.y - c[0].card.y).abs() < 0.5).count();
        assert!((2..=4).contains(&cols), "{cols} columns");
        assert!(c[cols].card.y > c[0].card.bottom(), "next row below");
        assert!(c.iter().all(|k| k.pic.y > k.card.y && k.icon.bottom() <= k.pic.y), "header strip with the icon");
        let clear = r.layout.clear.unwrap();
        assert!((clear.w - clear.h).abs() < 0.5 && clear.bottom() > r.layout.bounds.bottom(), "round, under the cards");
        assert!(r.layout.memory.is_some());
        // Long press locks the card; Clear all keeps it.
        let t0 = Instant::now();
        let (x, y) = (c[1].card.x + 40.0, c[1].card.y + 80.0);
        r.press(x, y, t0);
        r.tick(RecentsStyle::Miui, &e, t0 + Duration::from_millis(600), 0.016, 1.0, true);
        assert_eq!(r.release(RecentsStyle::Miui, x, y, t0 + Duration::from_millis(650), 1.0), Event::None);
        assert_eq!(r.pinned, vec![e[1].id]);
        r.press(clear.x + 28.0, clear.y + 28.0, t0);
        match r.release(RecentsStyle::Miui, clear.x + 28.0, clear.y + 28.0, t0, 1.0) {
            Event::CloseAll(ids) => {
                assert_eq!(ids.len(), 4);
                assert!(!ids.contains(&e[1].id));
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_flick_up_closes_the_card_and_the_rest_glide_into_its_place() {
        let (mut r, mut e) = open(RecentsStyle::Android, 3);
        let c0 = r.layout.cards[0];
        let t0 = Instant::now();
        let (x, y) = (c0.card.x + c0.card.w * 0.5, c0.card.y + c0.card.h * 0.5);
        r.press(x, y, t0);
        r.motion(RecentsStyle::Android, x, y - 20.0, t0 + Duration::from_millis(16), 1.0);
        r.motion(RecentsStyle::Android, x, y - 120.0, t0 + Duration::from_millis(48), 1.0);
        r.update(RecentsStyle::Android, screen(), 1.0, &e, 1.0);
        assert!(r.layout.cards[0].card.y < c0.card.y - 100.0, "follows the finger");
        assert_eq!(r.release(RecentsStyle::Android, x, y - 120.0, t0 + Duration::from_millis(60), 1.0), Event::Close(e[0].id));
        // The client closes it; the next card grows into the big slot.
        e.remove(0);
        let mut now = t0 + Duration::from_millis(60);
        for _ in 0..80 {
            now += Duration::from_millis(16);
            r.tick(RecentsStyle::Android, &e, now, 0.016, 1.0, true);
            r.update(RecentsStyle::Android, screen(), 1.0, &e, 1.0);
        }
        let c = &r.layout.cards;
        assert_eq!(c.len(), 2);
        assert!((c[0].card.w - c0.card.w).abs() < 1.0 && (c[0].card.x - c0.card.x).abs() < 1.0, "{:?} vs {:?}", c[0].card, c0.card);
        // A short drag springs back instead.
        let (x, y) = (c[0].card.x + 50.0, c[0].card.y + 50.0);
        r.press(x, y, now);
        r.motion(RecentsStyle::Android, x, y - 30.0, now + Duration::from_millis(200), 1.0);
        r.motion(RecentsStyle::Android, x, y - 40.0, now + Duration::from_millis(400), 1.0);
        assert_eq!(r.release(RecentsStyle::Android, x, y - 40.0, now + Duration::from_millis(500), 1.0), Event::None);
    }

    #[test]
    fn a_tap_opens_and_the_card_grows_back_into_the_window() {
        let (mut r, e) = open(RecentsStyle::Android, 2);
        let c1 = r.layout.cards[1];
        let t0 = Instant::now();
        r.press(c1.card.x + 10.0, c1.card.y + 10.0, t0);
        assert_eq!(r.release(RecentsStyle::Android, c1.card.x + 10.0, c1.card.y + 10.0, t0, 1.0), Event::Open(e[1].id));
        assert_eq!(r.hero, Some(e[1].id));
        // Mid-way out it is between its card and the window, on top.
        r.update(RecentsStyle::Android, screen(), 1.0, &e, 0.3);
        let hero = r.layout.cards.iter().find(|c| c.id == e[1].id).unwrap();
        assert!(hero.pic.w > c1.pic.w && hero.pic.w < e[1].rect.w);
        assert_eq!(r.layout.cards[*r.layout.order.last().unwrap()].id, e[1].id);
        let thumbs = r.thumbs(&e, Color::BLACK, None);
        assert_eq!(thumbs.last().unwrap().id, e[1].id);
        // Closed: exactly over the window.
        r.update(RecentsStyle::Android, screen(), 1.0, &e, 0.0);
        let hero = r.layout.cards.iter().find(|c| c.id == e[1].id).unwrap();
        assert_eq!(hero.pic, e[1].rect);
        // A tap on the empty backdrop goes home.
        r.update(RecentsStyle::Android, screen(), 1.0, &e, 1.0);
        r.press(1590.0, 60.0, t0);
        assert_eq!(r.release(RecentsStyle::Android, 1590.0, 60.0, t0, 1.0), Event::Home);
    }

    #[test]
    fn scrolling_flings_and_stops_at_the_ends() {
        let (mut r, e) = open(RecentsStyle::Android, 9);
        let t0 = Instant::now();
        r.press(300.0, 450.0, t0);
        for i in 1..=6u64 {
            r.motion(RecentsStyle::Android, 300.0 + i as f32 * 40.0, 450.0, t0 + Duration::from_millis(i * 16), 1.0);
        }
        r.release(RecentsStyle::Android, 540.0, 450.0, t0 + Duration::from_millis(100), 1.0);
        let at_release = r.scroll;
        let mut now = t0 + Duration::from_millis(100);
        for _ in 0..240 {
            now += Duration::from_millis(16);
            r.tick(RecentsStyle::Android, &e, now, 0.016, 1.0, true);
            r.update(RecentsStyle::Android, screen(), 1.0, &e, 1.0);
        }
        assert!(r.scroll > at_release, "kept going");
        assert!(r.scroll <= r.layout.max_scroll + 0.5 && r.scroll >= 0.0, "{} of {}", r.scroll, r.layout.max_scroll);
    }

    #[test]
    fn the_pill_opens_the_options_and_split_screen_asks_for_the_other_app() {
        let (mut r, e) = open(RecentsStyle::Android, 3);
        let mut text = TextEngine::new(1024);
        crate::fonts::load_defaults(&mut text);
        let t0 = Instant::now();
        let lay = |r: &mut Recents| {
            r.update(RecentsStyle::Android, screen(), 1.0, &e, 1.0);
            r.update_chips(RecentsStyle::Android, screen(), 1.0, &e, &text);
        };
        let tap = |r: &mut Recents, at: Rect| {
            let (x, y) = (at.x + at.w * 0.5, at.y + at.h * 0.5);
            r.press(x, y, t0);
            r.release(RecentsStyle::Android, x, y, t0, 1.0)
        };
        lay(&mut r);
        assert_eq!(r.layout.chips.len(), 3);
        let c = r.layout.chips[0].clone();
        assert!(r.layout.cards[0].card.contains(c.name.x, c.name.y) && (c.options.x - c.name.right() - 2.0).abs() < 0.1, "joined, on the card's corner");
        assert_eq!(tap(&mut r, c.options), Event::None);
        let row = |r: &Recents, want: Row| r.menu.as_ref().unwrap().rows.iter().find(|x| x.1 == want).unwrap().0;
        assert!(!r.thumbs(&e, Color::BLACK, None)[0].hole.0.is_empty(), "the picture makes room for the menu");
        let split = row(&r, Row::Split);
        assert_eq!(tap(&mut r, split), Event::None);
        lay(&mut r);
        assert_eq!(r.layout.cards.len(), 2, "the first app is set aside");
        assert!(r.layout.clear.is_none() && r.layout.banner.is_some());
        let other = r.layout.cards[1].card;
        assert_eq!(tap(&mut r, other), Event::Pair(e[0].id, e[2].id));
    }

    #[test]
    fn thumbnails_keep_the_window_aspect_inside_the_card() {
        let (r, mut e) = open(RecentsStyle::Miui, 2);
        e[1].rect = Rect::new(400.0, 200.0, 400.0, 600.0);
        let t = r.thumbs(&e, Color::BLACK, None);
        let small = t.iter().find(|t| t.id == e[1].id).unwrap();
        assert!((small.rect.w / small.rect.h - 400.0 / 600.0).abs() < 0.01);
        assert!(small.rect.x >= small.pic.x && small.rect.right() <= small.pic.right() + 0.01);
        assert!(small.rect.y >= small.pic.y - 0.01 && small.rect.bottom() <= small.pic.bottom() + 0.01);
        assert_eq!(small.clip, r.layout.cards[1].card, "rounded like its card");
    }
}
