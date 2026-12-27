//! A list that drops down from a settings row with several values and grows
//! out of the value it changes. A long list (time zones, colour themes) has
//! a search field.

use crate::app::{sym, Cx, Ev, Ui, BTN_LEFT};
use crate::ui;
use leafy_core::i18n::t;
use leafy_core::layout::Rect;
use leafy_core::Color;
use leafy_shell::settings::Choice;
use std::time::Instant;

pub struct Picker {
    /// The row it belongs to.
    from: Rect,
    items: Vec<Choice>,
    /// What each item is found by, lower case.
    keys: Vec<String>,
    query: String,
    /// Items that match, by index.
    shown: Vec<usize>,
    /// Keyboard row in `shown`.
    at: usize,
    scroll: f32,
    /// A held press: where, the scroll then, whether it moved.
    drag: Option<(f32, f32, bool)>,
    opened: Instant,
    /// Bring the keyboard row into view on the next paint.
    follow: bool,
}

pub enum Picked {
    /// Still open.
    No,
    Close,
    Choice(Choice),
}

const ROW: f32 = 48.0;
/// Between the rows; they are one group, as in the settings themselves.
const GAP: f32 = 2.0;
const PAD: f32 = 0.0;
const OPEN: f32 = 0.42;
/// Lists longer than this can be searched.
const SEARCH_FROM: usize = 12;

struct Layout {
    card: Rect,
    field: Option<Rect>,
    list: Rect,
}

impl Picker {
    pub fn new(from: Rect, items: Vec<Choice>) -> Picker {
        let at = items.iter().position(|c| c.on).unwrap_or(0);
        Picker {
            from,
            keys: items.iter().map(|c| format!("{} {}", c.label, c.find).to_lowercase()).collect(),
            shown: (0..items.len()).collect(),
            items,
            query: String::new(),
            at,
            scroll: 0.0,
            drag: None,
            opened: Instant::now(),
            follow: true,
        }
    }

    pub fn animating(&self) -> bool {
        self.opened.elapsed().as_secs_f32() < OPEN
    }

    fn layout(&self, area: Rect, s: f32) -> Layout {
        let search = self.items.len() > SEARCH_FROM;
        let from = self.from;
        // As wide as its words need; the longest line, about 8.2 px a letter.
        let longest = self.items.iter().map(|c| c.label.chars().count()).max().unwrap_or(0) as f32 * 8.2;
        let dots = self.items.iter().map(|c| c.dots.len()).max().unwrap_or(0) as f32 * 14.0;
        let w = ((longest + dots + 86.0) * s).clamp(220.0 * s, 400.0 * s).min(from.w.max(260.0 * s)).min(area.w - 24.0 * s);
        let top = if search { PAD + 44.0 + 6.0 } else { PAD } * s;
        let whole = top + self.items.len() as f32 * ROW * s - GAP * s + PAD * s;
        let edge = 12.0 * s;
        // Under the row, over it, or across it: where the most of it shows.
        let (under, over) = (area.bottom() - edge - from.bottom() - 6.0 * s, from.y - 6.0 * s - area.y - edge);
        let most = 9.5 * ROW * s + top;
        let want = whole.min(most);
        let (y, h) = if want <= under {
            (from.bottom() + 6.0 * s, want)
        } else if want <= over {
            (from.y - 6.0 * s - want, want)
        } else {
            let h = want.min(area.h - edge * 2.0);
            ((from.y + from.h * 0.5 - h * 0.5).clamp(area.y + edge, area.bottom() - edge - h), h)
        };
        let card = Rect::new((from.right() - 10.0 * s - w).max(area.x + edge), y, w, h);
        let field = search.then(|| Rect::new(card.x + PAD * s, card.y + PAD * s, w - PAD * 2.0 * s, 44.0 * s));
        Layout { card, field, list: Rect::new(card.x + PAD * s, card.y + top, w - PAD * 2.0 * s, h - top - PAD * s) }
    }

    fn max(&self, l: &Layout, s: f32) -> f32 {
        (self.shown.len() as f32 * ROW * s - GAP * s - l.list.h).max(0.0)
    }

    fn search(&mut self) {
        let q = self.query.to_lowercase();
        self.shown = (0..self.items.len()).filter(|i| q.split_whitespace().all(|w| self.keys[*i].contains(w))).collect();
        self.at = 0;
        self.scroll = 0.0;
        self.follow = true;
    }

