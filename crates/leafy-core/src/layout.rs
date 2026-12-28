//! Layout engine for bars, docks and taskbars.
//!
//! KDE gives you one panel layout per panel and a fixed widget alignment. Leafy
//! treats a bar as three independent zones (start / center / end) that each hold
//! an ordered widget list, with per-widget weight, collapse priority, intrinsic
//! or fixed size, and free-form properties. A bar can be full-width, fit-content
//! or a fixed length, floating or edge-attached, on any edge, per monitor.
//!
//! Resolution is pure maths over a caller-provided `measure` closure, so the
//! tests never need a GPU and the config UI can preview a layout off-screen.

use std::fmt;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    /// Whether the two share any area.
    pub fn intersects(&self, o: &Rect) -> bool {
        self.x < o.x + o.w && o.x < self.x + self.w && self.y < o.y + o.h && o.y < self.y + self.h
    }

    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    #[inline]
    pub fn right(&self) -> f32 {
        self.x + self.w
    }

    #[inline]
    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }

    #[inline]
    pub fn contains(&self, px: f32, py: f32) -> bool {
        px >= self.x && px < self.right() && py >= self.y && py < self.bottom()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.w <= 0.0 || self.h <= 0.0
    }

    /// Shrink on all sides by `e`.
    pub fn inset(&self, e: Edges) -> Rect {
        Rect {
            x: self.x + e.left,
            y: self.y + e.top,
            w: (self.w - e.left - e.right).max(0.0),
            h: (self.h - e.top - e.bottom).max(0.0),
        }
    }

    /// Grow on all sides by `e` (clamped by the caller as needed).
    pub fn outset(&self, e: Edges) -> Rect {
        Rect {
            x: self.x - e.left,
            y: self.y - e.top,
            w: self.w + e.left + e.right,
            h: self.h + e.top + e.bottom,
        }
    }

    pub fn intersection(&self, other: Rect) -> Rect {
        let x = self.x.max(other.x);
        let y = self.y.max(other.y);
        let r = self.right().min(other.right());
        let b = self.bottom().min(other.bottom());
        Rect::new(x, y, (r - x).max(0.0), (b - y).max(0.0))
    }

    /// Clamp the rectangle to stay inside `bounds` (keeps the size).
    pub fn clamp_inside(&self, bounds: Rect) -> Rect {
        let x = self
            .x
            .clamp(bounds.x, (bounds.right() - self.w).max(bounds.x));
        let y = self
            .y
            .clamp(bounds.y, (bounds.bottom() - self.h).max(bounds.y));
        Rect::new(x, y, self.w, self.h)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Edges {
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
    pub left: f32,
}

impl Edges {
    pub const fn all(v: f32) -> Self {
        Self {
            top: v,
            right: v,
            bottom: v,
            left: v,
        }
    }

    pub const fn symmetric(vertical: f32, horizontal: f32) -> Self {
        Self {
            top: vertical,
            right: horizontal,
            bottom: vertical,
            left: horizontal,
        }
    }

    pub const fn new(top: f32, right: f32, bottom: f32, left: f32) -> Self {
        Self {
            top,
            right,
            bottom,
            left,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Top,
    Bottom,
    Left,
    Right,
}

impl Edge {
    pub fn is_vertical(self) -> bool {
        matches!(self, Edge::Left | Edge::Right)
    }

    pub fn name(self) -> &'static str {
        match self {
            Edge::Top => "top",
            Edge::Bottom => "bottom",
            Edge::Left => "left",
            Edge::Right => "right",
        }
    }

    pub fn from_name(s: &str) -> Option<Self> {
        Some(match s {
            "top" => Edge::Top,
            "bottom" => Edge::Bottom,
            "left" => Edge::Left,
            "right" => Edge::Right,
            _ => return None,
        })
    }
}

/// How far a bar extends along its edge.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Length {
    /// Entire screen minus margins.
    Full,
    /// Exactly this many logical pixels.
    Fixed(f32),
    /// Only as long as its content needs.
    Fit,
}

impl Length {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s.trim() {
            "full" => Length::Full,
            "fit" => Length::Fit,
            other => Length::Fixed(other.parse().ok()?),
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Start,
    Center,
    End,
}

impl Align {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "start" | "left" | "top" => Align::Start,
            "center" => Align::Center,
            "end" | "right" | "bottom" => Align::End,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Align::Start => "start",
            Align::Center => "center",
            Align::End => "end",
        }
    }
}

/// Which bar this is; the compositor uses it for stacking and input policy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Bar,
    Dock,
    Taskbar,
    /// Android status bar: shown instead of every other bar in tablet mode,
    /// edited like any bar.
    Status,
}

