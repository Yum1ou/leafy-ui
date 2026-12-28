//! Bar editor, the LeafyUI answer to KDE Plasma's "Edit Mode".
//!
//! While it is open the bars themselves are the thing being edited: every
//! element is outlined and can be dragged along its bar, to another bar, or
//! off it (gone); a bar taken by an empty spot moves to another screen edge.
//! The panel has four tabs: ready layouts (`leafy_core::config::LAYOUTS`)
//! with little pictures, the chosen bar's own settings, and the elements to
//! drag or tap onto it, and the rest of a desktop's look (title bars, start
//! menu, corners). Whatever a ready layout does can be done here by hand (a
//! test does it), kept as a layout of one's own, and undone.
//!
//! Immediate mode: `build` makes the chip list that both `paint` and `hit`
//! use, so what is drawn is exactly what can be clicked.

use crate::settings::{self, RowKind};
use leafy_core::config::{Config, DeskLook, LAYOUTS};
use leafy_core::layout::{Align, BarSpec, Edge, Edges, Length, Rect, Role, Size, WidgetSpec, Zone};
use leafy_core::theme::Theme;
use leafy_core::Color;
use leafy_render::{Scene, TextEngine, TextQuad};

/// Elements that can be added to a zone.
pub const KINDS: &[(&str, &str)] = &[
    ("launcher", "Start"),
    ("winctl", "Window buttons"),
    ("workspaces", "Workspaces"),
    ("clock", "Clock"),
    ("date", "Date"),
    ("music", "Music title"),
    ("lyrics", "Lyrics"),
    ("visualizer", "Visualizer"),
    ("volume", "Volume"),
    ("network", "Network"),
    ("battery", "Battery"),
    ("tray", "Tray"),
    ("rec", "Recording"),
    ("timer", "Timer, pomodoro, stopwatch"),
    ("ai", "AI chat"),
    ("caps", "Caps Lock"),
    ("clips", "Clipboard"),
    ("notifications", "Notifications"),
    ("power", "Power"),
    ("separator", "Separator"),
    ("spacer", "Spacer"),
    ("dock", "Dock"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Prop {
    /// Bar, dock or taskbar: how it is drawn and hides.
    Role,
    Edge,
    Thickness,
    Length,
    Gap,
    Radius,
    BorderPx,
    Floating,
    BarBg,
    ItemBg,
    AccentBorder,
    AccentBar,
    Align,
    Offset,
    /// Distance from the screen edge it is on, and from the ends.
    EdgeGap,
    EndGap,
    Padding,
    EndPadding,
    Material,
    Color,
    Opacity,
    Shadow,
    /// Always there, dodging windows, hidden until touched, over windows.
    Hiding,
    Reverse,
    Monitor,
}

/// An element's option: property, label, values (value, label; the first is
/// the default and is not written down).
pub struct Opt {
    pub key: &'static str,
    pub label: &'static str,
    pub values: &'static [(&'static str, &'static str)],
}

const YES_NO: &[(&str, &str)] = &[("", "On"), ("off", "Off")];
const NO_YES: &[(&str, &str)] = &[("", "Off"), ("on", "On")];

/// What the element `kind` can have changed.
pub fn options(kind: &str) -> Vec<&'static Opt> {
    const COMMON: &[Opt] = &[
        Opt { key: "scale", label: "Scale", values: &[("", "100%"), ("110", "110%"), ("120", "120%"), ("135", "135%"), ("150", "150%"), ("70", "70%"), ("80", "80%"), ("90", "90%")] },
        Opt { key: "color", label: "Colour", values: &[("", "auto"), ("accent", "accent"), ("secondary", "secondary"), ("tertiary", "tertiary"), ("text", "text"), ("white", "white"), ("black", "black")] },
        Opt { key: "plate", label: "Background", values: &[("", "as the bar"), ("none", "none"), ("glass", "glass"), ("tint", "light tint"), ("accent", "accent"), ("solid", "solid")] },
        Opt { key: "pad", label: "Side space", values: &[("", "0"), ("4", "4"), ("8", "8"), ("12", "12"), ("20", "20"), ("32", "32")] },
        Opt { key: "tap", label: "Tap", values: &[("", "auto"), ("launcher", "Start"), ("search", "Search"), ("cc", "Control Center"), ("calendar", "Calendar"), ("music", "Song"), ("power", "Power"), ("desktop", "Desktop"), ("ai", "AI chat"), ("nothing", "nothing")] },
    ];
    const CLOCK: &[Opt] = &[Opt { key: "format", label: "Format", values: &[("", "14:05"), ("%H:%M:%S", "14:05:09"), ("%I:%M %p", "02:05 PM"), ("%a %H:%M", "Thu 14:05"), ("%d %b %H:%M", "24 Dec 14:05"), ("%H %M", "14 05"), ("%H:%M|%d.%m.%Y", "14:05 / 24.12.2026"), ("%H:%M|%a, %d %b", "14:05 / Thu, 24 Dec"), ("%a|%H:%M", "Thu / 14:05")] }];
    const DATE: &[Opt] = &[Opt { key: "format", label: "Format", values: &[("", "Thu, 24 Dec"), ("%A", "Thursday"), ("%d.%m", "24.12"), ("%d.%m.%Y", "24.12.2026"), ("%Y-%m-%d", "2026-12-24"), ("%d %B", "24 December")] }];
    const MUSIC: &[Opt] = &[
        Opt { key: "max", label: "Title width", values: &[("", "170"), ("240", "240"), ("320", "320"), ("480", "480"), ("90", "90"), ("130", "130")] },
        Opt { key: "artist", label: "Artist", values: NO_YES },
        Opt { key: "cover", label: "Cover", values: YES_NO },
        Opt { key: "strokes", label: "Strokes", values: YES_NO },
    ];
    // (With these two the lyrics or the visualizer stand in for the title.)
    const LYRICS: &[Opt] = &[
        Opt { key: "max", label: "Width", values: &[("", "320"), ("400", "400"), ("520", "520"), ("180", "180"), ("240", "240")] },
        Opt { key: "cover", label: "Cover", values: NO_YES },
        Opt { key: "title", label: "Title when there are no lyrics", values: NO_YES },
    ];
    const VIZ: &[Opt] = &[
        Opt { key: "cover", label: "Cover", values: NO_YES },
        Opt { key: "title", label: "Title", values: NO_YES },
        Opt { key: "max", label: "Title width", values: &[("", "170"), ("240", "240"), ("320", "320"), ("480", "480"), ("90", "90"), ("130", "130")] },
        Opt { key: "style", label: "Style", values: &[("", "bars"), ("wave", "wave"), ("dots", "dots"), ("blocks", "blocks")] },
    ];
    const SPACES: &[Opt] = &[Opt { key: "style", label: "Style", values: &[("", "pills"), ("numbers", "numbers"), ("icons", "icons of apps")] }];
    const START: &[Opt] = &[Opt { key: "icon", label: "Icon", values: &[("", "leaf"), ("apps", "squares"), ("sparkle", "sparkle"), ("search", "magnifier")] }];
    const EMPTY: &[Opt] = &[
        Opt { key: "tap", label: "Tap", values: &[("", "nothing"), ("desktop", "Desktop"), ("launcher", "Start"), ("search", "Search"), ("cc", "Control Center"), ("calendar", "Calendar"), ("power", "Power")] },
        Opt { key: "pad", label: "Side space", values: &[("", "0"), ("4", "4"), ("8", "8"), ("12", "12"), ("20", "20"), ("32", "32")] },
    ];
    const DOCK: &[Opt] = &[
        Opt { key: "apps", label: "Shows", values: &[("", "pinned and open"), ("open", "open apps"), ("pinned", "pinned apps")] },
        Opt { key: "labels", label: "Window names", values: &[("", "Off"), ("open", "open apps"), ("all", "all")] },
        Opt { key: "mark", label: "Open app's mark", values: &[("", "dash"), ("dot", "dot"), ("line", "line"), ("plate", "background"), ("none", "none")] },
        Opt { key: "space", label: "Between icons", values: &[("", "auto"), ("0", "0"), ("2", "2"), ("4", "4"), ("8", "8"), ("12", "12"), ("16", "16")] },
        Opt { key: "tile", label: "Icon size", values: &[("", "46"), ("52", "52"), ("60", "60"), ("72", "72"), ("28", "28"), ("34", "34"), ("40", "40")] },
    ];
    let own: &'static [Opt] = match kind {
        "clock" => CLOCK,
        "date" => DATE,
        "music" | "media" => MUSIC,
        "visualizer" => VIZ,
        "lyrics" => LYRICS,
        "workspaces" => SPACES,
        "launcher" => START,
        "dock" => return DOCK.iter().collect(),
        "separator" | "spacer" => return EMPTY.iter().collect(),
        "winctl" => return Vec::new(),
        _ => &[],
    };
    own.iter().chain(COMMON).collect()
}

fn hiding(bar: &BarSpec) -> (usize, &'static str) {
    match (bar.autohide, bar.autohide_overlap, bar.reserve_space) {
        (true, true, _) => (1, "dodges windows"),
        (true, false, _) => (2, "until touched"),
        (false, _, true) => (0, "never"),
        (false, _, false) => (3, "over windows"),
    }
}

const COLORS: &[(&str, &str)] =
    &[("", "auto"), ("accent", "accent"), ("container", "light accent"), ("secondary", "secondary"), ("tertiary", "tertiary"), ("surface", "background"), ("black", "black"), ("white", "white")];