    pub fn paint(&mut self, ui: &mut Ui, area: Rect) {
        let s = ui.scale;
        let l = self.layout(area, s);
        if std::mem::take(&mut self.follow) {
            let y = self.at as f32 * ROW * s;
            if y < self.scroll || y + ROW * s > self.scroll + l.list.h {
                self.scroll = y - (l.list.h - ROW * s) * 0.5;
            }
        }
        self.scroll = self.scroll.clamp(0.0, self.max(&l, s));
        let age = self.opened.elapsed().as_secs_f32();
        // The M3 Expressive spring the panels open with.
        let e = if age >= OPEN { 1.0 } else { leafy_core::spring::Spring::token(leafy_core::spring::tokens::SPATIAL_FAST).eval(0.0, 0.0, 1.0, age).0 };
        let r = ui.theme.roles.clone();
        let start = ui.scene.cmds.len();
        let round = ui.theme.r(24.0) * s;
        // No card: every row is a shape of its own.
        if !self.shown.is_empty() {
            let tall = (self.shown.len() as f32 * ROW - GAP) * s;
            ui::menu_shadow(ui, Rect::new(l.list.x, l.list.y, l.list.w, l.list.h.min(tall)), round);
        }
        if let Some(f) = l.field {
            ui::menu_shadow(ui, f, f.h * 0.5);
            ui::pane(ui.scene, ui.theme, f, leafy_render::Corners::uniform(f.h * 0.5), r.container_high);
            let inside = ui::field(ui, "pick:search", f, leafy_shell::iconfont::glyph::MAGNIFYING_GLASS, !self.query.is_empty());
            let mid = f.y + f.h * 0.5;
            if self.query.is_empty() {
                ui::label(ui, t("Search"), ui::REGULAR, 15.0, inside.x, mid, r.on_surface_variant, f);
            } else {
                let end = ui::label(ui, &self.query, ui::REGULAR, 15.0, inside.x, mid, r.on_surface, f);
                ui.scene.push_solid(Rect::new(end + 1.0 * s, mid - 9.0 * s, 2.0 * s, 18.0 * s), 1.0 * s, r.primary);
            }
        }
        let rows = ui.scene.cmds.len();
        let (big, small) = (round, ui.theme.r(6.0) * s);
        let count = self.shown.len();
        for (n, i) in self.shown.iter().enumerate() {
            let body = Rect::new(l.list.x, l.list.y + n as f32 * ROW * s - self.scroll, l.list.w, (ROW - GAP) * s);
            if body.bottom() < l.list.y || body.y > l.list.bottom() {
                continue;
            }
            let row_start = ui.scene.cmds.len();
            let c = &self.items[*i];
            let hov = n == self.at || (ui.hovered(body) && ui.hovered(l.list));
            // One group: round at its ends; the chosen one is a shape of its own.
            let corners = if c.on {
                leafy_render::Corners::uniform(body.h * 0.3)
            } else {
                let (a, b) = (if n == 0 { big } else { small }, if n + 1 == count { big } else { small });
                leafy_render::Corners { tl: a, tr: a, bl: b, br: b }
            };
            let bg = if c.on { r.primary } else if hov { r.container_highest } else { r.container_high };
            ui::pane(ui.scene, ui.theme, body, corners, bg);
            let fg = if c.on { r.on_primary } else { r.on_surface };
            let mid = body.y + body.h * 0.5;
            let mut right = body.right() - 14.0 * s;
            if c.on {
                let d = 18.0 * s;
                ui::icon(ui, Rect::new(right - d, body.y, d, body.h), leafy_shell::iconfont::glyph::CHECK, 16.0, fg);
                right -= d + 8.0 * s;
            }
            // A colour theme: its colours, overlapping like coins.
            for dot in c.dots.iter().rev() {
                let d = 20.0 * s;
                let ring = Rect::new(right - d, mid - d * 0.5, d, d);
                ui.scene.push_solid(ring, d * 0.5, bg);
                ui.scene.push_solid(Rect::new(ring.x + 2.0 * s, ring.y + 2.0 * s, d - 4.0 * s, d - 4.0 * s), d * 0.5, *dot);
                right -= 14.0 * s;
            }
            let x = body.x + 16.0 * s;
            let label = ui::fit(ui, &c.label, if c.on { ui::BOLD } else { ui::REGULAR }, 15.0, right - x - 8.0 * s);
            ui::label(ui, &label, if c.on { ui::BOLD } else { ui::REGULAR }, 15.0, x, mid, fg, l.list);
            // The rows follow the card one after another.
            let late = ((age - 0.03 - 0.018 * (n as f32 - self.scroll / (ROW * s)).clamp(0.0, 9.0)) / 0.18).clamp(0.0, 1.0);
            if late < 1.0 {
                ui.scene.fade_from(row_start, late);
                ui.scene.transform_from(row_start, (body.x, body.y), 1.0, 0.0, (late - 1.0) * 10.0 * s);
            }
        }
        ui.scene.clip_from(rows, l.list);
        if self.shown.is_empty() {
            let line = Rect::new(l.list.x, l.list.y, l.list.w, 80.0 * s);
            ui::pane(ui.scene, ui.theme, line, leafy_render::Corners::uniform(round), r.container_high);
            ui::label_centered(ui, t("Nothing found"), ui::REGULAR, 14.0, line, r.on_surface_variant);
        }
        let max = self.max(&l, s);
        if max > 0.0 {
            let h = (l.list.h * l.list.h / (l.list.h + max)).max(28.0 * s);
            let y = l.list.y + (l.list.h - h) * self.scroll / max;
            ui.scene.push_solid(Rect::new(l.card.right() + 4.0 * s, y, 3.0 * s, h), 1.5 * s, r.on_surface_variant.with_alpha(0.45));
        }
        if age < OPEN {
            // It grows out of the value on the right of its row.
            let at = (self.from.right() - 40.0 * s, (self.from.y + self.from.h * 0.5).clamp(l.card.y, l.card.bottom()));
            ui.scene.transform_from(start, at, 0.72 + 0.28 * e, 0.0, 0.0);
            ui.scene.fade_from(start, (age / 0.12).min(1.0));
        }
    }