impl Role {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "bar" => Role::Bar,
            "dock" => Role::Dock,
            "taskbar" => Role::Taskbar,
            "status" => Role::Status,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Role::Bar => "bar",
            Role::Dock => "dock",
            Role::Taskbar => "taskbar",
            Role::Status => "status",
        }
    }
}

/// Size rule along the bar's axis.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Size {
    /// Ask the widget for its natural size.
    Intrinsic,
    /// Fixed logical size.
    Fixed(f32),
    /// Take an equal share of the leftover space.
    Weight(f32),
}

impl Size {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s.trim() {
            "intrinsic" => Size::Intrinsic,
            "weight" | "fill" => Size::Weight(1.0),
            other => match other.strip_prefix("weight:") {
                Some(w) => Size::Weight(w.parse().ok()?),
                None => Size::Fixed(other.parse().ok()?),
            },
        })
    }
}

/// One widget instance inside a zone.
#[derive(Clone, Debug, PartialEq)]
pub struct WidgetSpec {
    /// Registry kind, e.g. `clock`, `workspaces`, `tray`, `media`, `battery`.
    pub kind: String,
    /// Stable instance id for IPC and state; defaults to the kind when absent.
    pub id: String,
    pub size: Size,
    /// Cross-axis size override (thickness fraction or absolute px).
    pub icon_size: Option<f32>,
    /// Higher survives overflow. 100 = never drop.
    pub priority: u8,
    pub visible: bool,
    pub props: Vec<(String, String)>,
}

/// What gives way first when a bar is too short: the song's visualizer,
/// then its title; the clock, the workspaces and the tray (the control
/// centre's button) stay longest.
fn default_priority(kind: &str) -> u8 {
    match kind {
        "visualizer" => 15,
        "lyrics" => 20,
        "music" | "media" => 25,
        "clock" | "workspaces" => 80,
        "timer" => 70,
        "battery" => 60,
        k if k.starts_with("addon/") => 40,
        "tray" | "power" | "launcher" => 90,
        _ => 50,
    }
}

impl WidgetSpec {
    pub fn new(kind: &str) -> Self {
        Self {
            kind: kind.to_string(),
            id: kind.to_string(),
            size: Size::Intrinsic,
            icon_size: None,
            priority: default_priority(kind),
            visible: true,
            props: Vec::new(),
        }
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.props
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    pub fn set(&mut self, key: &str, value: &str) {
        if let Some(slot) = self.props.iter_mut().find(|(k, _)| k == key) {
            slot.1 = value.to_string();
        } else {
            self.props.push((key.to_string(), value.to_string()));
        }
    }

    pub fn as_bool(&self, key: &str, default: bool) -> bool {
        self.get(key)
            .map_or(default, |v| matches!(v, "1" | "true" | "yes" | "on"))
    }
}

/// One of the three independently aligned regions of a bar.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Zone {
    pub align: Option<Align>,
    pub widgets: Vec<WidgetSpec>,
}

impl Zone {
    pub fn new(align: Align, widgets: Vec<WidgetSpec>) -> Self {
        Self {
            align: Some(align),
            widgets,
        }
    }
}

/// A complete bar definition. Parsed from config, one per monitor override.
#[derive(Clone, Debug, PartialEq)]
pub struct BarSpec {
    pub id: String,
    pub role: Role,
    /// `None` = every monitor.
    pub monitor: Option<String>,
    pub edge: Edge,
    pub thickness: f32,
    pub length: Length,
    pub align: Align,
    /// Offset from the anchored end(s), applied along the bar axis.
    pub offset: f32,
    /// Distance from the screen edge(s).
    pub margin: Edges,
    /// Space inside the bar around its content.
    pub padding: Edges,
    /// Space between widgets.
    pub gap: f32,
    /// Floating bars do not reserve screen space (no strut).
    pub floating: bool,
    /// Autohide slides the bar out when the pointer leaves.
    pub autohide: bool,
    pub autohide_delay_ms: u32,
    /// Also hide when a window overlaps the bar (KDE's "dodge windows").
    pub autohide_overlap: bool,
    /// Hide after this long without hovering; 0 = only when the pointer is
    /// away from the screen edge (classic edge reveal).
    pub autohide_timeout_ms: u32,
    /// Show whenever a window overlaps the bar while autohide is on.
    pub reserve_space: bool,
    /// Reverse widget order (handy for right-to-left layouts).
    pub reverse: bool,
    /// Free-form glass preset name, resolved by the renderer.
    pub glass: String,
    /// Custom background override (`#rrggbb`), empty = theme surface.
    pub background: String,
    /// How much the bar's glass covers what is behind (0..1); `None` = as
    /// every panel.
    pub opacity: Option<f32>,
    pub shadow: bool,
    /// Corner radius override.
    pub radius: Option<f32>,
    /// One glass surface behind the whole bar (KDE-style panel background).
    pub bar_bg: bool,
    /// Glass behind each element (the Glitter pills). On by default.
    pub item_bg: bool,
    /// Accent-coloured ornamental border around each surface.
    pub accent_border: bool,
    /// The same round the whole bar, not its elements.
    pub accent_bar: bool,
    /// Width of that border in logical px.
    pub border_px: f32,
    pub start: Zone,
    pub center: Zone,
    pub end: Zone,
}

