//! Bar editor — the LeafyUI answer to KDE Plasma's "Edit Mode".
//!
//! One panel that edits every bar live: add / remove bars, move them to any
//! edge, make them full-length or only as long as needed, change thickness,
//! gap and radius, switch the bar background, the element backgrounds and the
//! accent border (with its width) on or off, and manage the elements of each
//! zone: add (including separators and spacers), remove, reorder, pin to the
//! left / centre / right zone, stretch or fix their size, hide them.
//!
//! The UI is immediate-mode: `build` produces the chip list that both `paint`
//! and `hit` use, so what is drawn is exactly what can be clicked.

use leafy_core::config::Config;
use leafy_core::layout::{Align, BarSpec, Edge, Edges, Length, Rect, Role, Size, WidgetSpec, Zone};
use leafy_core::theme::Theme;
use leafy_core::Color;
use leafy_render::{Scene, TextEngine, TextQuad};

/// Elements that can be added to a zone.
pub const KINDS: &[(&str, &str)] = &[
    ("launcher", "Start"),
    ("workspaces", "Workspaces"),
    ("clock", "Clock"),
    ("date", "Date"),
    ("music", "Music title"),
    ("visualizer", "Visualizer"),
    ("volume", "Volume"),
    ("network", "Network"),
    ("battery", "Battery"),
    ("tray", "Tray"),
    ("notifications", "Notifications"),
    ("power", "Power"),
    ("separator", "Separator"),
    ("spacer", "Spacer"),
    ("dock", "Dock"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Prop {
    Edge,
    Thickness,
    Length,
    Gap,
    Radius,
    BorderPx,
    Floating,
    Autohide,
    BarBg,
    ItemBg,
    AccentBorder,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Act {
    SelBar(usize),
    AddBar,
    DelBar,
    Prop(Prop, i32),
    SelWidget(Align, usize),
    Move(i32),
    ToZone(Align),
    Remove,
    Size,
    Visible,
    Palette(Align),
    ClosePalette,
    Add(Align, &'static str),
    Done,
    Chrome,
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
    pub bar: usize,
    pub sel: Option<(Align, usize)>,
    pub palette: Option<Align>,
}

fn zone_name(a: Align) -> &'static str {
    match a {
        Align::Start => "Left",
        Align::Center => "Center",
        Align::End => "Right",
    }
}

fn size_label(s: Size) -> String {
    match s {
        Size::Intrinsic => "Size: auto".into(),
        Size::Weight(_) => "Size: stretch".into(),
        Size::Fixed(v) => format!("Size: {} px", v.round() as i32),
    }
}

fn length_label(l: Length) -> String {
    match l {
        Length::Full => "Length: full".into(),
        Length::Fit => "Length: fit".into(),
        Length::Fixed(v) => format!("Length: {} px", v.round() as i32),
    }
}

fn kind_label(kind: &str) -> &str {
    KINDS.iter().find(|(k, _)| *k == kind).map_or(kind, |(_, l)| l)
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
    let w = (800.0 * s).min(screen.w * 0.95);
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

    headers.push(Header { pos: (x0, y + 22.0 * s), text: "Edit bars".into(), big: true });
    let done = chip_w("Done", s, 24.0);
    chips.push(Chip { rect: Rect::new(w - pad - done, y, done, 40.0 * s), act: Act::Done, label: "Done".into(), style: Style::Primary, stepper: false });
    y += 52.0 * s;

    // --- bar selector ---
    let mut f = Flow::new(x0, y, inner, ch, gap);
    for (i, b) in config.bars.iter().enumerate() {
        let label = format!("{} · {}", b.id, b.edge.name());
        let r = f.place(chip_w(&label, s, 0.0));
        chips.push(Chip { rect: r, act: Act::SelBar(i), label, style: if i == ed.bar { Style::On } else { Style::Plain }, stepper: false });
    }
    let r = f.place(chip_w("+ Bar", s, 0.0));
    chips.push(Chip { rect: r, act: Act::AddBar, label: "+ Bar".into(), style: Style::Plain, stepper: false });
    if config.bars.len() > 1 {
        let r = f.place(chip_w("Delete bar", s, 0.0));
        chips.push(Chip { rect: r, act: Act::DelBar, label: "Delete bar".into(), style: Style::Danger, stepper: false });
    }
    y = f.newline() + 10.0 * s;

    let Some(bar) = config.bars.get(ed.bar) else {
        let h = y + pad;
        return finish(screen, config, w, h, chips, headers, cards, s);
    };

    // --- properties ---
    headers.push(Header { pos: (x0, y + 4.0 * s), text: "Bar".into(), big: false });
    y += 14.0 * s;
    let mut f = Flow::new(x0, y, inner, ch, gap);
    let radius_label = bar.radius.map_or("Radius: auto".to_string(), |r| format!("Radius: {}", r.round() as i32));
    let props: [(Prop, String, Style, bool); 11] = [
        (Prop::Edge, format!("Edge: {}", bar.edge.name()), Style::Plain, false),
        (Prop::Thickness, format!("Thickness: {}", bar.thickness.round() as i32), Style::Plain, true),
        (Prop::Length, length_label(bar.length), Style::Plain, false),
        (Prop::Gap, format!("Gap: {}", bar.gap.round() as i32), Style::Plain, true),
        (Prop::Radius, radius_label, Style::Plain, true),
        (Prop::Floating, "Floating".into(), if bar.floating { Style::On } else { Style::Plain }, false),
        (Prop::Autohide, "Autohide".into(), if bar.autohide { Style::On } else { Style::Plain }, false),
        (Prop::BarBg, "Bar background".into(), if bar.bar_bg { Style::On } else { Style::Plain }, false),
        (Prop::ItemBg, "Element background".into(), if bar.item_bg { Style::On } else { Style::Plain }, false),
        (Prop::AccentBorder, "Accent border".into(), if bar.accent_border { Style::On } else { Style::Plain }, false),
        (Prop::BorderPx, format!("Border: {:.1} px", bar.border_px), Style::Plain, true),
    ];
    for (p, label, style, stepper) in props {
        let extra = if stepper { 44.0 } else { 0.0 };
        let r = f.place(chip_w(&label, s, extra));
        chips.push(Chip { rect: r, act: Act::Prop(p, 0), label, style, stepper });
    }
    y = f.newline() + 12.0 * s;

    // --- elements ---
    if let Some(zone) = ed.palette {
        headers.push(Header { pos: (x0, y + 4.0 * s), text: format!("Add to {}", zone_name(zone).to_lowercase()), big: false });
        y += 14.0 * s;
        let mut f = Flow::new(x0, y, inner, ch, gap);
        for (kind, label) in KINDS {
            let r = f.place(chip_w(label, s, 0.0));
            chips.push(Chip { rect: r, act: Act::Add(zone, kind), label: (*label).into(), style: Style::Plain, stepper: false });
        }
        let r = f.place(chip_w("Cancel", s, 10.0));
        chips.push(Chip { rect: r, act: Act::ClosePalette, label: "Cancel".into(), style: Style::Danger, stepper: false });
        y = f.newline() + pad;
    } else {
        let col_gap = 12.0 * s;
        let col_w = (inner - col_gap * 2.0) / 3.0;
        let mut tallest = 0.0f32;
        let card_top = y - 6.0 * s;
        for (ci, zone) in [Align::Start, Align::Center, Align::End].into_iter().enumerate() {
            let cx = x0 + ci as f32 * (col_w + col_gap);
            headers.push(Header { pos: (cx + 4.0 * s, y + 20.0 * s), text: zone_name(zone).into(), big: false });
            let add_w = chip_w("+ Add", s, 0.0).min(col_w * 0.5);
            chips.push(Chip { rect: Rect::new(cx + col_w - add_w, y, add_w, 30.0 * s), act: Act::Palette(zone), label: "+ Add".into(), style: Style::Plain, stepper: false });
            let mut cy = y + 38.0 * s;
            for (i, wgt) in bar.zone(zone).widgets.iter().enumerate() {
                let sel = ed.sel == Some((zone, i));
                let mut label = kind_label(&wgt.kind).to_string();
                if !wgt.visible {
                    label.push_str(" (hidden)");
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
                    (Act::Move(-1), "◀ Earlier".into(), Style::Plain),
                    (Act::Move(1), "Later ▶".into(), Style::Plain),
                    (Act::ToZone(Align::Start), "Pin left".into(), if zone == Align::Start { Style::On } else { Style::Plain }),
                    (Act::ToZone(Align::Center), "Pin center".into(), if zone == Align::Center { Style::On } else { Style::Plain }),
                    (Act::ToZone(Align::End), "Pin right".into(), if zone == Align::End { Style::On } else { Style::Plain }),
                    (Act::Size, size_label(wgt.size), Style::Plain),
                    (Act::Visible, if wgt.visible { "Hide".into() } else { "Show".into() }, Style::Plain),
                    (Act::Remove, "Remove".into(), Style::Danger),
                ];
                for (act, label, style) in acts {
                    let r = f.place(chip_w(&label, s, 0.0));
                    chips.push(Chip { rect: r, act, label, style, stepper: false });
                }
                y = f.newline();
            }
        }
        y += pad;
    }
    finish(screen, config, w, y, chips, headers, cards, s)
}

fn finish(screen: Rect, config: &Config, w: f32, h: f32, mut chips: Vec<Chip>, mut headers: Vec<Header>, mut cards: Vec<Rect>, s: f32) -> Built {
    // Stay clear of the bar being edited: dock the panel on the opposite
    // half of the screen so the change is visible live.
    let top_bar = config.bars.iter().any(|b| b.edge == Edge::Top);
    let px = screen.x + (screen.w - w) * 0.5;
    let py = if top_bar {
        (screen.bottom() - h - 24.0 * s).max(screen.y + 60.0 * s)
    } else {
        screen.y + 24.0 * s
    };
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
    for c in &built.chips {
        if c.rect.contains(x, y) {
            if let Act::Prop(p, _) = c.act {
                let back = x < c.rect.x + c.rect.w * 0.5;
                let delta = if back { -1 } else { 1 };
                return Some(Act::Prop(p, delta));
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

/// Apply one action. Returns true when the config changed.
pub fn apply(config: &mut Config, ed: &mut BarEditor, act: Act) -> bool {
    ed.bar = ed.bar.min(config.bars.len().saturating_sub(1));
    match act {
        Act::Chrome => false,
        Act::Done => {
            ed.open = false;
            false
        }
        Act::SelBar(i) => {
            if i < config.bars.len() {
                ed.bar = i;
                ed.sel = None;
                ed.palette = None;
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
        Act::Prop(p, d) => {
            let Some(bar) = config.bars.get_mut(ed.bar) else { return false };
            match p {
                Prop::Edge => bar.edge = cycle(&[Edge::Top, Edge::Right, Edge::Bottom, Edge::Left], bar.edge, d),
                Prop::Thickness => bar.thickness = (bar.thickness + d as f32 * 2.0).clamp(24.0, 120.0),
                Prop::Length => {
                    let order = [Length::Full, Length::Fit, Length::Fixed(640.0)];
                    let cur = match bar.length {
                        Length::Fixed(_) => Length::Fixed(640.0),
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
                Prop::Autohide => bar.autohide = !bar.autohide,
                Prop::BarBg => bar.bar_bg = !bar.bar_bg,
                Prop::ItemBg => bar.item_bg = !bar.item_bg,
                Prop::AccentBorder => bar.accent_border = !bar.accent_border,
            }
            true
        }
        Act::SelWidget(z, i) => {
            ed.sel = if ed.sel == Some((z, i)) { None } else { Some((z, i)) };
            false
        }
        Act::Palette(z) => {
            ed.palette = Some(z);
            ed.sel = None;
            false
        }
        Act::ClosePalette => {
            ed.palette = None;
            false
        }
        Act::Add(zone, kind) => {
            let Some(bar) = config.bars.get_mut(ed.bar) else { return false };
            let mut w = WidgetSpec::new(kind);
            w.id = unique_id(bar, kind);
            if kind == "spacer" {
                w.size = Size::Weight(1.0);
            }
            let zn = bar.zone_mut(zone);
            zn.align = Some(zone);
            zn.widgets.push(w);
            ed.sel = Some((zone, bar.zone(zone).widgets.len() - 1));
            ed.palette = None;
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
    let corner = 30.0 * s;
    scene.push_shadow_off(b.panel, 10.0 * s, corner, Color::BLACK.with_alpha(0.32), 28.0 * s);
    scene.push_glass(b.panel, corner, theme.panel_glass(r.container, 0.96));

    for c in &b.cards {
        scene.push_solid(*c, 22.0 * s, r.container_low.with_alpha(0.5));
    }
    quads.clear();
    for h in &b.headers {
        let (px, font, col) = if h.big { (22.0 * s, 1, r.on_surface) } else { (12.0 * s, 1, r.on_surface_variant) };
        text.layout(&h.text, font, px, h.pos.0, h.pos.1, col, quads);
    }
    scene.push_text(quads, Some(b.panel));

    for c in &b.chips {
        let (bg, fg) = match c.style {
            Style::Plain => (r.container_low.with_alpha(0.75), r.on_surface),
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
        scene.push_solid(c.rect, rad, bg);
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
        let ed = BarEditor { open: true, ..Default::default() };
        let b = build(&cfg, &ed, screen(), 1.0);
        assert!(b.panel.x >= 0.0 && b.panel.right() <= 1600.0);
        assert!(b.panel.y >= 0.0 && b.panel.bottom() <= 900.0, "{:?}", b.panel);
        assert!(b.chips.iter().any(|c| c.act == Act::Done));
        assert!(b.chips.iter().any(|c| matches!(c.act, Act::Prop(Prop::BarBg, _))));
    }

    #[test]
    fn hit_maps_to_chip_actions() {
        let cfg = Config::default();
        let ed = BarEditor { open: true, ..Default::default() };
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
        assert!(apply(&mut cfg, &mut ed, Act::Add(Align::Center, "separator")));
        assert!(cfg.bars[0].center.widgets.iter().any(|w| w.kind == "separator"));
        assert!(apply(&mut cfg, &mut ed, Act::ToZone(Align::Start)));
        assert!(cfg.bars[0].start.widgets.iter().any(|w| w.kind == "separator"));
        assert!(apply(&mut cfg, &mut ed, Act::Move(-1)));
        assert!(apply(&mut cfg, &mut ed, Act::Remove));
        assert!(!cfg.bars[0].start.widgets.iter().any(|w| w.kind == "separator"));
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