    pub fn event(&mut self, cx: &mut Cx, area: Rect, ev: &Ev) -> Picked {
        let s = cx.scale;
        let l = self.layout(area, s);
        cx.redraw();
        match ev {
            Ev::Down { x, y, button } if *button == BTN_LEFT => {
                if !l.card.contains(*x, *y) {
                    return Picked::Close;
                }
                if l.list.contains(*x, *y) {
                    self.drag = Some((*y, self.scroll, false));
                }
            }
            Ev::Move(_, y) => {
                let max = self.max(&l, s);
                if let Some((y0, from, moved)) = self.drag.as_mut() {
                    *moved |= (*y - *y0).abs() > 8.0 * s;
                    if *moved {
                        self.scroll = (*from - (*y - *y0)).clamp(0.0, max);
                    }
                }
            }
            Ev::Up { y, .. } => {
                if let Some((_, _, false)) = self.drag.take() {
                    let n = ((y - l.list.y + self.scroll) / (ROW * s)) as usize;
                    if let Some(i) = self.shown.get(n) {
                        return Picked::Choice(self.items[*i].clone());
                    }
                }
            }
            Ev::Scroll { dy, .. } => self.scroll = (self.scroll + dy * 48.0 * s).clamp(0.0, self.max(&l, s)),
            Ev::Key(k) => {
                let last = self.shown.len().saturating_sub(1);
                match k.sym {
                    sym::ESCAPE => return Picked::Close,
                    sym::RETURN | sym::KP_ENTER => {
                        return self.shown.get(self.at).map_or(Picked::No, |i| Picked::Choice(self.items[*i].clone()));
                    }
                    sym::UP => self.at = self.at.saturating_sub(1),
                    sym::DOWN => self.at = (self.at + 1).min(last),
                    sym::PAGE_UP => self.at = self.at.saturating_sub(8),
                    sym::PAGE_DOWN => self.at = (self.at + 8).min(last),
                    sym::BACKSPACE if l.field.is_some() => {
                        self.query.pop();
                        self.search();
                    }
                    _ if l.field.is_some() && !k.text.is_empty() && self.query.len() < 60 => {
                        self.query.extend(k.text.chars().filter(|c| !c.is_control()));
                        self.search();
                    }
                    _ => return Picked::No,
                }
                self.follow = true;
            }
            _ => {}
        }
        Picked::No
    }
}

/// A question answered by typing: a password, an address, a path.
pub struct Ask {
    title: String,
    hint: &'static str,
    secret: bool,
    text: String,
    opened: Instant,
}

pub enum Asked {
    No,
    Close,
    Text(String),
}

impl Ask {
    pub fn new(title: String, hint: &'static str, secret: bool) -> Ask {
        Ask { title, hint, secret, text: String::new(), opened: Instant::now() }
    }

    /// With something in the field already.
    pub fn with(mut self, text: &str) -> Ask {
        self.text = text.to_string();
        self
    }

    pub fn animating(&self) -> bool {
        self.opened.elapsed().as_secs_f32() < 0.26
    }