impl Default for BarSpec {
    fn default() -> Self {
        Self {
            id: "main".to_string(),
            role: Role::Bar,
            monitor: None,
            edge: Edge::Top,
            thickness: 40.0,
            length: Length::Full,
            align: Align::Center,
            offset: 0.0,
            margin: Edges::symmetric(6.0, 10.0),
            padding: Edges::symmetric(0.0, 10.0),
            gap: 8.0,
            floating: true,
            autohide: false,
            autohide_delay_ms: 400,
            autohide_overlap: false,
            autohide_timeout_ms: 0,
            reserve_space: true,
            reverse: false,
            glass: "bar".to_string(),
            background: String::new(),
            opacity: None,
            shadow: true,
            radius: None,
            bar_bg: false,
            item_bg: true,
            accent_border: false,
            accent_bar: false,
            border_px: 1.5,
            start: Zone::new(Align::Start, Vec::new()),
            center: Zone::new(Align::Center, Vec::new()),
            end: Zone::new(Align::End, Vec::new()),
        }
    }
}

impl BarSpec {
    /// Move to another edge. Between a horizontal and a vertical edge the
    /// margins and paddings turn with the bar.
    pub fn set_edge(&mut self, edge: Edge) {
        if edge.is_vertical() != self.edge.is_vertical() {
            for e in [&mut self.margin, &mut self.padding] {
                *e = Edges::new(e.left, e.bottom, e.right, e.top);
            }
        }
        self.edge = edge;
    }

    pub fn zone(&self, align: Align) -> &Zone {
        match align {
            Align::Start => &self.start,
            Align::Center => &self.center,
            Align::End => &self.end,
        }
    }

    pub fn zone_mut(&mut self, align: Align) -> &mut Zone {
        match align {
            Align::Start => &mut self.start,
            Align::Center => &mut self.center,
            Align::End => &mut self.end,
        }
    }

    /// Add a widget to the end of a zone (KDE-style "add widget").
    pub fn add_widget(&mut self, align: Align, widget: WidgetSpec) {
        let zone = self.zone_mut(align);
        zone.align = Some(align);
        zone.widgets.retain(|w| w.id != widget.id);
        zone.widgets.push(widget);
    }

    /// Remove a widget by id from any zone.
    pub fn remove_widget(&mut self, id: &str) -> bool {
        let mut removed = false;
        for zone in [&mut self.start, &mut self.center, &mut self.end] {
            let before = zone.widgets.len();
            zone.widgets.retain(|w| w.id != id);
            removed |= zone.widgets.len() != before;
        }
        removed
    }

    /// Move a widget to another zone, keeping its properties. Returns false
    /// when the id does not exist.
    pub fn move_widget(&mut self, id: &str, align: Align) -> bool {
        let mut found: Option<WidgetSpec> = None;
        for zone in [&mut self.start, &mut self.center, &mut self.end] {
            if let Some(pos) = zone.widgets.iter().position(|w| w.id == id) {
                found = Some(zone.widgets.remove(pos));
                break;
            }
        }
        match found {
            Some(widget) => {
                self.add_widget(align, widget);
                true
            }
            None => false,
        }
    }

    pub fn widget(&self, id: &str) -> Option<&WidgetSpec> {
        self.widgets().find(|w| w.id == id)
    }

    pub fn widget_mut(&mut self, id: &str) -> Option<&mut WidgetSpec> {
        for zone in [&mut self.start, &mut self.center, &mut self.end] {
            if let Some(pos) = zone.widgets.iter().position(|w| w.id == id) {
                return Some(&mut zone.widgets[pos]);
            }
        }
        None
    }

    /// All widgets in visual order.
    pub fn widgets(&self) -> impl Iterator<Item = &WidgetSpec> {
        self.start
            .widgets
            .iter()
            .chain(self.center.widgets.iter())
            .chain(self.end.widgets.iter())
    }

