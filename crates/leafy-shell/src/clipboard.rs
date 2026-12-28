//! Clipboard and emoji: a card of its own by the pointer (Super+V,
//! Super+.). What was copied lies as notes in two columns, the emoji are the
//! on-screen keyboard's; what is chosen goes straight into the app.

use crate::emojipad::{EmojiPad, KINDS};
use crate::iconfont::{self, glyph};
use leafy_core::i18n::t;
use leafy_core::layout::Rect;
use leafy_core::theme::Theme;
use leafy_core::Color;
use leafy_render::{Corners, Scene, TextEngine, TextQuad};
use std::time::Instant;

const W: f32 = 404.0;
const H: f32 = 484.0;
const PAD: f32 = 14.0;
const LINE: f32 = 18.0;
const LINES: usize = 7;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    #[default]
    Clips,
    Emoji,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    Tab(Tab),
    Clear,
    Kind(usize),
    /// A note, by its number in the history.
    Note(usize),
    /// The cross on it.
    Drop(usize),
    Emoji,
    Chrome,
    Outside,
}

struct Note {
    clip: usize,
    /// Where it lies when nothing is scrolled, from the list's corner.
    rect: Rect,
    lines: Vec<String>,
    sign: char,
    about: String,
    color: Option<Color>,
}

#[derive(Clone, Copy)]
struct Press {
    hit: Hit,
    from: f32,
    y: f32,
    at: Instant,
    moved: bool,
}

#[derive(Default)]
pub struct ClipPanel {
    pub open: bool,
    pub tab: Tab,
    pub query: String,
    /// The pointer when it opened; `None`: the middle of the bottom.
    pub at: Option<(f32, f32)>,
    /// Opened from its element on a bar: hangs off it as the others do.
    pub bar: bool,
    pub fx: crate::pop::PopFx,
    pub emoji: EmojiPad,
    notes: Vec<Note>,
    tall: f32,
    scroll: f32,
    speed: f32,
    selected: usize,
    pub hover: Option<Hit>,
    press: Option<Press>,
    /// Copied to be put into the app once the clipboard has it; `true`: not
    /// something to remember.
    pub paste: Option<(String, Instant, bool)>,
}

struct Layout {
    panel: Rect,
    tabs: [Rect; 2],
    clear: Rect,
    field: Option<Rect>,
    list: Rect,
    kinds: Rect,
}

fn shift(r: Rect, dx: f32, dy: f32) -> Rect {
    Rect::new(r.x + dx, r.y + dy, r.w, r.h)
}

impl ClipPanel {
    pub fn visible(&self) -> bool {
        self.open || self.fx.frame(self.open).alpha > 0.004
    }

    pub fn show(&mut self, tab: Tab, at: Option<(f32, f32)>) {
        self.open = true;
        self.at = at;
        self.bar = false;
        self.hover = None;
        self.press = None;
        self.query.clear();
        self.turn(tab);
    }

    pub fn close(&mut self) {
        self.open = false;
        self.press = None;
    }

    pub fn turn(&mut self, tab: Tab) {
        self.tab = tab;
        self.query.clear();
        (self.scroll, self.speed, self.selected) = (0.0, 0.0, 0);
        self.emoji.find("");
        if tab == Tab::Emoji {
            self.emoji.open();
        }
    }