#[derive(Clone, Debug, PartialEq)]
pub enum Act {
    SelBar(usize),
    AddBar,
    DelBar,
    Prop(Prop, i32),
    /// An option of the chosen element, one value on or back.
    Opt(&'static str, i32),
    CopyBar,
    SelWidget(Align, usize),
    Move(i32),
    ToZone(Align),
    Remove,
    Size,
    Visible,
    /// The zone tapped elements are added to.
    Zone(Align),
    Add(&'static str),
    Tab(Tab),
    Layout(&'static str),
    /// A kept layout: put on, thrown away; keep today's.
    Own(u32),
    DropOwn(u32),
    Keep,
    Undo,
    /// A setting of the whole desktop, one step.
    Set(RowKind, i32),
    Done,
    Chrome,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    #[default]
    Layouts,
    Bar,
    Elements,
    Look,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    Plain,
    On,
    Primary,
    Danger,
}

pub struct Chip {
    pub rect: Rect,
    pub act: Act,
    pub label: String,
    pub style: Style,
    /// `Some(true)` draws "−" / "+" affordances at both ends.
    pub stepper: bool,
}

pub struct Header {
    pub pos: (f32, f32),
    pub text: String,
    pub big: bool,
}

pub struct Built {
    pub cards: Vec<Rect>,
    pub panel: Rect,
    pub chips: Vec<Chip>,
    pub headers: Vec<Header>,
}

#[derive(Default)]
pub struct BarEditor {
    pub open: bool,
    pub tab: Tab,
    pub bar: usize,
    pub sel: Option<(Align, usize)>,
    pub zone: Option<Align>,
    pub drag: Option<Drag>,
    /// The screens there are, for a bar kept to one of them.
    pub monitors: Vec<String>,
    /// The user's own layouts, and where they are kept.
    pub own: Vec<(u32, Config)>,
    pub dir: std::path::PathBuf,
    past: Vec<DeskLook>,
}

/// The desktop's own settings beside the bars, under their headings.
const LOOK: &[(&str, &[RowKind])] = {
    use RowKind::*;
    &[
        ("Title bars", &[DecorMode, DecorSide, DecorStyle, DecorAutohide, DecorBorder, DecorRounding, FrameShadow]),
        ("Start menu", &[StartStyle, StartTiles]),
        ("Icons", &[IconWeight, IconPlate, BatteryStyle, DesktopIcons]),
        ("Whole desktop", &[Radius, WindowGap, SearchEdge, WindowStyle, MinimizeEffect]),
    ]
};

/// Own layouts there is room for.
const OWN_MAX: usize = 4;

/// What a press took hold of.
#[derive(Clone, Debug, PartialEq)]
pub enum Grab {
    /// An element of bar `bar`.
    Element { bar: usize, zone: Align, index: usize, kind: String },
    /// A new one from the panel.
    New(&'static str),
    /// The bar itself, by an empty spot.
    Bar(usize),
}

#[derive(Clone, Debug)]
pub struct Drag {
    pub grab: Grab,
    pub from: (f32, f32),
    pub at: (f32, f32),
    /// Moved far enough to be a drag and not a tap.
    pub live: bool,
}

/// A bar as it is on the screen, for grabbing its elements.
pub struct Live {
    /// Its place in `config.bars`.
    pub bar: usize,
    pub edge: Edge,
    pub rect: Rect,
    /// Elements that show: zone, index within the zone (all of its elements
    /// counted), kind, rect.
    pub items: Vec<(Align, usize, String, Rect)>,
}

/// Where a dragged element would land.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Slot {
    pub bar: usize,
    pub zone: Align,
    pub index: usize,
    /// The line drawn there.
    pub mark: Rect,
}

pub fn slot_at(bars: &[Live], drag: &Drag, scale: f32) -> Option<Slot> {
    let (x, y) = drag.at;
    let reach = 28.0 * scale;
    let near = |r: Rect| Rect::new(r.x - reach, r.y - reach, r.w + reach * 2.0, r.h + reach * 2.0);
    let live = bars.iter().find(|b| b.rect.contains(x, y)).or_else(|| bars.iter().find(|b| near(b.rect).contains(x, y)))?;
    let vertical = live.edge.is_vertical();
    let along = |r: &Rect| if vertical { (r.y, r.bottom()) } else { (r.x, r.right()) };
    let pointer = if vertical { y } else { x };
    let (from, to) = along(&live.rect);
    let mut best: Option<(f32, Align, usize, f32)> = None;
    let mut offer = |zone: Align, index: usize, pos: f32| {
        let d = (pos - pointer).abs();
        if best.is_none_or(|b| d < b.0) {
            best = Some((d, zone, index, pos));
        }
    };
    for (zone, rest) in [(Align::Start, from + 6.0 * scale), (Align::Center, (from + to) * 0.5), (Align::End, to - 6.0 * scale)] {
        let mut any = false;
        for (_, index, _, r) in live.items.iter().filter(|i| i.0 == zone) {
            let (a, b) = along(r);
            offer(zone, *index, a);
            offer(zone, *index + 1, b);
            any = true;
        }
        if !any {
            offer(zone, usize::MAX, rest);
        }
    }
    let (_, zone, index, pos) = best?;
    let w = 4.0 * scale;
    let pos = pos.clamp(from + w * 0.5, to - w * 0.5);
    let (r, inset) = (live.rect, 3.0 * scale);
    let mark = if vertical { Rect::new(r.x + inset, pos - w * 0.5, r.w - inset * 2.0, w) } else { Rect::new(pos - w * 0.5, r.y + inset, w, r.h - inset * 2.0) };
    Some(Slot { bar: live.bar, zone, index, mark })
}

/// The screen edge nearest to the pointer.
pub fn edge_at(screen: Rect, x: f32, y: f32) -> Edge {
    let to = [
        (x - screen.x, Edge::Left),
        (screen.right() - x, Edge::Right),
        (y - screen.y, Edge::Top),
        (screen.bottom() - y, Edge::Bottom),
    ];
    to.into_iter().min_by(|a, b| a.0.total_cmp(&b.0)).map_or(Edge::Top, |e| e.1)
}

/// A press on one of the bars. `None`: not on a bar.
pub fn grab(bars: &[Live], x: f32, y: f32) -> Option<Drag> {
    let live = bars.iter().find(|b| b.rect.contains(x, y))?;
    let grab = match live.items.iter().find(|i| i.3.contains(x, y)) {
        Some((zone, index, kind, _)) => Grab::Element { bar: live.bar, zone: *zone, index: *index, kind: kind.clone() },
        None => Grab::Bar(live.bar),
    };
    Some(Drag { grab, from: (x, y), at: (x, y), live: false })
}

impl BarEditor {
    pub fn start(&mut self) {
        *self = BarEditor { open: true, bar: self.bar, monitors: std::mem::take(&mut self.monitors), ..Default::default() };
    }

    pub fn motion(&mut self, x: f32, y: f32, scale: f32) -> bool {
        let Some(d) = self.drag.as_mut() else { return false };
        d.at = (x, y);
        d.live |= (x - d.from.0).hypot(y - d.from.1) > 7.0 * scale;
        true
    }

    /// The button came up: put what was dragged where it is. `over_panel`:
    /// let go over the editor itself. True when the config changed.
    pub fn release(&mut self, config: &mut Config, bars: &[Live], screen: Rect, over_panel: bool, scale: f32) -> bool {
        // (A tapped element goes through `apply`, which remembers itself.)
        let (before, known) = (config.desk_look(), self.past.len());
        let changed = self.drop_drag(config, bars, screen, over_panel, scale);
        if changed && self.past.len() == known {
            self.remember(before, config);
        }
        changed
    }

    fn drop_drag(&mut self, config: &mut Config, bars: &[Live], screen: Rect, over_panel: bool, scale: f32) -> bool {
        let Some(d) = self.drag.take() else { return false };
        if !d.live {
            // A tap chooses the bar or the element, or adds a new one.
            return match d.grab {
                Grab::Element { bar, zone, index, .. } => {
                    self.tab = Tab::Elements;
                    self.bar = bar;
                    self.zone = Some(zone);
                    self.sel = Some((zone, index));
                    false
                }
                Grab::Bar(bar) => {
                    self.bar = bar;
                    self.sel = None;
                    if self.tab == Tab::Layouts {
                        self.tab = Tab::Bar;
                    }
                    false
                }
                Grab::New(kind) => apply(config, self, Act::Add(kind)),
            };
        }
        if let Grab::Bar(i) = d.grab {
            let edge = edge_at(screen, d.at.0, d.at.1);
            let Some(bar) = config.bars.get_mut(i).filter(|b| b.edge != edge) else { return false };
            bar.set_edge(edge);
            self.bar = i;
            return true;
        }
        let slot = slot_at(bars, &d, scale).filter(|_| !over_panel);
        let widget = match &d.grab {
            Grab::New(kind) => {
                if slot.is_none() {
                    return false;
                }
                new_widget(kind)
            }
            Grab::Element { bar, zone, index, .. } => {
                let Some(list) = config.bars.get_mut(*bar).map(|b| &mut b.zone_mut(*zone).widgets) else { return false };
                if *index >= list.len() {
                    return false;
                }
                list.remove(*index)
            }
            Grab::Bar(_) => return false,
        };
        self.sel = None;
        let Some(mut slot) = slot else { return true };
        if let Grab::Element { bar, zone, index, .. } = d.grab {
            if (bar, zone) == (slot.bar, slot.zone) && slot.index != usize::MAX && index < slot.index {
                slot.index -= 1;
            }
        }
        let from = match &d.grab {
            Grab::Element { bar, .. } => config.bars.get(*bar).map(|b| format!("{}.{}", b.id, widget.id)),
            _ => None,
        };
        let Some(bar) = config.bars.get_mut(slot.bar) else { return true };
        let mut widget = widget;
        if bar.widgets().any(|w| w.id == widget.id) {
            widget.id = unique_id(bar, &widget.kind);
        }
        // Its options are kept under its bar's name: they move along.
        let to = format!("{}.{}", bar.id, widget.id);
        if let Some(entry) = from.filter(|f| *f != to).and_then(|f| config.widget_props.iter_mut().find(|(k, _)| *k == f)) {
            entry.0 = to;
        }
        let zone = bar.zone_mut(slot.zone);
        zone.align = Some(slot.zone);
        let at = slot.index.min(zone.widgets.len());
        zone.widgets.insert(at, widget);
        self.bar = slot.bar;
        self.zone = Some(slot.zone);
        self.sel = Some((slot.zone, at));
        true
    }
}

fn new_widget(kind: &str) -> WidgetSpec {
    let mut w = WidgetSpec::new(kind);
    if kind == "spacer" {
        w.size = Size::Weight(1.0);
    }
    if kind == "dock" {
        w.set("pinned", leafy_core::config::DEFAULT_DOCK_PINS);
    }
    w
}

fn role_name(role: Role) -> &'static str {
    match role {
        Role::Dock => "dock",
        Role::Taskbar => "taskbar",
        Role::Bar => "bar",
        Role::Status => "status bar",
    }
}

fn zone_name(a: Align, vertical: bool) -> &'static str {
    leafy_core::i18n::t(match a {
        Align::Start if vertical => "Top",
        Align::End if vertical => "Bottom",
        Align::Start => "Left",
        Align::Center => "Center",
        Align::End => "Right",
    })
}

/// `Key: value` chip text with the key in the interface language.
fn kv(key: &str, value: impl std::fmt::Display) -> String {
    format!("{}: {}", leafy_core::i18n::t(key), value)
}

fn size_label(s: Size) -> String {
    match s {
        Size::Intrinsic => kv("Size", leafy_core::i18n::t("auto")),
        Size::Weight(_) => kv("Size", leafy_core::i18n::t("stretch")),
        Size::Fixed(v) => kv("Size", format!("{} px", v.round() as i32)),
    }
}

fn length_label(l: Length) -> String {
    match l {
        Length::Full => kv("Length", leafy_core::i18n::t("full")),
        Length::Fit => kv("Length", leafy_core::i18n::t("fit")),
        Length::Fixed(v) => kv("Length", format!("{} px", v.round() as i32)),
    }
}

fn kind_label(kind: &str) -> &str {
    if let Some((_, l)) = kind.starts_with("addon/").then(|| crate::addons::elements().into_iter().find(|e| e.0 == kind)).flatten() {
        return leafy_core::i18n::t(l);
    }
    leafy_core::i18n::t(KINDS.iter().find(|(k, _)| *k == kind).map_or(kind, |(_, l)| l))
}

/// Layout cursor that wraps chips inside a width.
struct Flow {
    x0: f32,
    width: f32,
    x: f32,
    y: f32,
    row_h: f32,
    gap: f32,
}

impl Flow {
    fn new(x0: f32, y: f32, width: f32, row_h: f32, gap: f32) -> Self {
        Self { x0, width, x: 0.0, y, row_h, gap }
    }
    fn place(&mut self, w: f32) -> Rect {
        if self.x > 0.0 && self.x + w > self.width {
            self.x = 0.0;
            self.y += self.row_h + self.gap;
        }
        let r = Rect::new(self.x0 + self.x, self.y, w, self.row_h);
        self.x += w + self.gap;
        r
    }
    fn newline(&mut self) -> f32 {
        if self.x > 0.0 {
            self.x = 0.0;
            self.y += self.row_h + self.gap;
        }
        self.y
    }
}

fn chip_w(label: &str, scale: f32, extra: f32) -> f32 {
    (label.chars().count() as f32 * 7.3 + 30.0 + extra) * scale
}

pub fn build(config: &Config, ed: &BarEditor, screen: Rect, scale: f32) -> Built {
    let s = scale;
    let w = (880.0 * s).min(screen.w * 0.95);
    let pad = 24.0 * s;
    let gap = 6.0 * s;
    let ch = 34.0 * s;
    let inner = w - pad * 2.0;
    let mut chips: Vec<Chip> = Vec::new();
    let mut headers: Vec<Header> = Vec::new();
    let mut cards: Vec<Rect> = Vec::new();
    // Everything is laid out relative to (0, 0) and translated at the end.
    let x0 = pad;
    let mut y = pad;

    headers.push(Header { pos: (x0, y + 22.0 * s), text: leafy_core::i18n::t("Edit bars").into(), big: true });
    let done = chip_w(leafy_core::i18n::t("Done"), s, 24.0);
    chips.push(Chip { rect: Rect::new(w - pad - done, y, done, 40.0 * s), act: Act::Done, label: leafy_core::i18n::t("Done").into(), style: Style::Primary, stepper: false });
    // Tabs in the middle of the header, one joined row.
    let tabs = [(Tab::Layouts, "Layouts"), (Tab::Bar, "Bar"), (Tab::Elements, "Elements"), (Tab::Look, "Desktop")];
    let widths = tabs.map(|(_, l)| chip_w(leafy_core::i18n::t(l), s, 14.0));
    let mut tx = w - pad - done - 16.0 * s - widths.iter().sum::<f32>() - 4.0 * s;
    for ((tab, label), tw) in tabs.into_iter().zip(widths) {
        let style = if ed.tab == tab { Style::On } else { Style::Plain };
        chips.push(Chip { rect: Rect::new(tx, y, tw, 40.0 * s), act: Act::Tab(tab), label: leafy_core::i18n::t(label).into(), style, stepper: false });
        tx += tw + 2.0 * s;
    }
    if !ed.past.is_empty() {
        let undo = leafy_core::i18n::t("Undo");
        let uw = chip_w(undo, s, 6.0);
        let first = chips.iter().filter(|c| matches!(c.act, Act::Tab(_))).map(|c| c.rect.x).fold(w, f32::min);
        chips.push(Chip { rect: Rect::new(first - 12.0 * s - uw, y, uw, 40.0 * s), act: Act::Undo, label: undo.into(), style: Style::Plain, stepper: false });
    }
    y += 56.0 * s;

    if ed.tab == Tab::Look {
        let rows = settings::rows(config);
        for (title, kinds) in LOOK {
            headers.push(Header { pos: (x0, y + 4.0 * s), text: leafy_core::i18n::t(title).into(), big: false });
            y += 14.0 * s;
            let mut f = Flow::new(x0, y, inner, ch, gap);
            for kind in *kinds {
                let Some(row) = rows.iter().find(|r| r.kind == *kind) else { continue };
                let switch = row.control == settings::Control::Switch;
                let label = if switch { row.label.to_string() } else { format!("{}: {}", row.label, row.value) };
                let style = if switch && row.on { Style::On } else { Style::Plain };
                let r = f.place(chip_w(&label, s, if switch { 0.0 } else { 44.0 }));
                chips.push(Chip { rect: r, act: Act::Set(*kind, 0), label, style, stepper: !switch });
            }
            y = f.newline() + 12.0 * s;
        }
        y += pad;
        return finish(screen, config, w, y, chips, headers, cards, s);
    }

    if ed.tab == Tab::Layouts {
        let (cols, g) = (4, 10.0 * s);
        let cw = (inner - g * (cols - 1) as f32) / cols as f32;
        let card = cw * 0.625 + 34.0 * s;
        for (i, (name, label)) in LAYOUTS.iter().enumerate() {
            let r = Rect::new(x0 + (i % cols) as f32 * (cw + g), y + (i / cols) as f32 * (card + g), cw, card);
            let style = if config.uses_layout(name) { Style::On } else { Style::Plain };
            chips.push(Chip { rect: r, act: Act::Layout(name), label: (*label).into(), style, stepper: false });
        }
        y += LAYOUTS.len().div_ceil(cols) as f32 * (card + g) + 4.0 * s;
        if !ed.own.is_empty() {
            for (i, (n, _)) in ed.own.iter().take(OWN_MAX).enumerate() {
                let r = Rect::new(x0 + i as f32 * (cw + g), y, cw, card);
                chips.push(Chip { rect: r, act: Act::Own(*n), label: format!("{} {n}", leafy_core::i18n::t("Mine")), style: Style::Plain, stepper: false });
                let d = 26.0 * s;
                chips.push(Chip { rect: Rect::new(r.right() - d - 12.0 * s, r.y + 12.0 * s, d, d), act: Act::DropOwn(*n), label: "×".into(), style: Style::Danger, stepper: false });
            }
            y += card + g + 4.0 * s;
        }
        if ed.own.len() < OWN_MAX {
            let keep = leafy_core::i18n::t("Keep this look as mine");
            chips.push(Chip { rect: Rect::new(x0, y, chip_w(keep, s, 10.0), ch), act: Act::Keep, label: keep.into(), style: Style::Plain, stepper: false });
            y += ch + 14.0 * s;
        }
        headers.push(Header { pos: (x0, y + 10.0 * s), text: leafy_core::i18n::t("Pinned apps stay. You can change everything afterwards.").into(), big: false });
        y += 14.0 * s + pad;
        return finish(screen, config, w, y, chips, headers, cards, s);
    }

    // --- bar selector ---
    let mut f = Flow::new(x0, y, inner, ch, gap);
    for (i, b) in config.bars.iter().enumerate() {
        let label = if b.role == Role::Status {
            leafy_core::i18n::t("Status bar (tablet)").to_string()
        } else {
            format!("{} · {}", b.id, leafy_core::i18n::t(b.edge.name()))
        };
        let r = f.place(chip_w(&label, s, 0.0));
        chips.push(Chip { rect: r, act: Act::SelBar(i), label, style: if i == ed.bar { Style::On } else { Style::Plain }, stepper: false });
    }
    let r = f.place(chip_w(leafy_core::i18n::t("+ Bar"), s, 0.0));
    chips.push(Chip { rect: r, act: Act::AddBar, label: leafy_core::i18n::t("+ Bar").into(), style: Style::Plain, stepper: false });
    let copy = leafy_core::i18n::t("Copy bar");
    chips.push(Chip { rect: f.place(chip_w(copy, s, 0.0)), act: Act::CopyBar, label: copy.into(), style: Style::Plain, stepper: false });
    if config.bars.len() > 1 {
        let r = f.place(chip_w(leafy_core::i18n::t("Delete bar"), s, 0.0));
        chips.push(Chip { rect: r, act: Act::DelBar, label: leafy_core::i18n::t("Delete bar").into(), style: Style::Danger, stepper: false });
    }
    y = f.newline() + 10.0 * s;

    let Some(bar) = config.bars.get(ed.bar) else {
        let h = y + pad;
        return finish(screen, config, w, h, chips, headers, cards, s);
    };

    // --- properties ---
    if ed.tab == Tab::Bar {
    headers.push(Header { pos: (x0, y + 4.0 * s), text: leafy_core::i18n::t("Bar").into(), big: false });
    y += 14.0 * s;
    let mut f = Flow::new(x0, y, inner, ch, gap);
    let radius_label = bar.radius.map_or(kv("Radius", leafy_core::i18n::t("auto")), |r| kv("Radius", r.round() as i32));
    let v = bar.edge.is_vertical();
    let (edge_gap, end_gap) = if v { (bar.margin.left, bar.margin.top) } else { (bar.margin.top, bar.margin.left) };
    let (pad_in, pad_end) = if v { (bar.padding.left, bar.padding.top) } else { (bar.padding.top, bar.padding.left) };
    let on = |yes: bool| if yes { Style::On } else { Style::Plain };
    let color = COLORS.iter().find(|(n, _)| *n == bar.background).map_or(bar.background.as_str(), |(_, l)| leafy_core::i18n::t(l));
    let align = zone_name(bar.align, v);
    let mut props: Vec<(Prop, String, Style, bool)> = vec![
        (Prop::Role, kv("Kind", leafy_core::i18n::t(role_name(bar.role))), Style::Plain, false),
        (Prop::Edge, kv("Edge", leafy_core::i18n::t(bar.edge.name())), Style::Plain, false),
        (Prop::Length, length_label(bar.length), Style::Plain, false),
        (Prop::Thickness, kv("Thickness", bar.thickness.round() as i32), Style::Plain, true),
        (Prop::Align, kv("Position", align), Style::Plain, false),
        (Prop::Offset, kv("Shift", bar.offset.round() as i32), Style::Plain, true),
        (Prop::EdgeGap, kv("From the edge", edge_gap.round() as i32), Style::Plain, true),
        (Prop::EndGap, kv("From the ends", end_gap.round() as i32), Style::Plain, true),
        (Prop::Gap, kv("Gap", bar.gap.round() as i32), Style::Plain, true),
        (Prop::Padding, kv("Inner space", pad_in.round() as i32), Style::Plain, true),
        (Prop::EndPadding, kv("Inner space, ends", pad_end.round() as i32), Style::Plain, true),
        (Prop::Hiding, kv("Hides", leafy_core::i18n::t(hiding(bar).1)), Style::Plain, false),
        (Prop::BarBg, "Bar background".into(), on(bar.bar_bg), false),
        (Prop::ItemBg, "Element background".into(), on(bar.item_bg), false),
        (Prop::Material, kv("Material", leafy_core::i18n::t(if bar.glass == "solid" { "solid" } else { "glass" })), Style::Plain, false),
        (Prop::Color, kv("Colour", color), Style::Plain, false),
        (Prop::Opacity, kv("Opacity", bar.opacity.map_or(leafy_core::i18n::t("auto").to_string(), |o| format!("{:.0}%", o * 100.0))), Style::Plain, true),
        (Prop::Radius, radius_label, Style::Plain, true),
        (Prop::Shadow, "Shadow".into(), on(bar.shadow), false),
        (Prop::Floating, "Floating".into(), on(bar.floating), false),
        (Prop::Reverse, "Reverse order".into(), on(bar.reverse), false),
        (Prop::AccentBorder, "Accent border".into(), on(bar.accent_border), false),
    ];
    if bar.role != Role::Dock {
        props.push((Prop::AccentBar, "Accent border round the bar".into(), on(bar.accent_bar), false));
    }
    if bar.accent_border || bar.accent_bar {
        props.push((Prop::BorderPx, kv("Border", format!("{:.1} px", bar.border_px)), Style::Plain, true));
    }
    if ed.monitors.len() > 1 || bar.monitor.is_some() {
        let on = bar.monitor.clone().unwrap_or_else(|| leafy_core::i18n::t("all").into());
        props.push((Prop::Monitor, kv("Screen", on), Style::Plain, false));
    }
    for (p, label, style, stepper) in props {
        let label = leafy_core::i18n::t(&label).to_string();
        let extra = if stepper { 44.0 } else { 0.0 };
        let r = f.place(chip_w(&label, s, extra));
        chips.push(Chip { rect: r, act: Act::Prop(p, 0), label, style, stepper });
    }
    y = f.newline() + 4.0 * s;
    headers.push(Header { pos: (x0, y + 10.0 * s), text: leafy_core::i18n::t("Drag a bar by an empty spot to move it to another edge.").into(), big: false });
    y += 14.0 * s + pad;
    return finish(screen, config, w, y, chips, headers, cards, s);
    }

    // --- elements ---
    {
        // While an element is being changed, its options take this place.
        if ed.sel.is_none() {
        headers.push(Header { pos: (x0, y + 4.0 * s), text: leafy_core::i18n::t("Drag onto a bar, or tap to add. Drag off a bar to remove.").into(), big: false });
        y += 14.0 * s;
        let mut f = Flow::new(x0, y, inner, ch, gap);
        for (kind, label) in KINDS.iter().copied().chain(crate::addons::elements()) {
            let label = leafy_core::i18n::t(label).to_string();
            let r = f.place(chip_w(&label, s, 0.0));
            chips.push(Chip { rect: r, act: Act::Add(kind), label, style: Style::Plain, stepper: false });
        }
        y = f.newline() + 12.0 * s;
        }
        let col_gap = 12.0 * s;
        let col_w = (inner - col_gap * 2.0) / 3.0;
        let mut tallest = 0.0f32;
        let card_top = y - 6.0 * s;
        for (ci, zone) in [Align::Start, Align::Center, Align::End].into_iter().enumerate() {
            let cx = x0 + ci as f32 * (col_w + col_gap);
            // New elements go to the zone that is lit.
            let on = ed.zone.unwrap_or(Align::End) == zone;
            let name = zone_name(zone, bar.edge.is_vertical());
            chips.push(Chip { rect: Rect::new(cx, y, col_w, 32.0 * s), act: Act::Zone(zone), label: name.into(), style: if on { Style::On } else { Style::Plain }, stepper: false });
            let mut cy = y + 38.0 * s;
            for (i, wgt) in bar.zone(zone).widgets.iter().enumerate() {
                let sel = ed.sel == Some((zone, i));
                let mut label = kind_label(&wgt.kind).to_string();
                if !wgt.visible {
                    label.push_str(leafy_core::i18n::t(" (hidden)"));
                }
                chips.push(Chip {
                    rect: Rect::new(cx, cy, col_w, 32.0 * s),
                    act: Act::SelWidget(zone, i),
                    label,
                    style: if sel { Style::On } else { Style::Plain },
                    stepper: false,
                });
                cy += 32.0 * s + 4.0 * s;
            }
            tallest = tallest.max(cy - y);
        }
        for ci in 0..3 {
            let cx = x0 + ci as f32 * (col_w + col_gap);
            cards.push(Rect::new(cx - 8.0 * s, card_top, col_w + 16.0 * s, tallest.max(60.0 * s) + 14.0 * s));
        }
        y += tallest.max(60.0 * s) + 18.0 * s;

        // Actions for the selected element.
        if let Some((zone, i)) = ed.sel {
            if let Some(wgt) = bar.zone(zone).widgets.get(i) {
                headers.push(Header { pos: (x0, y + 4.0 * s), text: kind_label(&wgt.kind).to_string(), big: false });
                y += 14.0 * s;
                let mut f = Flow::new(x0, y, inner, ch, gap);
                let acts: Vec<(Act, String, Style)> = vec![
                    (Act::Move(-1), "Earlier".into(), Style::Plain),
                    (Act::Move(1), "Later".into(), Style::Plain),
                    (Act::ToZone(Align::Start), "To the start".into(), if zone == Align::Start { Style::On } else { Style::Plain }),
                    (Act::ToZone(Align::Center), "To the middle".into(), if zone == Align::Center { Style::On } else { Style::Plain }),
                    (Act::ToZone(Align::End), "To the end".into(), if zone == Align::End { Style::On } else { Style::Plain }),
                    (Act::Size, size_label(wgt.size), Style::Plain),
                    (Act::Visible, if wgt.visible { "Hide".into() } else { "Show".into() }, Style::Plain),
                    (Act::Remove, "Remove".into(), Style::Danger),
                ];
                for (act, label, style) in acts {
                    let label = leafy_core::i18n::t(&label).to_string();
                    let r = f.place(chip_w(&label, s, 0.0));
                    chips.push(Chip { rect: r, act, label, style, stepper: false });
                }
                f.newline();
                for o in options(&wgt.kind) {
                    let now = wgt.get(o.key).filter(|v| *v != "%H:%M").unwrap_or("");
                    let value = o.values.iter().find(|(v, _)| *v == now).map_or(now, |(_, l)| leafy_core::i18n::t(l));
                    let label = kv(o.label, value);
                    let r = f.place(chip_w(&label, s, 44.0));
                    chips.push(Chip { rect: r, act: Act::Opt(o.key, 0), label, style: if now.is_empty() { Style::Plain } else { Style::On }, stepper: true });
                }
                y = f.newline();
            }
        }
        y += pad;
    }
    finish(screen, config, w, y, chips, headers, cards, s)
}

fn finish(screen: Rect, config: &Config, w: f32, h: f32, mut chips: Vec<Chip>, mut headers: Vec<Header>, mut cards: Vec<Rect>, s: f32) -> Built {
    // In the middle, clear of the bars on every edge.
    let _ = config;
    let px = screen.x + (screen.w - w) * 0.5;
    let py = (screen.y + (screen.h - h) * 0.5).max(screen.y + 8.0 * s);
    for c in &mut chips {
        c.rect.x += px;
        c.rect.y += py;
    }
    for hd in &mut headers {
        hd.pos.0 += px;
        hd.pos.1 += py;
    }
    for c in &mut cards {
        c.x += px;
        c.y += py;
    }
    Built { cards, panel: Rect::new(px, py, w, h), chips, headers }
}

/// Resolve a click. Steppers use the side of the chip that was hit.
pub fn hit(built: &Built, x: f32, y: f32) -> Option<Act> {
    if !built.panel.contains(x, y) {
        return None;
    }
    // The last ones lie on top (the × of a kept layout).
    for c in built.chips.iter().rev() {
        if c.rect.contains(x, y) {
            // A stepper goes the way of the side tapped; a choice goes on.
            let delta = if c.stepper && x < c.rect.x + c.rect.w * 0.5 { -1 } else { 1 };
            match c.act {
                Act::Prop(p, _) => return Some(Act::Prop(p, delta)),
                Act::Opt(o, _) => return Some(Act::Opt(o, delta)),
                Act::Set(k, _) => return Some(Act::Set(k, delta)),
                _ => {}
            }
            return Some(c.act.clone());
        }
    }
    Some(Act::Chrome)
}

fn cycle<T: Copy + PartialEq>(items: &[T], cur: T, delta: i32) -> T {
    let i = items.iter().position(|x| *x == cur).unwrap_or(0) as i32;
    items[(i + delta).rem_euclid(items.len() as i32) as usize]
}

fn unique_id(bar: &BarSpec, kind: &str) -> String {
    let taken = |id: &str| bar.widgets().any(|w| w.id == id);
    if !taken(kind) {
        return kind.to_string();
    }
    (2..).map(|n| format!("{kind}{n}")).find(|id| !taken(id)).unwrap_or_else(|| kind.to_string())
}

impl BarEditor {
    pub fn begin(&mut self, dir: std::path::PathBuf) {
        self.past.clear();
        self.own = Config::own_layouts(&dir);
        self.dir = dir;
    }