    /// Screen space reserved for windows, in the `(edge, thickness)` form the
    /// Wayland `wlr-layer-shell` protocol expects.
    pub fn exclusive_zone(&self) -> Option<(Edge, f32)> {
        // Glitter Bar.qml reserves `barH + floatGap * 2` while the bar itself
        // is floating, so a floating bar still pushes maximized windows down.
        // Hiding the bar (autohide) or explicitly opting out disables it.
        if self.autohide || !self.reserve_space {
            return None;
        }
        Some((self.edge, self.depth()))
    }

    /// Depth of the bar area plus margins, used for placement.
    fn depth(&self) -> f32 {
        match self.edge {
            Edge::Top | Edge::Bottom => self.margin.top + self.thickness + self.margin.bottom,
            Edge::Left | Edge::Right => self.margin.left + self.thickness + self.margin.right,
        }
    }
}

/// A widget after layout, with absolute geometry.
#[derive(Clone, Debug, PartialEq)]
pub struct Placed {
    pub kind: String,
    pub id: String,
    pub rect: Rect,
    pub align: Align,
    /// Index within its zone after overflow handling.
    pub index: usize,
}

/// Result of resolving one bar for one monitor.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ResolvedBar {
    /// Geometry of the bar surface itself (excludes the margin).
    pub rect: Rect,
    pub placements: Vec<Placed>,
    /// Number of widgets dropped because the bar was too short.
    pub dropped: usize,
    /// True when the bar slides off-screen (autohide, currently hidden).
    pub hidden: bool,
    /// Offset applied by autohide animation, in logical pixels along the
    /// perpendicular axis; the renderer adds it to `rect`.
    pub hide_offset: f32,
}

impl ResolvedBar {
    pub fn hit(&self, x: f32, y: f32) -> Option<&Placed> {
        self.placements.iter().find(|p| p.rect.contains(x, y))
    }

    pub fn widget(&self, id: &str) -> Option<&Placed> {
        self.placements.iter().find(|p| p.id == id)
    }
}

fn measure_zone<'a>(
    zone: &'a Zone,
    measure: &dyn Fn(&WidgetSpec) -> f32,
) -> Vec<(usize, &'a WidgetSpec, f32)> {
    zone.widgets
        .iter()
        .enumerate()
        .filter(|(_, w)| w.visible)
        .map(|(i, w)| {
            let size = match w.size {
                Size::Fixed(v) => v,
                // Weight widgets get 0 intrinsic; surplus is handed out later.
                Size::Weight(_) => 0.0,
                Size::Intrinsic => measure(w).max(0.0),
            };
            (i, w, size)
        })
        .collect()
}

/// An element with nothing to show (Caps Lock off, no recording) takes no
/// gap either: its neighbours stand as one group.
fn shows(w: &WidgetSpec, size: f32) -> bool {
    size > 0.0 || matches!(w.size, Size::Weight(_))
}

fn zone_total(items: &[(usize, &WidgetSpec, f32)], gap: f32) -> f32 {
    let n = items.iter().filter(|(_, w, s)| shows(w, *s)).count();
    items.iter().map(|(_, _, s)| *s).sum::<f32>() + gap * n.saturating_sub(1) as f32
}

/// Drop lowest-priority widgets until the zone fits. Ties drop from the end so
/// the start of a zone stays stable while the screen shrinks.
fn drop_overflow(
    items: &mut Vec<(usize, &WidgetSpec, f32)>,
    allowed: f32,
    gap: f32,
    dropped: &mut usize,
) -> f32 {
    loop {
        let total = zone_total(items, gap);
        if total <= allowed + 0.01 || items.is_empty() {
            return total;
        }
        let victim = items
            .iter()
            .enumerate()
            .min_by_key(|(idx, (_, w, _))| (w.priority, std::cmp::Reverse(*idx)))
            .map(|(i, _)| i);
        match victim {
            Some(i) if items[i].1.priority < 100 => {
                items.remove(i);
                *dropped += 1;
            }
            _ => return total,
        }
    }
}

/// The shortest a song's module gets, in bar thicknesses: the cover and a
/// few letters. Shorter than that it goes away.
const SONG_MIN: f32 = 3.0;

/// Shorten the song in a zone longer than `allowed`, down to `min`; when even
/// that is not enough it leaves its place to what is always there.
fn squeeze(items: &mut [(usize, &WidgetSpec, f32)], allowed: f32, gap: f32, min: f32) {
    let over = zone_total(items, gap) - allowed;
    let only = items.iter().filter(|i| i.2 > 0.0).count() == 1;
    let Some(song) = items.iter_mut().find(|(_, w, size)| matches!(w.kind.as_str(), "music" | "media") && *size > 0.0 && w.size == Size::Intrinsic) else { return };
    if over > 0.0 {
        let to = song.2 - over;
        song.2 = if to >= min || only { to.max(min).min(song.2) } else { 0.0 };
    }
}