    fn layout(&self, screen: Rect, s: f32) -> Layout {
        let (w, h) = ((W * s).min(screen.w - 24.0 * s), (H * s).min(screen.h - 24.0 * s));
        let edge = 12.0 * s;
        let (x, y) = match self.at {
            // By the pointer: under it, above it where there is no room.
            Some((x, y)) => (x - w * 0.5, if y + 14.0 * s + h > screen.bottom() - edge && y - 14.0 * s - h >= screen.y + edge { y - 14.0 * s - h } else { y + 14.0 * s }),
            None => (screen.x + (screen.w - w) * 0.5, screen.bottom() - h - 40.0 * s),
        };
        let panel = Rect::new(
            x.min(screen.right() - edge - w).max(screen.x + edge).round(),
            y.min(screen.bottom() - edge - h).max(screen.y + edge).round(),
            w,
            h,
        );
        let panel = if self.bar { crate::pop::place(crate::pop::Pop::Clips, panel, screen, s) } else { panel };
        let pad = PAD * s;
        let bar = 40.0 * s;
        let clear = Rect::new(panel.right() - pad - bar, panel.y + pad, bar, bar);
        let gap = 3.0 * s;
        let tab = (clear.x - 8.0 * s - panel.x - pad - gap) * 0.5;
        let tabs = [0.0, 1.0].map(|i| Rect::new(panel.x + pad + i * (tab + gap), panel.y + pad, tab, bar));
        let mut top = panel.y + pad + bar + 12.0 * s;
        let inner = panel.w - pad * 2.0;
        let field = (self.tab == Tab::Emoji || !self.query.is_empty()).then(|| {
            let f = Rect::new(panel.x + pad, top, inner, 38.0 * s);
            top = f.bottom() + 10.0 * s;
            f
        });
        let kinds = Rect::new(panel.x + pad, panel.bottom() - pad - 38.0 * s, inner, 38.0 * s);
        let end = if self.tab == Tab::Emoji { kinds.y - 8.0 * s } else { panel.bottom() - pad };
        Layout { panel, tabs, clear, field, list: Rect::new(panel.x + pad, top, inner, end - top), kinds }
    }

    fn kind_rect(l: &Layout, i: usize) -> Rect {
        let w = l.kinds.w / KINDS.len() as f32;
        Rect::new(l.kinds.x + i as f32 * w, l.kinds.y, w, l.kinds.h)
    }

    /// Lay out what is shown now: after opening, typing and every change of
    /// the history.
    pub fn arrange(&mut self, clips: &[String], text: &TextEngine, screen: Rect, s: f32) {
        let l = self.layout(screen, s);
        self.emoji.place(l.list, 44.0 * s);
        self.notes.clear();
        if self.tab == Tab::Emoji {
            return;
        }
        let q = self.query.to_lowercase();
        let gap = 6.0 * s;
        let w = (l.list.w - gap) * 0.5;
        let mut ends = [0.0f32; 2];
        for (clip, all) in clips.iter().enumerate().filter(|(_, c)| q.is_empty() || c.to_lowercase().contains(&q)) {
            // (Enough for seven lines, whatever was copied.)
            let start: String = all.trim_start_matches(['\n', '\r']).chars().take(600).collect();
            let lines = crate::notify::wrap_lines(text, &start, 0, 13.5 * s, w - 24.0 * s, LINES);
            let one = all.trim();
            let link = !one.contains(char::is_whitespace) && (one.starts_with("https://") || one.starts_with("http://"));
            let color = crate::search::parse_color(one).map(|(r, g, b)| Color::rgb(r, g, b));
            let rows = all.trim_end().lines().count();
            let (sign, about) = if link {
                (glyph::GLOBE, t("Link").to_string())
            } else if color.is_some() {
                (glyph::PALETTE, t("Color").to_string())
            } else if rows > 1 {
                (glyph::CLIPBOARD, format!("{rows} {}", t("lines")))
            } else {
                (glyph::CLIPBOARD, t("Text").to_string())
            };
            let h = 12.0 * s + lines.len().max(1) as f32 * LINE * s + 34.0 * s;
            let col = (ends[1] < ends[0]) as usize;
            let rect = Rect::new(col as f32 * (w + gap), ends[col], w, h);
            ends[col] += h + gap;
            self.notes.push(Note { clip, rect, lines, sign, about, color });
        }
        self.tall = ends[0].max(ends[1]) - gap;
        self.selected = self.selected.min(self.notes.len().saturating_sub(1));
        self.scroll = self.scroll.clamp(0.0, (self.tall - l.list.h).max(0.0));
    }

    fn cross(at: Rect, s: f32) -> Rect {
        Rect::new(at.right() - 34.0 * s, at.bottom() - 34.0 * s, 34.0 * s, 34.0 * s)
    }