    fn remember(&mut self, before: DeskLook, config: &Config) {
        if before != config.desk_look() {
            self.past.push(before);
            if self.past.len() > 40 {
                self.past.remove(0);
            }
        }
    }

    pub fn undo(&mut self, config: &mut Config) -> bool {
        let Some(l) = self.past.pop() else { return false };
        config.set_desk_look(l);
        self.bar = self.bar.min(config.bars.len().saturating_sub(1));
        self.sel = None;
        true
    }
}

/// Apply one action. Returns true when the config changed.
pub fn apply(config: &mut Config, ed: &mut BarEditor, act: Act) -> bool {
    if act == Act::Undo {
        return ed.undo(config);
    }
    let before = config.desk_look();
    let changed = change(config, ed, act);
    if changed {
        ed.remember(before, config);
    }
    changed
}

fn change(config: &mut Config, ed: &mut BarEditor, act: Act) -> bool {
    ed.bar = ed.bar.min(config.bars.len().saturating_sub(1));
    match act {
        Act::Chrome | Act::Undo => false,
        Act::Set(kind, d) => settings::adjust(config, kind, d),
        Act::Keep => {
            let n = (1..).find(|n| !ed.own.iter().any(|o| o.0 == *n)).unwrap_or(1);
            if let Err(err) = config.save_layout(&ed.dir, n) {
                eprintln!("leafyui: layout not kept: {err:?}");
            }
            ed.own = Config::own_layouts(&ed.dir);
            false
        }
        Act::DropOwn(n) => {
            let _ = std::fs::remove_file(ed.dir.join(format!("own-{n}.conf")));
            ed.own.retain(|o| o.0 != n);
            false
        }
        Act::Own(n) => {
            let Some((_, own)) = ed.own.iter().find(|o| o.0 == n) else { return false };
            config.apply_layout(own);
            ed.bar = 0;
            ed.sel = None;
            true
        }
        Act::Done => {
            ed.open = false;
            false
        }
        Act::SelBar(i) => {
            if i < config.bars.len() {
                ed.bar = i;
                ed.sel = None;
            }
            false
        }
        Act::AddBar => {
            let n = (1..).find(|n| !config.bars.iter().any(|b| b.id == format!("bar{n}"))).unwrap_or(1);
            let mut bar = BarSpec::default();
            bar.id = format!("bar{n}");
            bar.edge = if config.bars.iter().any(|b| b.role == Role::Bar && b.edge == Edge::Top) { Edge::Bottom } else { Edge::Top };
            bar.thickness = 38.0;
            bar.floating = true;
            bar.margin = Edges::symmetric(5.0, 5.0);
            bar.padding = Edges::symmetric(0.0, 0.0);
            bar.gap = 3.0;
            bar.center = Zone::new(Align::Center, vec![WidgetSpec::new("clock")]);
            config.bars.push(bar);
            ed.bar = config.bars.len() - 1;
            ed.sel = None;
            true
        }
        Act::DelBar => {
            if config.bars.len() > 1 && ed.bar < config.bars.len() {
                config.bars.remove(ed.bar);
                ed.bar = ed.bar.min(config.bars.len() - 1);
                ed.sel = None;
                return true;
            }
            false
        }
        Act::CopyBar => {
            let Some(mut bar) = config.bars.get(ed.bar).cloned() else { return false };
            let from = bar.id.clone();
            let n = (1..).find(|n| !config.bars.iter().any(|b| b.id == format!("bar{n}"))).unwrap_or(1);
            bar.id = format!("bar{n}");
            bar.set_edge(match bar.edge {
                Edge::Top => Edge::Bottom,
                Edge::Bottom => Edge::Top,
                Edge::Left => Edge::Right,
                Edge::Right => Edge::Left,
            });
            // Its elements' own options come along.
            let own: Vec<_> = config.widget_props.iter().filter_map(|(k, p)| Some((k.strip_prefix(&format!("{from}."))?.to_string(), p.clone()))).collect();
            config.widget_props.extend(own.into_iter().map(|(k, p)| (format!("{}.{k}", bar.id), p)));
            config.bars.push(bar);
            ed.bar = config.bars.len() - 1;
            ed.sel = None;
            true
        }
        Act::Opt(key, d) => {
            let Some((zone, i)) = ed.sel else { return false };
            let Some(w) = config.bars.get(ed.bar).and_then(|b| b.zone(zone).widgets.get(i)) else { return false };
            let Some(o) = options(&w.kind).into_iter().find(|o| o.key == key) else { return false };
            let now = w.get(key).filter(|v| *v != "%H:%M").unwrap_or("");
            let at = o.values.iter().position(|(v, _)| *v == now).unwrap_or(0) as i32;
            let next = o.values[(at + d).rem_euclid(o.values.len() as i32) as usize].0;
            let id = w.id.clone();
            config.set_widget_prop(ed.bar, &id, key, next);
            true
        }
        Act::Prop(p, d) => {
            let Some(bar) = config.bars.get_mut(ed.bar) else { return false };
            match p {
                Prop::Role if bar.role == Role::Status => return false,
                Prop::Role => bar.role = cycle(&[Role::Bar, Role::Taskbar, Role::Dock], bar.role, d),
                Prop::Edge => bar.set_edge(cycle(&[Edge::Top, Edge::Right, Edge::Bottom, Edge::Left], bar.edge, d)),
                Prop::Thickness => bar.thickness = (bar.thickness + d as f32 * 2.0).clamp(24.0, 120.0),
                Prop::Length => {
                    let order = [Length::Full, Length::Fit, Length::Fixed(320.0), Length::Fixed(480.0), Length::Fixed(640.0), Length::Fixed(800.0), Length::Fixed(960.0), Length::Fixed(1200.0)];
                    let cur = match bar.length {
                        Length::Fixed(v) => order[2..].iter().copied().min_by(|a, b| {
                            let off = |l: &Length| if let Length::Fixed(x) = l { (x - v).abs() } else { f32::MAX };
                            off(a).total_cmp(&off(b))
                        }).unwrap_or(Length::Fixed(640.0)),
                        other => other,
                    };
                    bar.length = cycle(&order, cur, d);
                }
                Prop::Gap => bar.gap = (bar.gap + d as f32).clamp(0.0, 32.0),
                Prop::Radius => {
                    let cur = bar.radius.unwrap_or(18.0);
                    let next = cur + d as f32 * 2.0;
                    bar.radius = if next < 0.0 { None } else { Some(next.min(40.0)) };
                }
                Prop::BorderPx => bar.border_px = (bar.border_px + d as f32 * 0.5).clamp(0.5, 8.0),
                Prop::Floating => bar.floating = !bar.floating,
                Prop::Align => bar.align = cycle(&[Align::Start, Align::Center, Align::End], bar.align, d),
                Prop::Offset => bar.offset = (bar.offset + d as f32 * 8.0).clamp(-2000.0, 2000.0),
                Prop::EdgeGap | Prop::EndGap | Prop::Padding | Prop::EndPadding => {
                    let across = matches!(p, Prop::EdgeGap | Prop::Padding);
                    let e = if matches!(p, Prop::EdgeGap | Prop::EndGap) { &mut bar.margin } else { &mut bar.padding };
                    let step = |v: &mut f32| *v = (*v + d as f32).clamp(0.0, 200.0);
                    if across == bar.edge.is_vertical() {
                        step(&mut e.left);
                        step(&mut e.right);
                    } else {
                        step(&mut e.top);
                        step(&mut e.bottom);
                    }
                }
                Prop::Material => bar.glass = if bar.glass == "solid" { "bar" } else { "solid" }.into(),
                Prop::Color => {
                    let at = COLORS.iter().position(|(n, _)| *n == bar.background).unwrap_or(0) as i32;
                    bar.background = COLORS[(at + d).rem_euclid(COLORS.len() as i32) as usize].0.into();
                }
                Prop::Opacity => {
                    // Down from "auto" starts at full; past either end is "auto".
                    let next = bar.opacity.map_or(if d < 0 { 1.0 } else { 0.0 }, |o| ((o * 20.0).round() + d as f32) / 20.0);
                    bar.opacity = (0.0..=1.0).contains(&next).then_some(next);
                }
                Prop::Shadow => bar.shadow = !bar.shadow,
                Prop::Reverse => bar.reverse = !bar.reverse,
                Prop::Monitor => {
                    let mut all: Vec<Option<String>> = vec![None];
                    all.extend(ed.monitors.iter().cloned().map(Some));
                    let at = all.iter().position(|m| *m == bar.monitor).unwrap_or(0) as i32;
                    bar.monitor = all[(at + d).rem_euclid(all.len() as i32) as usize].clone();
                }
                Prop::Hiding => {
                    let (hide, dodge, reserve) = [(false, false, true), (true, true, false), (true, false, false), (false, false, false)][((hiding(bar).0 as i32 + d).rem_euclid(4)) as usize];
                    (bar.autohide, bar.autohide_overlap, bar.reserve_space) = (hide, dodge, reserve);
                }
                Prop::BarBg => bar.bar_bg = !bar.bar_bg,
                Prop::ItemBg => bar.item_bg = !bar.item_bg,
                Prop::AccentBar => bar.accent_bar = !bar.accent_bar,
                Prop::AccentBorder => bar.accent_border = !bar.accent_border,
            }
            true
        }
        Act::SelWidget(z, i) => {
            ed.sel = if ed.sel == Some((z, i)) { None } else { Some((z, i)) };
            false
        }
        Act::Zone(z) => {
            ed.zone = Some(z);
            ed.sel = None;
            false
        }
        Act::Tab(tab) => {
            ed.tab = tab;
            false
        }
        Act::Layout(name) => {
            ed.bar = 0;
            ed.sel = None;
            config.apply_preset(name)
        }
        Act::Add(kind) => {
            let zone = ed.zone.unwrap_or(Align::End);
            let Some(bar) = config.bars.get_mut(ed.bar) else { return false };
            let mut w = new_widget(kind);
            w.id = unique_id(bar, kind);
            let zn = bar.zone_mut(zone);
            zn.align = Some(zone);
            zn.widgets.push(w);
            ed.sel = Some((zone, bar.zone(zone).widgets.len() - 1));
            true
        }
        Act::Remove | Act::Move(_) | Act::ToZone(_) | Act::Size | Act::Visible => {
            let Some((zone, i)) = ed.sel else { return false };
            let Some(bar) = config.bars.get_mut(ed.bar) else { return false };
            if i >= bar.zone(zone).widgets.len() {
                ed.sel = None;
                return false;
            }
            match act {
                Act::Remove => {
                    bar.zone_mut(zone).widgets.remove(i);
                    ed.sel = None;
                }
                Act::Move(d) => {
                    let list = &mut bar.zone_mut(zone).widgets;
                    let j = i as i32 + d;
                    if j < 0 || j as usize >= list.len() {
                        return false;
                    }
                    list.swap(i, j as usize);
                    ed.sel = Some((zone, j as usize));
                }
                Act::ToZone(target) => {
                    if target == zone {
                        return false;
                    }
                    let w = bar.zone_mut(zone).widgets.remove(i);
                    let zn = bar.zone_mut(target);
                    zn.align = Some(target);
                    zn.widgets.push(w);
                    ed.sel = Some((target, bar.zone(target).widgets.len() - 1));
                }
                Act::Size => {
                    let w = &mut bar.zone_mut(zone).widgets[i];
                    w.size = match w.size {
                        Size::Intrinsic => Size::Weight(1.0),
                        Size::Weight(_) => Size::Fixed(64.0),
                        Size::Fixed(v) if v < 100.0 => Size::Fixed(128.0),
                        Size::Fixed(_) => Size::Intrinsic,
                    };
                }
                Act::Visible => {
                    let w = &mut bar.zone_mut(zone).widgets[i];
                    w.visible = !w.visible;
                }
                _ => {}
            }
            true
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn paint(
    ed: &BarEditor,
    config: &Config,
    bars: &[Live],
    screen: Rect,
    theme: &Theme,
    text: &mut TextEngine,
    quads: &mut Vec<TextQuad>,
    scene: &mut Scene,
    scale: f32,
) {
    if !ed.open {
        return;
    }
    let s = scale;
    let b = build(config, ed, screen, s);
    let r = &theme.roles;
    paint_live(ed, bars, screen, theme, scene, s);
    let corner = 30.0 * s;
    scene.push_shadow_off(b.panel, 10.0 * s, corner, Color::BLACK.with_alpha(0.32), 28.0 * s);
    scene.push_glass(b.panel, corner, theme.panel_glass(r.container, 0.96));

    for c in &b.cards {
        crate::pane(scene, theme, *c, leafy_render::Corners::uniform(22.0 * s), theme.card());
    }
    quads.clear();
    for h in &b.headers {
        let (px, font, col) = if h.big { (22.0 * s, 1, r.on_surface) } else { (12.0 * s, 1, r.on_surface_variant) };
        text.layout(&h.text, font, px, h.pos.0, h.pos.1, col, quads);
    }
    scene.push_text(quads, Some(b.panel));

    for c in &b.chips {
        if let Act::Layout(name) = c.act {
            paint_layout(c, &Config::layout_bars(name).unwrap_or_default(), theme, text, quads, scene, s);
            continue;
        }
        if let Act::Own(n) = c.act {
            if let Some((_, own)) = ed.own.iter().find(|o| o.0 == n) {
                paint_layout(c, &own.bars, theme, text, quads, scene, s);
            }
            continue;
        }
        if let Act::Tab(tab) = c.act {
            // One joined row: small corners between the tabs.
            let on = ed.tab == tab;
            let (big, small) = (c.rect.h * if on { 0.3 } else { 0.5 }, 6.0 * s);
            let end = |here: bool| if on || here { big } else { small };
            let (l, e) = (end(tab == Tab::Layouts), end(tab == Tab::Look));
            let corners = leafy_render::Corners { tl: l, bl: l, tr: e, br: e };
            crate::pane(scene, theme, c.rect, corners, if on { r.primary } else { theme.control() });
            quads.clear();
            let tw = text.measure(&c.label, 1, 13.0 * s);
            text.layout(&c.label, 1, 13.0 * s, c.rect.x + (c.rect.w - tw) * 0.5, c.rect.y + c.rect.h * 0.5 + 4.7 * s, if on { r.on_primary } else { r.on_surface }, quads);
            scene.push_text(quads, Some(c.rect));
            continue;
        }
        let (bg, fg) = match c.style {
            Style::Plain => (theme.control(), r.on_surface),
            Style::On => (r.primary, r.on_primary),
            Style::Primary => (r.primary, r.on_primary),
            Style::Danger => (r.error_container.with_alpha(0.7), r.on_error_container),
        };
        // Active controls are less round than inactive ones.
        let rad = match (c.style, &c.act) {
            (Style::On | Style::Primary, _) => c.rect.h * 0.3,
            (_, Act::SelWidget(..)) => c.rect.h * 0.5,
            _ => c.rect.h * 0.5,
        };
        crate::pane(scene, theme, c.rect, leafy_render::Corners::uniform(rad), bg);
        quads.clear();
        let px = 12.5 * s;
        let base = c.rect.y + c.rect.h * 0.5 + 4.5 * s;
        if c.stepper {
            let m = "−";
            text.layout(m, 1, 15.0 * s, c.rect.x + 14.0 * s, base + 0.5 * s, fg, quads);
            let p = "+";
            let pw = text.measure(p, 1, 15.0 * s);
            text.layout(p, 1, 15.0 * s, c.rect.right() - 14.0 * s - pw, base + 0.5 * s, fg, quads);
            let w = text.measure(&c.label, 1, px);
            text.layout(&c.label, 1, px, c.rect.x + (c.rect.w - w) * 0.5, base, fg, quads);
        } else if matches!(c.act, Act::SelWidget(..)) {
            text.layout(&c.label, 1, px, c.rect.x + 14.0 * s, base, fg, quads);
        } else {
            let w = text.measure(&c.label, 1, px);
            text.layout(&c.label, 1, px, c.rect.x + (c.rect.w - w) * 0.5, base, fg, quads);
        }
        scene.push_text(quads, Some(c.rect));
    }
    paint_ghost(ed, bars, screen, theme, text, quads, scene, s);
}

/// Outlines on the bars themselves: what can be taken hold of.
fn paint_live(ed: &BarEditor, bars: &[Live], screen: Rect, theme: &Theme, scene: &mut Scene, s: f32) {
    let r = &theme.roles;
    let ring = |scene: &mut Scene, rect: Rect, radius: f32, w: f32, color: Color| {
        let inner = Rect::new(rect.x + w, rect.y + w, (rect.w - 2.0 * w).max(0.0), (rect.h - 2.0 * w).max(0.0));
        let c = leafy_render::Corners::uniform;
        scene.push_ring_corners(rect, c(radius), inner, c((radius - w).max(0.0)), color);
    };
    for b in bars {
        let here = ed.bar == b.bar;
        ring(scene, b.rect, (b.rect.w.min(b.rect.h) * 0.5).min(20.0 * s), 2.0 * s, r.primary.with_alpha(if here { 0.9 } else { 0.35 }));
        for (zone, index, _, rect) in &b.items {
            let selected = here && ed.sel == Some((*zone, *index));
            let radius = (rect.w.min(rect.h) * 0.3).min(14.0 * s);
            if selected {
                scene.push_solid(*rect, radius, r.primary.with_alpha(0.22));
            }
            ring(scene, *rect, radius, 1.5 * s, r.primary.with_alpha(if selected { 1.0 } else { 0.45 }));
        }
    }
    // Where a dragged bar would go: a strip along that edge.
    if let Some(Drag { grab: Grab::Bar(_), at, live: true, .. }) = &ed.drag {
        let t = 44.0 * s;
        let strip = match edge_at(screen, at.0, at.1) {
            Edge::Top => Rect::new(screen.x, screen.y, screen.w, t),
            Edge::Bottom => Rect::new(screen.x, screen.bottom() - t, screen.w, t),
            Edge::Left => Rect::new(screen.x, screen.y, t, screen.h),
            Edge::Right => Rect::new(screen.right() - t, screen.y, t, screen.h),
        };
        scene.push_solid(strip, 0.0, r.primary.with_alpha(0.35));
    }
}

/// The element under the pointer, and the line where it would land.
#[allow(clippy::too_many_arguments)]
fn paint_ghost(ed: &BarEditor, bars: &[Live], screen: Rect, theme: &Theme, text: &mut TextEngine, quads: &mut Vec<TextQuad>, scene: &mut Scene, s: f32) {
    let Some(d) = ed.drag.as_ref().filter(|d| d.live) else { return };
    let r = &theme.roles;
    let (kind, new) = match &d.grab {
        Grab::Element { kind, .. } => (kind.as_str(), false),
        Grab::New(kind) => (*kind, true),
        Grab::Bar(_) => return,
    };
    let slot = slot_at(bars, d, s);
    if let Some(slot) = &slot {
        scene.push_solid(slot.mark, 2.0 * s, r.primary);
    }
    let gone = slot.is_none() && !new;
    let label = if gone { format!("{}: {}", leafy_core::i18n::t("Remove"), kind_label(kind)) } else { kind_label(kind).to_string() };
    let (h, px) = (36.0 * s, 13.0 * s);
    let w = text.measure(&label, 1, px) + 32.0 * s;
    let x = (d.at.0 - w * 0.5).clamp(screen.x, (screen.right() - w).max(screen.x));
    let y = (d.at.1 - h * 0.5).clamp(screen.y, (screen.bottom() - h).max(screen.y));
    let rect = Rect::new(x, y, w, h);
    scene.push_shadow_off(rect, 4.0 * s, h * 0.3, Color::BLACK.with_alpha(0.3), 14.0 * s);
    let (bg, fg) = if gone { (r.error_container, r.on_error_container) } else { (r.primary_container, r.on_primary_container) };
    scene.push_solid(rect, h * 0.3, bg);
    quads.clear();
    text.layout(&label, 1, px, x + 16.0 * s, y + h * 0.5 + px * 0.36, fg, quads);
    scene.push_text(quads, Some(rect));
}

/// A layout's card: a small screen with its bars, and its name.
fn paint_layout(c: &Chip, bars: &[BarSpec], theme: &Theme, text: &mut TextEngine, quads: &mut Vec<TextQuad>, scene: &mut Scene, s: f32) {
    let r = &theme.roles;
    let on = c.style == Style::On;
    crate::pane(scene, theme, c.rect, leafy_render::Corners::uniform(16.0 * s), if on { r.primary_container } else { theme.card() });
    let inset = 8.0 * s;
    let shot = Rect::new(c.rect.x + inset, c.rect.y + inset, c.rect.w - inset * 2.0, c.rect.h - 34.0 * s - inset);
    scene.push_solid(shot, 9.0 * s, r.primary.mix(r.surface, 0.62));
    // A window, so the bars have something to stand beside.
    let win = Rect::new(shot.x + shot.w * 0.27, shot.y + shot.h * 0.24, shot.w * 0.46, shot.h * 0.44);
    scene.push_solid(win, 5.0 * s, r.surface.with_alpha(0.75));
    // The layout's own bars, worked out on a small screen.
    let k = shot.w / 760.0;
    let flat: Vec<&BarSpec> = bars.iter().filter(|b| !b.edge.is_vertical()).collect();
    let screen = Rect::new(0.0, 0.0, 760.0, shot.h / k);
    let beside = leafy_core::layout::work_area(screen, &flat);
    let place = |q: Rect| Rect::new(shot.x + q.x * k, shot.y + q.y * k, q.w * k, q.h * k);
    for spec in bars {
        let vertical = spec.edge.is_vertical();
        let at = leafy_core::layout::resolve(spec, if vertical { beside } else { screen }, |w| match w.kind.as_str() {
            "dock" => 4.0 * 54.0,
            "workspaces" => 92.0,
            "clock" => if vertical { 60.0 } else { 78.0 },
            "music" => if vertical { 70.0 } else { 120.0 },
            "winctl" | "visualizer" | "lyrics" => 0.0,
            "launcher" | "tray" | "power" => 40.0,
            _ => 30.0,
        });
        let whole = spec.bar_bg || spec.role == Role::Dock;
        let body = place(at.rect);
        if whole {
            let round = if spec.radius == Some(0.0) { 0.0 } else { body.w.min(body.h) * 0.35 };
            scene.push_solid(body, round, r.surface.with_alpha(0.88));
        }
        for p in &at.placements {
            let q = place(p.rect);
            if q.w < 0.5 || q.h < 0.5 {
                continue;
            }
            if spec.item_bg && !whole {
                scene.push_solid(q, q.w.min(q.h) * 0.5, r.surface.with_alpha(0.88));
            }
            let (cx, cy, d) = (q.x + q.w * 0.5, q.y + q.h * 0.5, q.w.min(q.h) * 0.62);
            if p.kind == "dock" {
                let step = 54.0 * k;
                for i in 0..4 {
                    let o = (i as f32 - 1.5) * step;
                    let (x, y) = if vertical { (cx, cy + o) } else { (cx + o, cy) };
                    scene.push_solid(Rect::new(x - d * 0.5, y - d * 0.5, d, d), d * 0.5, [r.primary, r.tertiary, r.secondary, r.primary][i]);
                }
            } else {
                let long = matches!(p.kind.as_str(), "clock" | "music" | "workspaces");
                let t = d * 0.5;
                let (w, h) = match (long, vertical) {
                    (true, false) => (q.w * 0.6, t),
                    (true, true) => (t, q.h * 0.6),
                    _ => (t, t),
                };
                let color = if p.kind == "launcher" { r.primary } else { r.on_surface.with_alpha(0.75) };
                scene.push_solid(Rect::new(cx - w * 0.5, cy - h * 0.5, w, h), w.min(h) * 0.5, color);
            }
        }
    }
    quads.clear();
    let px = 13.0 * s;
    let w = text.measure(&c.label, 1, px);
    let fg = if on { r.on_primary_container } else { r.on_surface };
    text.layout(&c.label, 1, px, c.rect.x + (c.rect.w - w) * 0.5, c.rect.bottom() - 17.0 * s + px * 0.36, fg, quads);
    scene.push_text(quads, Some(c.rect));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen() -> Rect {
        Rect::new(0.0, 0.0, 1600.0, 900.0)
    }

    #[test]
    fn panel_fits_on_screen_and_has_chips() {
        let cfg = Config::default();
        for tab in [Tab::Layouts, Tab::Elements, Tab::Look] {
            let b = build(&cfg, &BarEditor { open: true, tab, ..Default::default() }, screen(), 1.0);
            assert!(b.panel.y >= 0.0 && b.panel.bottom() <= 900.0, "{tab:?} {:?}", b.panel);
        }
        let ed = BarEditor { open: true, tab: Tab::Bar, ..Default::default() };
        let b = build(&cfg, &ed, screen(), 1.0);
        assert!(b.panel.x >= 0.0 && b.panel.right() <= 1600.0);
        assert!(b.panel.y >= 0.0 && b.panel.bottom() <= 900.0, "{:?}", b.panel);
        assert!(b.chips.iter().any(|c| c.act == Act::Done));
        assert!(b.chips.iter().any(|c| matches!(c.act, Act::Prop(Prop::BarBg, _))));
    }

    #[test]
    fn hit_maps_to_chip_actions() {
        let cfg = Config::default();
        let ed = BarEditor { open: true, tab: Tab::Bar, ..Default::default() };
        let b = build(&cfg, &ed, screen(), 1.0);
        let done = b.chips.iter().find(|c| c.act == Act::Done).unwrap();
        assert_eq!(hit(&b, done.rect.x + 4.0, done.rect.y + 4.0), Some(Act::Done));
        assert_eq!(hit(&b, 1.0, 1.0), None);
        let thick = b.chips.iter().find(|c| matches!(c.act, Act::Prop(Prop::Thickness, _))).unwrap();
        assert_eq!(hit(&b, thick.rect.x + 2.0, thick.rect.y + 2.0), Some(Act::Prop(Prop::Thickness, -1)));
        assert_eq!(hit(&b, thick.rect.right() - 2.0, thick.rect.y + 2.0), Some(Act::Prop(Prop::Thickness, 1)));
    }

    #[test]
    fn element_editing_round_trip() {
        let mut cfg = Config::default();
        let mut ed = BarEditor { open: true, ..Default::default() };
        apply(&mut cfg, &mut ed, Act::Zone(Align::Center));
        assert!(apply(&mut cfg, &mut ed, Act::Add("separator")));
        assert!(cfg.bars[0].center.widgets.iter().any(|w| w.kind == "separator"));
        assert!(apply(&mut cfg, &mut ed, Act::ToZone(Align::Start)));
        assert!(cfg.bars[0].start.widgets.iter().any(|w| w.kind == "separator"));
        assert!(apply(&mut cfg, &mut ed, Act::Move(-1)));
        assert!(apply(&mut cfg, &mut ed, Act::Remove));
        assert!(!cfg.bars[0].start.widgets.iter().any(|w| w.kind == "separator"));
    }

    fn live(cfg: &Config) -> Vec<Live> {
        cfg.bars
            .iter()
            .enumerate()
            .map(|(bar, spec)| {
                let at = leafy_core::layout::resolve(spec, screen(), |_| 50.0);
                let index = |id: &str, z: Align| spec.zone(z).widgets.iter().position(|w| w.id == id).unwrap();
                let items = at.placements.iter().map(|p| (p.align, index(&p.id, p.align), p.kind.clone(), p.rect)).collect();
                Live { bar, edge: spec.edge, rect: at.rect, items }
            })
            .collect()
    }

    fn drag(cfg: &mut Config, ed: &mut BarEditor, from: (f32, f32), to: (f32, f32)) -> bool {
        let bars = live(cfg);
        ed.drag = grab(&bars, from.0, from.1);
        ed.motion(to.0, to.1, 1.0);
        ed.release(cfg, &bars, screen(), false, 1.0)
    }

    #[test]
    fn elements_drag_along_a_bar_off_it_and_to_another() {
        let mut cfg = Config::default();
        let mut ed = BarEditor { open: true, ..Default::default() };
        let mid = |cfg: &Config, bar: usize, kind: &str| {
            let r = live(cfg)[bar].items.iter().find(|i| i.2 == kind).unwrap().3;
            (r.x + r.w * 0.5, r.y + r.h * 0.5)
        };
        // The clock past the song.
        let (from, song) = (mid(&cfg, 0, "clock"), mid(&cfg, 0, "music"));
        assert!(drag(&mut cfg, &mut ed, from, (song.0 + 24.0, song.1)));
        let order: Vec<_> = cfg.bars[0].center.widgets.iter().map(|w| w.kind.as_str()).collect();
        assert_eq!(order, ["timer", "music", "clock"]);
        // The tray to the start of the bar.
        let from = mid(&cfg, 0, "tray");
        assert!(drag(&mut cfg, &mut ed, from, (6.0, 20.0)));
        assert_eq!(cfg.bars[0].start.widgets[0].kind, "tray");
        // The battery onto the dock, the song into the middle of nowhere.
        let (from, to) = (mid(&cfg, 0, "battery"), mid(&cfg, 1, "dock"));
        assert!(drag(&mut cfg, &mut ed, from, to));
        assert!(cfg.bars[1].widgets().any(|w| w.kind == "battery"));
        let from = mid(&cfg, 0, "music");
        assert!(drag(&mut cfg, &mut ed, from, (800.0, 450.0)));
        assert!(!cfg.bars.iter().flat_map(|b| b.widgets()).any(|w| w.kind == "music"));
        // The bar itself to the left edge, its margins turned with it.
        let bars = live(&cfg);
        ed.drag = Some(Drag { grab: Grab::Bar(1), from: (0.0, 0.0), at: (3.0, 400.0), live: true });
        assert!(ed.release(&mut cfg, &bars, screen(), false, 1.0));
        assert_eq!((cfg.bars[1].edge, cfg.bars[1].margin.left, cfg.bars[1].padding.top), (Edge::Left, 5.0, 14.0));
    }

    #[test]
    fn layouts_replace_the_bars_and_keep_the_pins() {
        let mut cfg = Config::default();
        cfg.ensure_status_bar();
        let mut ed = BarEditor { open: true, ..Default::default() };
        let pin = |cfg: &Config| cfg.bars.iter().flat_map(|b| b.widgets()).find(|w| w.kind == "dock").and_then(|w| w.get("pinned").map(str::to_string));
        for b in &mut cfg.bars {
            for w in b.center.widgets.iter_mut().filter(|w| w.kind == "dock") {
                w.set("pinned", "one,two");
            }
        }
        for (name, _) in LAYOUTS {
            assert!(apply(&mut cfg, &mut ed, Act::Layout(name)), "{name}");
            assert!(cfg.uses_layout(name), "{name}");
            assert_eq!(LAYOUTS.iter().filter(|(n, _)| cfg.uses_layout(n)).count(), 1, "{name} looks like another");
            assert!(cfg.bars.iter().any(|b| b.role == Role::Status), "{name}: the tablet's bar stays");
            if *name != "caelestia" {
                assert_eq!(pin(&cfg).as_deref(), Some("one,two"), "{name}");
            }
        }
    }

    /// What the ready layouts do can all be done by hand.
    #[test]
    fn every_ready_layout_can_be_built_from_leafys_by_hand() {
        let same = |a: &BarSpec, b: &BarSpec| {
            let kinds = |z: &Zone| z.widgets.iter().map(|w| w.kind.clone()).collect::<Vec<_>>();
            let near = |a: Edges, b: Edges| [a.top - b.top, a.left - b.left, a.right - b.right, a.bottom - b.bottom].iter().all(|d| d.abs() < 0.6);
            assert_eq!((a.role, a.edge, a.length, a.align, a.floating, a.bar_bg, a.item_bg, a.radius), (b.role, b.edge, b.length, b.align, b.floating, b.bar_bg, b.item_bg, b.radius));
            assert!((a.thickness - b.thickness).abs() < 0.6 && (a.gap - b.gap).abs() < 0.6, "{} {}", a.thickness, a.gap);
            assert!(near(a.margin, b.margin) && near(a.padding, b.padding), "{:?} {:?} / {:?} {:?}", a.margin, a.padding, b.margin, b.padding);
            assert_eq!((kinds(&a.start), kinds(&a.center), kinds(&a.end)), (kinds(&b.start), kinds(&b.center), kinds(&b.end)));
            assert_eq!((a.autohide, a.autohide_overlap, a.reserve_space), (b.autohide, b.autohide_overlap, b.reserve_space));
        };
        for (name, _) in LAYOUTS {
            let mut want = Config::default();
            want.apply_preset(name);
            let mut cfg = Config::default();
            let mut ed = BarEditor { open: true, ..Default::default() };
            while cfg.bars.len() > want.bars.len() {
                ed.bar = cfg.bars.len() - 1;
                apply(&mut cfg, &mut ed, Act::DelBar);
            }
            for (i, goal) in want.bars.iter().enumerate() {
                ed.bar = i;
                let until = |ed: &mut BarEditor, cfg: &mut Config, p: Prop, d: i32, done: &dyn Fn(&BarSpec) -> bool| {
                    for _ in 0..250 {
                        if done(&cfg.bars[i]) {
                            return;
                        }
                        apply(cfg, ed, Act::Prop(p, d));
                    }
                    panic!("{name}: {p:?} cannot get there");
                };
                until(&mut ed, &mut cfg, Prop::Edge, 1, &|b| b.edge == goal.edge);
                until(&mut ed, &mut cfg, Prop::Role, 1, &|b| b.role == goal.role);
                until(&mut ed, &mut cfg, Prop::Length, 1, &|b| b.length == goal.length);
                until(&mut ed, &mut cfg, Prop::Align, 1, &|b| b.align == goal.align);
                until(&mut ed, &mut cfg, Prop::Hiding, 1, &|b| hiding(b).0 == hiding(goal).0);
                until(&mut ed, &mut cfg, Prop::Floating, 1, &|b| b.floating == goal.floating);
                until(&mut ed, &mut cfg, Prop::BarBg, 1, &|b| b.bar_bg == goal.bar_bg);
                until(&mut ed, &mut cfg, Prop::ItemBg, 1, &|b| b.item_bg == goal.item_bg);
                until(&mut ed, &mut cfg, Prop::Radius, -1, &|b| b.radius == goal.radius);
                let way = |now: f32, to: f32| if now < to { 1 } else { -1 };
                let d = way(cfg.bars[i].thickness, goal.thickness);
                until(&mut ed, &mut cfg, Prop::Thickness, d, &|b| (b.thickness - goal.thickness).abs() < 0.6);
                let d = way(cfg.bars[i].gap, goal.gap);
                until(&mut ed, &mut cfg, Prop::Gap, d, &|b| (b.gap - goal.gap).abs() < 0.6);
                let v = goal.edge.is_vertical();
                let (across, along) = (move |e: Edges| if v { e.left } else { e.top }, move |e: Edges| if v { e.top } else { e.left });
                for (p, of) in [(Prop::EdgeGap, 0), (Prop::EndGap, 1), (Prop::Padding, 2), (Prop::EndPadding, 3)] {
                    let get = move |b: &BarSpec| match of {
                        0 => across(b.margin),
                        1 => along(b.margin),
                        2 => across(b.padding),
                        _ => along(b.padding),
                    };
                    let d = way(get(&cfg.bars[i]), get(goal));
                    until(&mut ed, &mut cfg, p, d, &|b| (get(b) - get(goal)).abs() < 0.6);
                }
                for zone in [Align::Start, Align::Center, Align::End] {
                    while !cfg.bars[i].zone(zone).widgets.is_empty() {
                        ed.sel = Some((zone, 0));
                        apply(&mut cfg, &mut ed, Act::Remove);
                    }
                    apply(&mut cfg, &mut ed, Act::Zone(zone));
                    for w in &goal.zone(zone).widgets {
                        let kind = KINDS.iter().find(|k| k.0 == w.kind).unwrap_or_else(|| panic!("{} is not offered", w.kind)).0;
                        apply(&mut cfg, &mut ed, Act::Add(kind));
                        let clock = kind == "clock" && w.get("format").is_some();
                        for _ in 0..40 {
                            let i = cfg.bars[i].zone(zone).widgets.last().unwrap().get("format") == w.get("format");
                            if !clock || i {
                                break;
                            }
                            apply(&mut cfg, &mut ed, Act::Opt("format", 1));
                        }
                    }
                }
                same(&cfg.bars[i], goal);
            }
            // The window buttons are on the "Desktop" tab.
            for (kind, done) in [(RowKind::DecorSide, 0), (RowKind::DecorStyle, 1)] {
                for _ in 0..12 {
                    if if done == 0 { cfg.decor.side == want.decor.side } else { cfg.decor.style == want.decor.style } {
                        break;
                    }
                    apply(&mut cfg, &mut ed, Act::Set(kind, 1));
                }
            }
            assert_eq!((&cfg.decor.side, &cfg.decor.style), (&want.decor.side, &want.decor.style));
            assert!(cfg.uses_layout(name), "{name}");
        }
    }

    #[test]
    fn changes_are_undone_and_a_look_is_kept() {
        let dir = std::env::temp_dir().join(format!("leafy-own-{}", std::process::id()));
        let mut cfg = Config::default();
        let mut ed = BarEditor { open: true, ..Default::default() };
        ed.begin(dir.clone());
        let first = cfg.desk_look();
        apply(&mut cfg, &mut ed, Act::Layout("windows11"));
        apply(&mut cfg, &mut ed, Act::Prop(Prop::Thickness, 3));
        apply(&mut cfg, &mut ed, Act::Set(RowKind::StartTiles, 1));
        let mine = cfg.desk_look();
        apply(&mut cfg, &mut ed, Act::Keep);
        assert_eq!(ed.own.len(), 1);
        for _ in 0..3 {
            assert!(apply(&mut cfg, &mut ed, Act::Undo));
        }
        assert!(!apply(&mut cfg, &mut ed, Act::Undo) && cfg.desk_look() == first);
        apply(&mut cfg, &mut ed, Act::Own(1));
        assert_eq!(cfg.bars[0].thickness, 58.0);
        assert!(cfg.uses_layout("windows11") && cfg.decor.side == "right");
        assert!(cfg.desk_look() == mine, "all of it is back");
        apply(&mut cfg, &mut ed, Act::DropOwn(1));
        assert!(ed.own.is_empty() && Config::own_layouts(&dir).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn bar_properties_and_bars() {
        let mut cfg = Config::default();
        let mut ed = BarEditor { open: true, ..Default::default() };
        let n = cfg.bars.len();
        apply(&mut cfg, &mut ed, Act::Prop(Prop::BarBg, 1));
        assert!(cfg.bars[0].bar_bg);
        apply(&mut cfg, &mut ed, Act::Prop(Prop::ItemBg, 1));
        assert!(!cfg.bars[0].item_bg);
        apply(&mut cfg, &mut ed, Act::Prop(Prop::Length, 1));
        assert_eq!(cfg.bars[0].length, Length::Fit);
        apply(&mut cfg, &mut ed, Act::AddBar);
        assert_eq!(cfg.bars.len(), n + 1);
        assert_eq!(ed.bar, n);
        apply(&mut cfg, &mut ed, Act::DelBar);
        assert_eq!(cfg.bars.len(), n);
    }

    #[test]
    fn bar_flags_survive_config_round_trip() {
        let mut cfg = Config::default();
        cfg.bars[0].bar_bg = true;
        cfg.bars[0].item_bg = false;
        cfg.bars[0].accent_border = true;
        cfg.bars[0].border_px = 3.0;
        let path = std::env::temp_dir().join(format!("leafy-bared-{}.conf", std::process::id()));
        cfg.save(&path).unwrap();
        let loaded = Config::load(&path).unwrap_or_default();
        let _ = std::fs::remove_file(&path);
        assert!(loaded.bars[0].bar_bg);
        assert!(!loaded.bars[0].item_bg);
        assert!(loaded.bars[0].accent_border);
        assert_eq!(loaded.bars[0].border_px, 3.0);
    }
}