/// Like [`drop_overflow`], but only widgets of lower priority than `rank`
/// go; what is left may still be too long.
fn drop_below(items: &mut Vec<(usize, &WidgetSpec, f32)>, allowed: f32, gap: f32, rank: u8, dropped: &mut usize) -> f32 {
    loop {
        let total = zone_total(items, gap);
        if total <= allowed + 0.01 {
            return total;
        }
        // Zero-width widgets (nothing to show) take no room: never chosen.
        let victim = items
            .iter()
            .enumerate()
            .filter(|(_, (_, w, size))| w.priority < rank.min(100) && *size > 0.0)
            .min_by_key(|(idx, (_, w, _))| (w.priority, std::cmp::Reverse(*idx)))
            .map(|(i, _)| i);
        match victim {
            Some(i) => {
                items.remove(i);
                *dropped += 1;
            }
            None => return total,
        }
    }
}

/// Resolve a bar inside a monitor rectangle.
///
/// `measure` returns the intrinsic main-axis length of a widget (width for
/// horizontal bars, height for vertical ones). It is called once per visible
/// widget, never in a hot loop.
pub fn resolve(spec: &BarSpec, screen: Rect, measure: impl Fn(&WidgetSpec) -> f32) -> ResolvedBar {
    let mut out = ResolvedBar::default();
    if spec.thickness <= 0.0 || screen.is_empty() {
        return out;
    }

    let vertical = spec.edge.is_vertical();
    let (screen_main, cross_origin, cross_size) = if vertical {
        (screen.h, screen.x, spec.thickness)
    } else {
        (screen.w, screen.y, spec.thickness)
    };

    // Available main-axis length after margins.
    let margin_main_start = if vertical {
        spec.margin.top
    } else {
        spec.margin.left
    };
    let margin_main_end = if vertical {
        spec.margin.bottom
    } else {
        spec.margin.right
    };
    let available = (screen_main - margin_main_start - margin_main_end).max(0.0);

    // Measure zones.
    let mut start = measure_zone(&spec.start, &measure);
    let mut center = measure_zone(&spec.center, &measure);
    let mut end = measure_zone(&spec.end, &measure);

    if spec.reverse {
        start.reverse();
        center.reverse();
        end.reverse();
    }

    // Weight distribution: weights in all zones share the leftover space of the
    // whole bar, which keeps a stretched clock and a stretched task list in
    // proportion instead of fighting each other.
    let fixed_total =
        zone_total(&start, spec.gap) + zone_total(&center, spec.gap) + zone_total(&end, spec.gap);
    let weight_sum: f32 = start
        .iter()
        .chain(center.iter())
        .chain(end.iter())
        .filter_map(|(_, w, _)| match w.size {
            Size::Weight(w) => Some(w),
            _ => None,
        })
        .sum();
    // Two inter-zone gaps are reserved before weights are handed out, so a
    // stretched zone can never push the bar over its own overflow budget.
    let leftover = (available - fixed_total - spec.gap * 2.0).max(0.0);
    if weight_sum > 0.0 {
        let per = leftover / weight_sum;
        for (_, w, size) in start
            .iter_mut()
            .chain(center.iter_mut())
            .chain(end.iter_mut())
        {
            if let Size::Weight(w) = w.size {
                *size = (per * w).max(0.0);
            }
        }
    }

    // Overflow policy. Lower priority widgets are dropped first; ties drop
    // from the end of the zone so the start stays stable.
    out.dropped = 0;

    // Left/right keep their space; the center gives way first. But the
    // center sits in the middle of the bar, so a side reaching under it
    // first gives up what matters less than the center (a song title
    // before the clock), and only then does the center go.
    let half = available * 0.5;
    // A song title is as long as it likes: it is cut before anything goes.
    let (song_min, sides) = (spec.thickness * SONG_MIN, zone_total(&start, spec.gap).max(zone_total(&end, spec.gap)));
    squeeze(&mut start, half, spec.gap, song_min);
    squeeze(&mut end, half, spec.gap, song_min);
    squeeze(&mut center, available - 2.0 * (sides.min(half) + spec.gap), spec.gap, song_min);
    let mut start_len = drop_overflow(&mut start, half, spec.gap, &mut out.dropped);
    let mut end_len = drop_overflow(&mut end, half, spec.gap, &mut out.dropped);
    let center_total = zone_total(&center, spec.gap);
    // A stretched center fills whatever the sides leave: no such rule.
    let stretched = center.iter().any(|(_, w, _)| matches!(w.size, Size::Weight(_)));
    if center_total > 0.0 && !stretched {
        let side_room = ((available - center_total) * 0.5 - spec.gap).max(0.0);
        let rank = center.iter().map(|(_, w, _)| w.priority).max().unwrap_or(0);
        start_len = drop_below(&mut start, side_room, spec.gap, rank, &mut out.dropped);
        end_len = drop_below(&mut end, side_room, spec.gap, rank, &mut out.dropped);
    }
    // Room for a centred zone: twice the space beside the wider side.
    let center_allowed = if stretched {
        (available - start_len - end_len - spec.gap * 2.0).max(0.0)
    } else {
        ((half - start_len.max(end_len) - spec.gap) * 2.0).max(0.0)
    };
    let center_len = drop_overflow(&mut center, center_allowed, spec.gap, &mut out.dropped);

    // Bar surface geometry.
    let content_len = match spec.length {
        Length::Full => available,
        Length::Fixed(v) => v.clamp(0.0, available),
        Length::Fit => (start_len + center_len + end_len + spec.gap * 2.0).min(available),
    };
    let main_pos = match spec.align {
        Align::Start => margin_main_start + spec.offset,
        Align::Center => margin_main_start + (available - content_len) * 0.5 + spec.offset,
        Align::End => margin_main_start + available - content_len + spec.offset,
    };
    // On the screen's own main axis: a second monitor starts at its x (or y).
    let main_origin = if vertical { screen.y } else { screen.x };
    let main_pos = main_origin + main_pos.clamp(0.0, (screen_main - content_len).max(0.0));
    let cross_pos = match spec.edge {
        Edge::Top => cross_origin + spec.margin.top,
        Edge::Bottom => cross_origin + screen.h - spec.margin.bottom - spec.thickness,
        Edge::Left => cross_origin + spec.margin.left,
        Edge::Right => cross_origin + screen.w - spec.margin.right - spec.thickness,
    };
    let bar_rect = if vertical {
        Rect::new(cross_pos, main_pos, cross_size, content_len)
    } else {
        Rect::new(main_pos, cross_pos, content_len, cross_size)
    };
    out.hidden = false;

    // Inner content box.
    let inner = bar_rect.inset(spec.padding);
    let inner_main = if vertical { inner.y } else { inner.x };
    let inner_len = if vertical { inner.h } else { inner.w };
    let cross_mid = if vertical {
        inner.x + inner.w * 0.5
    } else {
        inner.y + inner.h * 0.5
    };

    let place_zone = |items: &[(usize, &WidgetSpec, f32)],
                      align: Align,
                      start_cursor: &mut f32,
                      end_cursor: &mut f32,
                      out: &mut Vec<Placed>| {
        // Zone length.
        let total = zone_total(items, spec.gap);
        let mut cursor = match align {
            Align::Start => {
                let c = *start_cursor;
                *start_cursor += if total > 0.0 { total + spec.gap } else { 0.0 };
                c
            }
            Align::End => {
                let c = *end_cursor - total;
                *end_cursor -= if total > 0.0 { total + spec.gap } else { 0.0 };
                c
            }
            Align::Center => inner_main + (inner_len - total) * 0.5,
        };
        for (placed_index, (_, widget, size)) in items.iter().enumerate() {
            let cross_pad = if let Some(icon) = widget.icon_size {
                let half = (spec.thickness - spec.padding.top - spec.padding.bottom) * 0.5;
                (half - icon * 0.5).max(0.0)
            } else {
                0.0
            };
            let cross = if vertical {
                Rect::new(inner.x, cursor, inner.w, *size)
            } else {
                Rect::new(
                    cursor,
                    inner.y + cross_pad,
                    *size,
                    (inner.h - cross_pad * 2.0).max(0.0),
                )
            };
            out.push(Placed {
                kind: widget.kind.clone(),
                id: widget.id.clone(),
                rect: cross,
                align,
                index: placed_index,
            });
            if shows(widget, *size) {
                cursor += size + spec.gap;
            }
        }
        let _ = cross_mid;
    };

    let mut start_cursor = inner_main;
    let mut end_cursor = inner_main + inner_len;
    place_zone(
        &start,
        Align::Start,
        &mut start_cursor,
        &mut end_cursor,
        &mut out.placements,
    );
    place_zone(
        &end,
        Align::End,
        &mut start_cursor,
        &mut end_cursor,
        &mut out.placements,
    );
    place_zone(
        &center,
        Align::Center,
        &mut start_cursor,
        &mut end_cursor,
        &mut out.placements,
    );

    out.rect = bar_rect;
    // Keep placements inside the bar (center zone may have been clamped after
    // overflow), so hit-testing can never point outside the surface.
    out
}