    pub fn panel(&self, screen: Rect, s: f32) -> Rect {
        self.layout(screen, s).panel
    }

    pub fn hit(&self, screen: Rect, s: f32, x: f32, y: f32) -> Hit {
        let l = self.layout(screen, s);
        if !l.panel.contains(x, y) {
            return Hit::Outside;
        }
        for (r, tab) in l.tabs.iter().zip([Tab::Clips, Tab::Emoji]) {
            if r.contains(x, y) {
                return Hit::Tab(tab);
            }
        }
        if self.tab == Tab::Emoji {
            if let Some(i) = (0..KINDS.len()).find(|i| Self::kind_rect(&l, *i).contains(x, y)) {
                return Hit::Kind(i);
            }
            return if l.list.contains(x, y) { Hit::Emoji } else { Hit::Chrome };
        }
        if l.clear.contains(x, y) && !self.notes.is_empty() {
            return Hit::Clear;
        }
        if l.list.contains(x, y) {
            for n in &self.notes {
                let r = shift(n.rect, l.list.x, l.list.y - self.scroll);
                if r.contains(x, y) {
                    return if Self::cross(r, s).contains(x, y) { Hit::Drop(n.clip) } else { Hit::Note(n.clip) };
                }
            }
        }
        Hit::Chrome
    }

    pub fn is_pressed(&self) -> bool {
        self.press.is_some()
    }

    /// Notes and emoji act when let go: until then it may be a scroll.
    pub fn press(&mut self, hit: Hit, x: f32, y: f32, now: Instant) {
        self.speed = 0.0;
        if hit == Hit::Emoji {
            self.emoji.press(0, x, y, now);
        }
        self.press = Some(Press { hit, from: y, y, at: now, moved: false });
    }

    pub fn motion(&mut self, screen: Rect, s: f32, x: f32, y: f32, now: Instant) {
        let l = self.layout(screen, s);
        self.emoji.motion(0, x, y, now);
        let Some(p) = self.press.as_mut() else {
            self.hover = Some(self.hit(screen, s, x, y));
            self.emoji.over = (self.hover == Some(Hit::Emoji)).then_some((x, y));
            return;
        };
        p.moved |= (y - p.from).abs() > 9.0 * s;
        if p.moved && self.tab == Tab::Clips {
            let dt = now.duration_since(p.at).as_secs_f32().max(0.004);
            self.speed = self.speed * 0.6 + (p.y - y) / dt * 0.4;
            self.scroll = (self.scroll + p.y - y).clamp(0.0, (self.tall - l.list.h).max(0.0));
        }
        (p.y, p.at) = (y, now);
    }

    /// Let go: what was tapped, and the emoji when it was one.
    pub fn release(&mut self, x: f32, y: f32, now: Instant) -> Option<(Hit, Option<String>)> {
        let p = self.press.take()?;
        if p.hit == Hit::Emoji {
            return self.emoji.release(0, x, y, now).map(|e| (Hit::Emoji, Some(e)));
        }
        if p.moved {
            if now.duration_since(p.at).as_secs_f32() > 0.08 {
                self.speed = 0.0;
            }
            return None;
        }
        Some((p.hit, None))
    }

    pub fn wheel(&mut self, notches: f32, screen: Rect, s: f32) {
        if self.tab == Tab::Emoji {
            return self.emoji.wheel(notches);
        }
        let list = self.layout(screen, s).list.h;
        self.scroll = (self.scroll + notches * 60.0 * s).clamp(0.0, (self.tall - list).max(0.0));
    }