    /// Card, field, cancel, OK.
    fn layout(&self, area: Rect, s: f32) -> [Rect; 4] {
        let w = (440.0 * s).min(area.w - 32.0 * s);
        let h = 184.0 * s;
        let card = Rect::new(area.x + (area.w - w) * 0.5, area.y + (area.h - h) * 0.42, w, h);
        let ok = Rect::new(card.right() - 116.0 * s, card.bottom() - 58.0 * s, 100.0 * s, 42.0 * s);
        [card, Rect::new(card.x + 16.0 * s, card.y + 62.0 * s, w - 32.0 * s, 46.0 * s), Rect { x: ok.x - 112.0 * s, w: 104.0 * s, ..ok }, ok]
    }

    pub fn paint(&mut self, ui: &mut Ui, area: Rect) {
        let s = ui.scale;
        let [card, field, no, ok] = self.layout(area, s);
        let e = 1.0 - (1.0 - (self.opened.elapsed().as_secs_f32() / 0.24).min(1.0)).powi(3);
        let r = ui.theme.roles.clone();
        ui.scene.push_solid(area, 0.0, Color::BLACK.with_alpha(0.4 * e));
        let start = ui.scene.cmds.len();
        ui::pane(ui.scene, ui.theme, card, leafy_render::Corners::uniform(ui.theme.r(28.0) * s), r.container_high);
        let title = ui::fit(ui, &self.title, ui::BOLD, 18.0, card.w - 48.0 * s);
        ui::label(ui, &title, ui::BOLD, 18.0, card.x + 24.0 * s, card.y + 32.0 * s, r.on_surface, card);
        let inside = ui::field(ui, "ask:field", field, '\0', true);
        let mid = field.y + field.h * 0.5;
        if self.text.is_empty() {
            let hint = ui::fit(ui, t(self.hint), ui::REGULAR, 15.0, inside.w);
            ui::label(ui, &hint, ui::REGULAR, 15.0, inside.x, mid, r.on_surface_variant, field);
        } else {
            let shown = if self.secret { "•".repeat(self.text.chars().count()) } else { self.text.clone() };
            // The end stays in view.
            let w = ui.text.measure(&shown, ui::REGULAR, 15.0 * s);
            let x = inside.x - (w + 4.0 * s - inside.w).max(0.0);
            let end = ui::label(ui, &shown, ui::REGULAR, 15.0, x, mid, r.on_surface, inside);
            ui.scene.push_solid(Rect::new(end + 1.0 * s, mid - 9.0 * s, 2.0 * s, 18.0 * s), 1.0 * s, r.primary);
        }
        ui::pill_button(ui, "ask:no", no, None, t("Cancel"), false);
        ui::pill_button(ui, "ask:ok", ok, None, t("OK"), true);
        if e < 1.0 {
            ui.scene.fade_from(start, e);
            ui.scene.transform_from(start, (card.x + card.w * 0.5, card.y + card.h * 0.5), 0.94 + 0.06 * e, 0.0, 0.0);
        }
    }

    pub fn event(&mut self, cx: &mut Cx, area: Rect, ev: &Ev) -> Asked {
        let [card, _, no, ok] = self.layout(area, cx.scale);
        cx.redraw();
        let done = |text: &str| if text.trim().is_empty() { Asked::No } else { Asked::Text(text.to_string()) };
        match ev {
            Ev::Up { x, y, button } if *button == BTN_LEFT => {
                if ok.contains(*x, *y) {
                    return done(&self.text);
                }
                if no.contains(*x, *y) {
                    return Asked::Close;
                }
            }
            Ev::Down { x, y, .. } if !card.contains(*x, *y) => return Asked::Close,
            Ev::Key(k) => match k.sym {
                sym::ESCAPE => return Asked::Close,
                sym::RETURN | sym::KP_ENTER => return done(&self.text),
                sym::BACKSPACE => drop(self.text.pop()),
                _ if self.text.len() < 400 => self.text.extend(k.text.chars().filter(|c| !c.is_control())),
                _ => {}
            },
            _ => {}
        }
        Asked::No
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typing_narrows_the_list() {
        let c = |label: &str, find: &str| Choice { label: label.into(), id: String::new(), find: find.into(), on: false, dots: Vec::new() };
        let mut p = Picker::new(Rect::new(20.0, 100.0, 400.0, 56.0), vec![c("Warsaw (Europe)", "Poland"), c("Paris (Europe)", "France"), c("Lima (America)", "Peru")]);
        p.query = "euro pol".into();
        p.search();
        assert_eq!(p.shown, vec![0]);
        p.query = "EUROPE".into();
        p.search();
        assert_eq!(p.shown, vec![0, 1]);
        p.query = "zzz".into();
        p.search();
        assert!(p.shown.is_empty());
    }
}