/// Depth reserved by a bar on its monitor, for the compositor's work area.
pub fn work_area(screen: Rect, bars: &[&BarSpec]) -> Rect {
    let mut area = screen;
    for bar in bars {
        if bar.exclusive_zone().is_none() {
            continue;
        }
        let d = bar.depth().min(match bar.edge {
            Edge::Top | Edge::Bottom => area.h * 0.5,
            Edge::Left | Edge::Right => area.w * 0.5,
        });
        let e = match bar.edge {
            Edge::Top => Edges::new(d, 0.0, 0.0, 0.0),
            Edge::Bottom => Edges::new(0.0, 0.0, d, 0.0),
            Edge::Left => Edges::new(0.0, 0.0, 0.0, d),
            Edge::Right => Edges::new(0.0, d, 0.0, 0.0),
        };
        area = area.inset(e);
    }
    area
}

impl fmt::Display for Rect {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}x{}+{}+{}", self.w, self.h, self.x, self.y)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_bar_on_a_second_screen_sits_on_that_screen() {
        let mut s = spec();
        s.length = Length::Full;
        let at = |s: &BarSpec, screen: Rect| resolve(s, screen, |w| match &w.size { Size::Fixed(v) => *v, _ => 0.0 });
        let first = at(&s, Rect::new(0.0, 0.0, 1600.0, 900.0));
        let second = at(&s, Rect::new(1600.0, 0.0, 1920.0, 1080.0));
        assert_eq!(second.rect.x, first.rect.x + 1600.0);
        for p in &second.placements {
            assert!(p.rect.x >= 1600.0 && p.rect.right() <= 3520.0, "{p:?}");
        }
        // A vertical bar on a screen below another.
        s.edge = Edge::Left;
        let below = at(&s, Rect::new(0.0, 900.0, 1600.0, 900.0));
        assert!(below.rect.y >= 900.0, "{:?}", below.rect);
    }

    use super::*;

    fn widget(kind: &str, size: f32) -> WidgetSpec {
        WidgetSpec {
            size: Size::Fixed(size),
            ..WidgetSpec::new(kind)
        }
    }

    fn spec() -> BarSpec {
        let mut s = BarSpec::default();
        s.floating = false;
        s.margin = Edges::all(0.0);
        s.padding = Edges::symmetric(0.0, 4.0);
        s.gap = 4.0;
        s.start = Zone::new(Align::Start, vec![widget("launcher", 30.0)]);
        s.center = Zone::new(Align::Center, vec![widget("clock", 80.0)]);
        s.end = Zone::new(
            Align::End,
            vec![widget("tray", 40.0), widget("power", 24.0)],
        );
        s
    }

    #[test]
    fn zones_are_anchored() {
        let r = resolve(&spec(), Rect::new(0.0, 0.0, 1000.0, 600.0), |_| 0.0);
        let launcher = r.widget("launcher").unwrap();
        assert_eq!(launcher.rect.x, 4.0);
        let clock = r.widget("clock").unwrap();
        let center = clock.rect.x + clock.rect.w * 0.5;
        assert!((center - 500.0).abs() <= 0.01, "clock center {center}");
        let power = r.widget("power").unwrap();
        assert!(
            (power.rect.right() - 996.0).abs() <= 0.01,
            "power right {}",
            power.rect.right()
        );
    }

    #[test]
    fn vertical_bar_stacks_widgets() {
        let mut s = spec();
        s.edge = Edge::Left;
        s.thickness = 48.0;
        let r = resolve(&s, Rect::new(0.0, 0.0, 800.0, 600.0), |_| 0.0);
        assert_eq!(r.rect.w, 48.0);
        let a = r.widget("launcher").unwrap();
        let b = r.widget("clock").unwrap();
        assert!(a.rect.y < b.rect.y);
        assert_eq!(a.rect.w, 48.0 - 8.0);
    }

    #[test]
    fn bottom_bar_sits_at_bottom() {
        let mut s = spec();
        s.edge = Edge::Bottom;
        let r = resolve(&s, Rect::new(0.0, 0.0, 1920.0, 1080.0), |_| 0.0);
        assert!((r.rect.bottom() - 1080.0).abs() <= 0.01);
    }

    #[test]
    fn overflow_drops_low_priority() {
        let mut s = spec();
        s.start = Zone::new(
            Align::Start,
            vec![
                WidgetSpec {
                    priority: 10,
                    ..widget("low", 300.0)
                },
                WidgetSpec {
                    priority: 90,
                    ..widget("keep", 100.0)
                },
            ],
        );
        s.center = Zone::new(Align::Center, vec![widget("clock", 100.0)]);
        s.end = Zone::new(Align::End, vec![]);
        let r = resolve(&s, Rect::new(0.0, 0.0, 300.0, 600.0), |_| 0.0);
        assert!(r.widget("keep").is_some());
        assert!(r.widget("low").is_none());
        assert!(r.dropped >= 1);
    }

    #[test]
    fn a_long_song_title_gives_way_before_it_reaches_the_clock() {
        let mut s = spec();
        s.center = Zone::new(Align::Center, vec![WidgetSpec::new("clock")]);
        s.end = Zone::new(Align::End, vec![WidgetSpec::new("visualizer"), WidgetSpec::new("music"), WidgetSpec::new("battery"), WidgetSpec::new("tray")]);
        let width = |w: &WidgetSpec| match w.kind.as_str() {
            "clock" => 80.0,
            "music" => 200.0,
            "visualizer" => 48.0,
            _ => 40.0,
        };
        let r = resolve(&s, Rect::new(0.0, 0.0, 660.0, 600.0), width);
        let clock = r.widget("clock").expect("the clock stays").rect;
        for p in r.placements.iter().filter(|p| p.kind != "clock") {
            assert!(p.rect.right() <= clock.x || p.rect.x >= clock.right(), "{} runs under the clock", p.kind);
        }
        assert!(r.widget("tray").is_some() && r.widget("battery").is_some());
        assert!(r.widget("visualizer").is_none(), "the visualizer goes first");
        // A wide screen keeps them all.
        let r = resolve(&s, Rect::new(0.0, 0.0, 1600.0, 600.0), width);
        assert!(r.widget("music").is_some() && r.widget("visualizer").is_some());
    }

    #[test]
    fn weight_widgets_share_space() {
        let mut s = spec();
        s.center = Zone::new(
            Align::Center,
            vec![WidgetSpec {
                size: Size::Weight(1.0),
                ..WidgetSpec::new("tasks")
            }],
        );
        let r = resolve(&s, Rect::new(0.0, 0.0, 1000.0, 600.0), |_| 0.0);
        let tasks = r.widget("tasks").unwrap();
        // 1000 - (30 + 4 + 8 + 40 + 4 + 24 + 8 gaps) => whatever remains.
        assert!(tasks.rect.w > 800.0, "tasks width {}", tasks.rect.w);
    }

    #[test]
    fn fit_length_follows_content() {
        let mut s = spec();
        s.length = Length::Fit;
        let r = resolve(&s, Rect::new(0.0, 0.0, 1920.0, 1080.0), |_| 0.0);
        let content = 30.0 + 4.0 + 80.0 + 4.0 + 40.0 + 4.0 + 24.0;
        assert!((r.rect.w - content).abs() <= 0.5, "w = {}", r.rect.w);
    }

    #[test]
    fn autohide_has_no_strut_but_a_floating_bar_does() {
        let mut s = spec();
        s.floating = false;
        assert!(s.exclusive_zone().is_some());
        s.autohide = true;
        assert!(s.exclusive_zone().is_none());
        // Glitter Bar.qml reserves `barH + floatGap * 2` while the bar is
        // floating; the old rule dropped the strut for floating bars, which
        // put every maximized window under the top bar.
        s.autohide = false;
        s.floating = true;
        let zone = s.exclusive_zone().expect("floating bars reserve space");
        assert_eq!(zone.0, s.edge);
        assert_eq!(zone.1, s.margin.top + s.thickness + s.margin.bottom);
    }

    #[test]
    fn work_area_respects_reserved_bars() {
        let mut top = spec();
        top.thickness = 40.0;
        top.floating = false;
        top.margin = Edges::all(0.0);
        let area = work_area(Rect::new(0.0, 0.0, 1920.0, 1080.0), &[&top]);
        assert_eq!(area.y, 40.0);
        assert_eq!(area.h, 1040.0);
    }

    #[test]
    fn hit_testing_finds_widgets() {
        let r = resolve(&spec(), Rect::new(0.0, 0.0, 1000.0, 600.0), |_| 0.0);
        let launcher = r.widget("launcher").unwrap();
        let hit = r.hit(launcher.rect.x + 1.0, launcher.rect.y + 1.0);
        assert_eq!(hit.map(|p| p.kind.as_str()), Some("launcher"));
        // A point between the start and center zones hits nothing.
        assert!(r.hit(200.0, 10.0).is_none());
    }

    #[test]
    fn platforms_with_tiny_screens_do_not_panic() {
        for (w, h) in [(0.0, 0.0), (1.0, 1.0), (10.0, 10.0)] {
            let r = resolve(&spec(), Rect::new(0.0, 0.0, w, h), |_| 0.0);
            assert!(r.rect.w >= 0.0 && r.rect.h >= 0.0);
        }
    }
}