    /// Arrows: the note beside or below, the next emoji.
    pub fn step(&mut self, dx: i32, dy: i32, screen: Rect, s: f32) {
        if self.tab == Tab::Emoji {
            return self.emoji.step(dx, dy);
        }
        let Some(now) = self.notes.get(self.selected).map(|n| n.rect) else { return };
        let list = self.layout(screen, s).list.h;
        let mid = |r: Rect| (r.x + r.w * 0.5, r.y + r.h * 0.5);
        let from = mid(now);
        let far = |r: Rect| {
            let to = mid(r);
            let (ax, ay) = (to.0 - from.0, to.1 - from.1);
            let (along, off) = if dx != 0 { (ax * dx as f32, ay.abs()) } else { (ay * dy as f32, ax.abs() * 4.0) };
            (along > 1.0).then_some(along + off)
        };
        let best = self.notes.iter().enumerate().filter_map(|(i, n)| far(n.rect).map(|d| (i, d))).min_by(|a, b| a.1.total_cmp(&b.1));
        if let Some((i, _)) = best {
            self.selected = i;
            let r = self.notes[i].rect;
            self.scroll = self.scroll.min(r.y).max(r.bottom() - list).clamp(0.0, (self.tall - list).max(0.0));
        }
    }

    /// The note chosen with the arrows.
    pub fn chosen(&self) -> Option<usize> {
        self.notes.get(self.selected).map(|n| n.clip)
    }

    pub fn is_moving(&self) -> bool {
        self.fx.is_moving() || self.press.is_none() && self.speed.abs() > 20.0 || self.emoji.is_moving()
    }

    pub fn tick(&mut self, dt: f32, screen: Rect, s: f32, animate: bool) -> bool {
        self.fx.sync(self.open, animate);
        let moving = self.fx.advance(dt) | self.is_moving();
        if !self.visible() {
            self.emoji.sleep();
            self.notes = Vec::new();
            return moving;
        }
        self.emoji.tick(dt);
        if self.press.is_none() && self.speed.abs() > 20.0 {
            let most = (self.tall - self.layout(screen, s).list.h).max(0.0);
            self.scroll = (self.scroll + self.speed * dt).clamp(0.0, most);
            self.speed *= (-dt * 3.2).exp();
        }
        moving
    }
}

#[allow(clippy::too_many_arguments)]
pub fn paint(p: &ClipPanel, screen: Rect, theme: &Theme, text: &mut TextEngine, quads: &mut Vec<TextQuad>, scene: &mut Scene, s: f32, weight: leafy_core::config::IconWeight) {
    if !p.visible() {
        return;
    }
    let l = p.layout(screen, s);
    let r = &theme.roles;
    let pop = p.fx.frame(p.open);
    let start = scene.cmds.len();
    let corner = 30.0 * s;
    scene.push_shadow_off(l.panel, 8.0 * s, corner, Color::BLACK.with_alpha(0.28), 18.0 * s);
    scene.push_glass(l.panel, corner, crate::panel_glass(theme, r.container, 0.92));
    let mut write = |scene: &mut Scene, text: &mut TextEngine, what: &str, font: u8, px: f32, x: f32, y: f32, ink: Color, clip: Rect| {
        quads.clear();
        text.layout(what, font, px, x, y, ink, quads);
        scene.push_text(quads, Some(clip));
    };

    for (i, (rect, (tab, sign, name))) in l.tabs.iter().zip([(Tab::Clips, glyph::CLIPBOARD, "Clipboard"), (Tab::Emoji, '\u{e436}', "Emoji")]).enumerate() {
        let on = p.tab == tab;
        let (out, inner) = (rect.h * 0.5, 6.0 * s);
        let shape = match (on, i) {
            (true, _) => Corners::uniform(rect.h * 0.3),
            (_, 0) => Corners { tl: out, bl: out, tr: inner, br: inner },
            _ => Corners { tl: inner, bl: inner, tr: out, br: out },
        };
        let hover = p.hover == Some(Hit::Tab(tab));
        let (bg, fg) = if on { (r.primary, r.on_primary) } else { (if hover { r.container_highest } else { theme.control() }, r.on_surface) };
        crate::pane(scene, theme, *rect, shape, bg);
        let name = t(name);
        let (ic, px) = (19.0 * s, 14.0 * s);
        let w = text.measure(name, 1, px);
        let x = rect.x + (rect.w - ic - 8.0 * s - w) * 0.5;
        iconfont::draw(scene, text, Rect::new(x, rect.y + (rect.h - ic) * 0.5, ic, ic), sign, weight, fg);
        write(scene, text, name, 1, px, x + ic + 8.0 * s, rect.y + rect.h * 0.5 + px * 0.36, fg, *rect);
    }
    if p.tab == Tab::Clips && !p.notes.is_empty() {
        let hover = p.hover == Some(Hit::Clear);
        crate::pane(scene, theme, l.clear, Corners::uniform(l.clear.h * 0.5), if hover { r.container_highest } else { theme.control() });
        let ic = 19.0 * s;
        iconfont::draw(scene, text, Rect::new(l.clear.x + (l.clear.w - ic) * 0.5, l.clear.y + (l.clear.h - ic) * 0.5, ic, ic), leafy_apps::icon::TRASH, weight, r.on_surface);
    }
    if let Some(f) = l.field {
        crate::pane(scene, theme, f, Corners::uniform(f.h * 0.5), theme.control());
        let ic = 17.0 * s;
        iconfont::draw(scene, text, Rect::new(f.x + 13.0 * s, f.y + (f.h - ic) * 0.5, ic, ic), leafy_apps::icon::MAGNIFYING_GLASS, weight, r.on_surface_variant);
        let (x, y, px) = (f.x + 40.0 * s, f.y + f.h * 0.5 + 5.0 * s, 14.0 * s);
        if p.query.is_empty() {
            write(scene, text, t("Search"), 0, px, x, y, r.on_surface_variant, f);
        } else {
            write(scene, text, &p.query, 0, px, x, y, r.on_surface, f);
            let w = text.measure(&p.query, 0, px);
            scene.push_solid(Rect::new(x + w + 2.0 * s, f.y + 10.0 * s, 2.0 * s, f.h - 20.0 * s), s, r.primary);
        }
    }

    let nothing = |scene: &mut Scene, text: &mut TextEngine, quads: &mut Vec<TextQuad>, sign: char, what: &str| {
        let ic = 40.0 * s;
        let (cx, cy) = (l.list.x + l.list.w * 0.5, l.list.y + l.list.h * 0.5);
        iconfont::draw(scene, text, Rect::new(cx - ic * 0.5, cy - ic, ic, ic), sign, weight, r.on_surface_variant.with_alpha(0.7));
        let px = 14.0 * s;
        let w = text.measure(what, 0, px);
        quads.clear();
        text.layout(what, 0, px, cx - w * 0.5, cy + 24.0 * s, r.on_surface_variant, quads);
        scene.push_text(quads, Some(l.list));
    };
    if p.tab == Tab::Emoji {
        p.emoji.paint(scene, r.on_surface.with_alpha(0.14));
        if p.emoji.is_empty() {
            nothing(scene, text, quads, leafy_apps::icon::MAGNIFYING_GLASS, t("Nothing found"));
        }
        for (i, (sign, _)) in KINDS.iter().enumerate() {
            let cell = ClipPanel::kind_rect(&l, i);
            let on = p.emoji.kind == i && p.query.is_empty();
            let d = cell.h;
            let disc = Rect::new(cell.x + (cell.w - d) * 0.5, cell.y, d, d);
            if on {
                crate::pane(scene, theme, disc, Corners::uniform(d * 0.3), r.primary_container);
            } else if p.hover == Some(Hit::Kind(i)) {
                scene.push_solid(disc, d * 0.5, r.on_surface.with_alpha(0.1));
            }
            let ic = 21.0 * s;
            iconfont::draw_material(scene, text, Rect::new(disc.x + (d - ic) * 0.5, disc.y + (d - ic) * 0.5, ic, ic), *sign, on, if on { r.on_primary_container } else { r.on_surface_variant });
        }
    } else if p.notes.is_empty() {
        nothing(scene, text, quads, glyph::CLIPBOARD, t(if p.query.is_empty() { "Nothing copied yet" } else { "Nothing found" }));
    } else {
        let body = scene.cmds.len();
        for (i, n) in p.notes.iter().enumerate() {
            let at = shift(n.rect, l.list.x, l.list.y - p.scroll);
            if at.bottom() < l.list.y || at.y > l.list.bottom() {
                continue;
            }
            let held = p.press.is_some_and(|q| !q.moved && q.hit == Hit::Note(n.clip));
            let hover = matches!(p.hover, Some(Hit::Note(c) | Hit::Drop(c)) if c == n.clip);
            let chosen = i == p.selected;
            let fill = if held || hover { r.container_highest } else if chosen { theme.control().mix(r.primary_container, 0.6) } else { theme.control() };
            crate::pane(scene, theme, at, Corners::uniform(18.0 * s), fill);
            // (Its text by itself is cut at the list's edge too.)
            let shown = Rect::new(at.x, at.y.max(l.list.y), at.w, at.bottom().min(l.list.bottom()) - at.y.max(l.list.y));
            for (k, line) in n.lines.iter().enumerate() {
                write(scene, text, line, 0, 13.5 * s, at.x + 12.0 * s, at.y + 12.0 * s + (k as f32 + 0.76) * LINE * s, r.on_surface, shown);
            }
            let foot = at.bottom() - 17.0 * s;
            let ic = 14.0 * s;
            let place = Rect::new(at.x + 12.0 * s, foot - ic * 0.5, ic, ic);
            match n.color {
                Some(c) => scene.push_solid(place, ic * 0.5, c),
                None => iconfont::draw_part(scene, text, place, n.sign, weight, r.primary, shown),
            }
            write(scene, text, &n.about, 0, 11.5 * s, place.right() + 6.0 * s, foot + 4.0 * s, r.on_surface_variant, shown);
            let cross = ClipPanel::cross(at, s);
            let on = p.hover == Some(Hit::Drop(n.clip));
            let ic = if on { 15.0 * s } else { 13.0 * s };
            let mid = (cross.x + cross.w * 0.5, foot);
            iconfont::draw_part(scene, text, Rect::new(mid.0 - ic * 0.5, mid.1 - ic * 0.5, ic, ic), glyph::X, weight, if on { r.error } else { r.on_surface_variant }, shown);
        }
        scene.clip_from(body, l.list);
    }
    let origin = p.at.map_or((l.panel.x + l.panel.w * 0.5, l.panel.bottom()), |a| (a.0.clamp(l.panel.x, l.panel.right()), a.1.clamp(l.panel.y, l.panel.bottom())));
    crate::pop::PopFx::apply(pop, scene, start, origin, -crate::pop::SLIDE * s);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_lie_in_two_columns_and_can_be_found_pressed_and_dropped() {
        let (screen, text) = (Rect::new(0.0, 0.0, 1600.0, 900.0), TextEngine::new(512));
        let clips: Vec<String> = ["one", "two\nlines", "https://example.org", "#ff8800"].map(String::from).into();
        let mut p = ClipPanel::default();
        p.show(Tab::Clips, Some((1590.0, 890.0)));
        p.arrange(&clips, &text, screen, 1.0);
        let l = p.layout(screen, 1.0);
        assert!(l.panel.right() <= 1600.0 && l.panel.bottom() <= 900.0);
        assert_eq!((p.notes[0].rect.x, p.notes[0].rect.y, p.notes[1].rect.y), (0.0, 0.0, 0.0));
        assert!(p.notes[1].rect.x > 0.0 && p.notes[3].color.is_some());
        let at = shift(p.notes[1].rect, l.list.x, l.list.y);
        let hit = p.hit(screen, 1.0, at.x + 5.0, at.y + 5.0);
        assert_eq!(hit, Hit::Note(1));
        assert_eq!(p.hit(screen, 1.0, at.right() - 5.0, at.bottom() - 5.0), Hit::Drop(1));
        let now = Instant::now();
        p.press(hit, at.x, at.y, now);
        p.motion(screen, 1.0, at.x, at.y + 40.0, now);
        assert_eq!(p.release(at.x, at.y + 40.0, now), None, "a scroll chooses nothing");
        p.step(1, 0, screen, 1.0);
        assert_eq!(p.chosen(), Some(1));
        p.query = "EXAMPLE".into();
        p.arrange(&clips, &text, screen, 1.0);
        assert_eq!(p.chosen(), Some(2));
    }
}
