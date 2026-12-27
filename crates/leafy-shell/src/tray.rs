//! System tray: the StatusNotifierItem icons apps put in the bar (Glitter's
//! `SystemTray` popup). The compositor's D-Bus host (`leafy-compositor`
//! `tray.rs`) fills `items` and menus; clicks queue `requests` it carries
//! back to the apps.
//!
//! The flyout is Glitter's: a row of 48 px round tiles with 28 px icons
//! (hover 1.06, press 0.88 springs), and below it the item's menu with a
//! back row for submenus. It grows out of the bar's tray chip (`morph`).

use crate::morph::Morph;
use leafy_core::layout::Rect;
use leafy_core::theme::Theme;
use leafy_core::Color;
use leafy_render::png::Image;
use leafy_render::{Scene, TextEngine, TextQuad};
use std::sync::Arc;
use std::time::Instant;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Status {
    #[default]
    Active,
    /// Nothing to show: hidden (KDE does the same).
    Passive,
    NeedsAttention,
}

impl Status {
    pub fn parse(s: &str) -> Self {
        match s {
            "Passive" => Status::Passive,
            "NeedsAttention" => Status::NeedsAttention,
            _ => Status::Active,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct TrayItem {
    /// Bus name and object path: "org.kde.StatusNotifierItem-1-1/StatusNotifierItem".
    pub key: String,
    pub id: String,
    pub title: String,
    /// Theme icon name or absolute path.
    pub icon: String,
    /// `IconPixmap`, when the app sends pixels instead of a name.
    pub pixmap: Option<Arc<Image>>,
    pub status: Status,
    /// A click opens the menu, not the app.
    pub item_is_menu: bool,
    pub has_menu: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Toggle {
    #[default]
    None,
    Check(bool),
    Radio(bool),
}

/// One `com.canonical.dbusmenu` entry.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct MenuItem {
    pub id: i32,
    pub label: String,
    pub enabled: bool,
    pub visible: bool,
    pub separator: bool,
    pub toggle: Toggle,
    pub submenu: bool,
    pub children: Vec<MenuItem>,
}

impl MenuItem {
    /// The label without GTK/Qt mnemonics ("_Open" → "Open", "__" → "_").
    pub fn clean_label(raw: &str) -> String {
        let mut out = String::with_capacity(raw.len());
        let mut chars = raw.chars().peekable();
        while let Some(c) = chars.next() {
            if c == '_' {
                if chars.peek() == Some(&'_') {
                    chars.next();
                    out.push('_');
                }
                continue;
            }
            out.push(c);
        }
        out
    }

    fn find(items: &[MenuItem], id: i32) -> Option<&MenuItem> {
        for item in items {
            if item.id == id {
                return Some(item);
            }
            if let Some(found) = MenuItem::find(&item.children, id) {
                return Some(found);
            }
        }
        None
    }

    fn find_mut(items: &mut [MenuItem], id: i32) -> Option<&mut MenuItem> {
        for item in items {
            if item.id == id {
                return Some(item);
            }
            if let Some(found) = MenuItem::find_mut(&mut item.children, id) {
                return Some(found);
            }
        }
        None
    }
}

/// What the shell asks the apps for.
#[derive(Clone, Debug, PartialEq)]
pub enum Request {
    /// Left click: the app's main action.
    Activate { key: String, x: i32, y: i32 },
    /// Middle click.
    Secondary { key: String, x: i32, y: i32 },
    /// Fetch the item's menu.
    OpenMenu { key: String },
    /// Fetch a submenu the app fills lazily.
    SubMenu { key: String, id: i32 },
    /// A menu entry was picked.
    MenuEvent { key: String, id: i32 },
}

pub struct OpenMenu {
    pub key: String,
    pub root: Vec<MenuItem>,
    /// Submenus entered, outermost first.
    pub stack: Vec<i32>,
    pub loading: bool,
    /// When the shown entries arrived (their cascade starts there).
    pub opened: Instant,
}

impl OpenMenu {
    /// The entries on screen: the root or the innermost submenu.
    pub fn current(&self) -> &[MenuItem] {
        match self.stack.last() {
            Some(id) => MenuItem::find(&self.root, *id).map_or(&[][..], |m| &m.children[..]),
            None => &self.root,
        }
    }
}

#[derive(Default)]
pub struct Tray {
    pub items: Vec<TrayItem>,
    pub requests: Vec<Request>,
    pub menu: Option<OpenMenu>,
    /// The flyout growing out of the bar chip / folding back into it.
    pub morph: Option<Morph>,
    /// Bumped on every change, so the bar repaints the chip.
    pub generation: u64,
    /// Whether the flyout was open at the last paint (opening and closing
    /// start the morph).
    pub was_open: bool,
}

impl Tray {
    /// Items worth showing (not `Passive`).
    pub fn shown(&self) -> impl Iterator<Item = (usize, &TrayItem)> {
        self.items.iter().enumerate().filter(|(_, i)| i.status != Status::Passive)
    }

    pub fn upsert(&mut self, item: TrayItem) {
        match self.items.iter_mut().find(|i| i.key == item.key) {
            Some(old) => *old = item,
            None => self.items.push(item),
        }
        self.generation += 1;
    }

    pub fn remove(&mut self, key: &str) {
        self.items.retain(|i| i.key != key);
        if self.menu.as_ref().is_some_and(|m| m.key == key) {
            self.menu = None;
        }
        self.generation += 1;
    }

    /// A menu (or a submenu, `parent` ≠ 0) arrived.
    pub fn set_menu(&mut self, key: &str, parent: i32, items: Vec<MenuItem>) {
        let Some(menu) = self.menu.as_mut().filter(|m| m.key == key) else { return };
        if parent == 0 {
            if menu.loading {
                menu.opened = Instant::now();
            }
            menu.root = items;
            menu.loading = false;
            // Entries can vanish on refresh: leave submenus that went away.
            while let Some(&id) = menu.stack.last() {
                if MenuItem::find(&menu.root, id).is_some() {
                    break;
                }
                menu.stack.pop();
            }
        } else if let Some(sub) = MenuItem::find_mut(&mut menu.root, parent) {
            sub.children = items;
        }
        self.generation += 1;
    }

    /// Open (or close, when it is open) item `index`'s menu.
    pub fn toggle_menu(&mut self, index: usize) {
        let Some(item) = self.items.get(index) else { return };
        if self.menu.as_ref().is_some_and(|m| m.key == item.key) {
            self.menu = None;
            return;
        }
        if !item.has_menu {
            return;
        }
        let key = item.key.clone();
        self.menu = Some(OpenMenu { key: key.clone(), root: Vec::new(), stack: Vec::new(), loading: true, opened: Instant::now() });
        self.requests.push(Request::OpenMenu { key });
    }

    /// A menu entry was clicked. `true` when the tray should close.
    pub fn pick(&mut self, id: i32) -> bool {
        let Some(menu) = self.menu.as_mut() else { return false };
        let Some(item) = menu.current().iter().find(|m| m.id == id).cloned() else { return false };
        if !item.enabled || item.separator {
            return false;
        }
        if item.submenu {
            menu.stack.push(id);
            menu.opened = Instant::now();
            if item.children.is_empty() {
                self.requests.push(Request::SubMenu { key: menu.key.clone(), id });
            }
            return false;
        }
        self.requests.push(Request::MenuEvent { key: menu.key.clone(), id });
        self.menu = None;
        true
    }

    pub fn back(&mut self) {
        if let Some(menu) = self.menu.as_mut() {
            menu.stack.pop();
            menu.opened = Instant::now();
        }
    }

    /// The menu rows are still cascading in.
    pub fn menu_moving(&self) -> bool {
        self.menu.as_ref().is_some_and(|m| m.opened.elapsed().as_secs_f32() < 0.6)
    }
}

/// Where the flyout and its menu go, under the tray chip (`chip`) of the
/// bar whose bottom is `bar_bottom`, right-aligned with it.
pub fn layout(tray: &Tray, screen: Rect, chip: Rect, bar_bottom: f32, scale: f32) -> (Rect, Option<Rect>) {
    let n = tray.shown().count();
    let tile = 48.0 * scale;
    let gap = 8.0 * scale;
    let pad = 16.0 * scale;
    let row = if n == 0 { 0.0 } else { n as f32 * tile + (n - 1) as f32 * gap };
    let w = (row + pad * 2.0).max(150.0 * scale);
    let h = 80.0 * scale;
    let x = (chip.right() - w).clamp(screen.x + 8.0 * scale, (screen.right() - w - 8.0 * scale).max(screen.x));
    let flyout = crate::pop::place(crate::pop::Pop::Tray, Rect::new(x, bar_bottom + 8.0 * scale, w, h), screen, scale);
    // Over the flyout when there is more room there (a bar at the bottom).
    let (under, over) = (screen.bottom() - flyout.bottom(), flyout.y - screen.y);
    let menu = tray.menu.as_ref().map(|m| {
        let mw = 260.0 * scale;
        let rows = m.current();
        let mut mh = 0.0;
        if !m.stack.is_empty() {
            mh += 55.0 * scale;
        }
        if m.loading && rows.is_empty() {
            mh += 45.0 * scale;
        }
        for item in rows.iter().filter(|i| i.visible) {
            mh += if item.separator { 7.0 } else { 45.0 } * scale;
        }
        let mh = mh.min(440.0 * scale).min(under.max(over) - 16.0 * scale).max(60.0 * scale);
        let mx = (flyout.right() - mw).clamp(screen.x + 8.0 * scale, (screen.right() - mw - 8.0 * scale).max(screen.x));
        Rect::new(mx, if over > under { flyout.y - 8.0 * scale - mh } else { flyout.bottom() + 8.0 * scale }, mw, mh)
    });
    (flyout, menu)
}

/// Hit ids: `trayi:<index>` icons, `traym:<id>` menu rows, `traym:back`.
pub enum TrayHit {
    Icon(usize),
    Menu(i32),
    Back,
}

/// Paint the flyout (and menu). `scale_of(id)`: the spring scale of a hit;
/// `hovered`: the hit under the pointer; `icon_of`: a theme icon by name.
#[allow(clippy::too_many_arguments)]
pub fn paint(
    tray: &Tray,
    flyout: Rect,
    menu_rect: Option<Rect>,
    theme: &Theme,
    text: &mut TextEngine,
    quads: &mut Vec<TextQuad>,
    scene: &mut Scene,
    scale_of: &dyn Fn(&str) -> f32,
    hovered: Option<&str>,
    icon_of: &mut dyn FnMut(&str) -> Option<Arc<Image>>,
    hits: &mut Vec<(String, Rect, TrayHit)>,
    flyout_bg: bool,
    scale: f32,
) {
    if flyout_bg {
        paint_flyout_bg(flyout, 28.0 * scale, theme, scene, scale);
    }
    let n = tray.shown().count();
    if n == 0 {
        quads.clear();
        let label = leafy_core::i18n::t("No icons");
        let w = text.measure(label, 0, 13.0 * scale);
        text.layout(label, 0, 13.0 * scale, flyout.x + (flyout.w - w) * 0.5, flyout.y + flyout.h * 0.5 + 4.5 * scale, theme.roles.on_surface_variant, quads);
        scene.push_text(quads, Some(flyout));
    }
    let tile = 48.0 * scale;
    let gap = 8.0 * scale;
    let mut x = flyout.right() - 16.0 * scale - (n as f32 * tile + n.saturating_sub(1) as f32 * gap);
    let y = flyout.y + (flyout.h - tile) * 0.5;
    for (index, item) in tray.shown() {
        let id = format!("trayi:{index}");
        let r = Rect::new(x, y, tile, tile);
        x += tile + gap;
        hits.push((id.clone(), r, TrayHit::Icon(index)));
        let k = scale_of(&id);
        let (w, h) = (r.w * k, r.h * k);
        let drawn = Rect::new(r.x + (r.w - w) * 0.5, r.y + (r.h - h) * 0.5, w, h);
        let hot = hovered == Some(id.as_str());
        let open = tray.menu.as_ref().is_some_and(|m| m.key == item.key);
        let bg = if open {
            theme.roles.secondary_container
        } else if hot {
            theme.roles.container_highest.with_alpha(0.75)
        } else {
            theme.roles.container_high.with_alpha(0.6)
        };
        scene.push_solid(drawn, if open { drawn.h * 0.3 } else { drawn.h * 0.5 }, bg);
        let is = 28.0 * scale * k;
        let ir = Rect::new(drawn.x + (drawn.w - is) * 0.5, drawn.y + (drawn.h - is) * 0.5, is, is);
        // The theme's icon when it resolves, else the pixels the app sent.
        let image = (if item.icon.is_empty() { None } else { icon_of(&item.icon) }).or_else(|| item.pixmap.clone());
        match image {
            Some(img) => {
                scene.push_image(ir, 0.0, img);
            }
            None => {
                // No icon: the first letter, Glitter's fallback tile.
                let name = if item.title.is_empty() { &item.id } else { &item.title };
                let letter: String = name.chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_default();
                quads.clear();
                let px = 16.0 * scale * k;
                let lw = text.measure(&letter, 1, px);
                text.layout(&letter, 1, px, ir.x + (ir.w - lw) * 0.5, ir.y + ir.h * 0.5 + px * 0.36, theme.roles.on_surface, quads);
                scene.push_text(quads, Some(drawn));
            }
        }
        if item.status == Status::NeedsAttention {
            let d = 9.0 * scale;
            scene.push_solid(Rect::new(drawn.right() - d - 2.0 * scale, drawn.y + 2.0 * scale, d, d), d * 0.5, theme.roles.error);
        }
    }
    let (Some(menu), Some(mr)) = (tray.menu.as_ref(), menu_rect) else { return };
    paint_menu(menu, mr, theme, text, quads, scene, scale_of, hovered, hits, scale);
}

/// One shape in the menu list: a row, or the gap a separator leaves.
enum Shape<'a> {
    Back,
    Row(&'a MenuItem),
    Gap,
}

/// The menu as a list of separate glass shapes, no card under it (M3
/// Expressive grouped list, like `ListRow`): big corners where a group
/// starts and ends, small ones where rows touch; a separator splits the
/// groups; the row under the pointer turns into a pill. The rows cascade
/// in when the menu (or a submenu) opens.
#[allow(clippy::too_many_arguments)]
fn paint_menu(
    menu: &OpenMenu,
    area: Rect,
    theme: &Theme,
    text: &mut TextEngine,
    quads: &mut Vec<TextQuad>,
    scene: &mut Scene,
    scale_of: &dyn Fn(&str) -> f32,
    hovered: Option<&str>,
    hits: &mut Vec<(String, Rect, TrayHit)>,
    scale: f32,
) {
    let row_h = 42.0 * scale;
    let gap = 3.0 * scale;
    let group_gap = 10.0 * scale;
    let (big, small) = (theme.r(21.0 * scale), theme.r(7.0 * scale));
    let rows = menu.current();
    let mut shapes: Vec<Shape> = Vec::new();
    if !menu.stack.is_empty() {
        shapes.push(Shape::Back);
        shapes.push(Shape::Gap);
    }
    for item in rows.iter().filter(|i| i.visible) {
        if item.separator {
            if !matches!(shapes.last(), None | Some(Shape::Gap)) {
                shapes.push(Shape::Gap);
            }
        } else {
            shapes.push(Shape::Row(item));
        }
    }
    while matches!(shapes.last(), Some(Shape::Gap)) {
        shapes.pop();
    }
    if menu.loading && rows.is_empty() {
        let r = Rect::new(area.x, area.y, area.w, row_h);
        scene.push_glass(r, r.h * 0.5, theme.panel_glass(theme.roles.container_high, 0.96));
        quads.clear();
        text.layout(leafy_core::i18n::t("Loading…"), 0, 13.0 * scale, r.x + 16.0 * scale, r.y + r.h * 0.5 + 4.5 * scale, theme.roles.on_surface_variant, quads);
        scene.push_text(quads, Some(r));
        return;
    }
    let age = menu.opened.elapsed().as_secs_f32();
    let mut y = area.y;
    let mut n = 0usize;
    for (i, shape) in shapes.iter().enumerate() {
        let (id, label, hit, enabled, trailing) = match shape {
            Shape::Gap => {
                y += group_gap - gap;
                continue;
            }
            Shape::Back => ("traym:back".to_string(), format!("‹  {}", leafy_core::i18n::t("Back")), TrayHit::Back, true, None),
            Shape::Row(item) => {
                let trailing = match item.toggle {
                    Toggle::Check(true) | Toggle::Radio(true) => Some(crate::iconfont::glyph::CHECK),
                    _ if item.submenu => Some(crate::iconfont::glyph::CARET_RIGHT),
                    _ => None,
                };
                (format!("traym:{}", item.id), item.label.clone(), TrayHit::Menu(item.id), item.enabled, trailing)
            }
        };
        let r = Rect::new(area.x, y, area.w, row_h);
        y += row_h + gap;
        if r.bottom() > area.bottom() + 0.5 {
            break;
        }
        // Where this row sits in its group.
        let first = i == 0 || matches!(shapes[i - 1], Shape::Gap);
        let last = i + 1 == shapes.len() || matches!(shapes[i + 1], Shape::Gap);
        // Cascade: each row 28 ms after the one above, sliding up 10 px.
        let t = ((age - n as f32 * 0.028) / 0.22).clamp(0.0, 1.0);
        n += 1;
        if t <= 0.0 {
            continue;
        }
        let ease = 1.0 - (1.0 - t).powi(3);
        let k = scale_of(&id);
        // Hover springs to 1.025 (`fx_target`): that is the pill's mix too.
        let lit = if enabled && (hovered == Some(id.as_str()) || k < 0.999) { ((k - 1.0).abs() / 0.025).clamp(0.0, 1.0).max(if k < 0.999 { 1.0 } else { 0.0 }) } else { 0.0 };
        let (w, h) = (r.w * k, r.h * k);
        let drawn = Rect::new(r.x + (r.w - w) * 0.5, r.y + (r.h - h) * 0.5 + 10.0 * scale * (1.0 - ease), w, h);
        let pill = drawn.h * 0.5;
        let top = if first { big } else { small };
        let bottom = if last { big } else { small };
        let corners = leafy_render::Corners {
            tl: top + (pill - top) * lit,
            tr: top + (pill - top) * lit,
            br: bottom + (pill - bottom) * lit,
            bl: bottom + (pill - bottom) * lit,
        };
        let start = scene.cmds.len();
        scene.push_glass_corners(drawn, corners, theme.panel_glass(theme.roles.container_high, 0.96));
        if lit > 0.004 {
            scene.push_solid_corners(drawn, corners, theme.roles.primary.with_alpha(0.26 * lit));
        }
        let fg = if enabled { theme.roles.on_surface } else { theme.roles.on_surface.with_alpha(0.42) };
        quads.clear();
        let right = trailing.map_or(0.0, |_| 30.0 * scale);
        let shown = text.fit(&label, 0, 13.5 * scale, drawn.w - 32.0 * scale - right);
        text.layout(&shown, 0, 13.5 * scale, drawn.x + 18.0 * scale, drawn.y + drawn.h * 0.5 + 4.5 * scale, fg, quads);
        scene.push_text(quads, Some(drawn));
        if let Some(glyph) = trailing {
            let s = 14.0 * scale;
            let icon = Rect::new(drawn.right() - 16.0 * scale - s, drawn.y + (drawn.h - s) * 0.5, s, s);
            let color = if glyph == crate::iconfont::glyph::CHECK { theme.roles.primary } else { theme.roles.on_surface_variant };
            crate::iconfont::draw(scene, text, icon, glyph, leafy_core::config::IconWeight::Bold, color);
        }
        if ease < 0.999 {
            scene.fade_from(start, ease);
        }
        if enabled {
            hits.push((id, r, hit));
        }
    }
}

/// The flyout's glass (also at the morphing rect while it opens).
pub fn paint_flyout_bg(rect: Rect, radius: f32, theme: &Theme, scene: &mut Scene, scale: f32) {
    scene.push_shadow_off(rect, 8.0 * scale, radius, Color::BLACK.with_alpha(0.28), 18.0 * scale);
    scene.push_glass(rect, radius, theme.panel_glass(theme.roles.container, 0.96));
}

/// `IconPixmap` (`a(iiay)`, ARGB32 in network byte order): the size closest
/// to `want` px, as RGBA.
pub fn pixmap_to_image(sizes: &[(i32, i32, Vec<u8>)], want: i32) -> Option<Image> {
    let best = sizes
        .iter()
        .filter(|(w, h, data)| *w > 0 && *h > 0 && data.len() >= (*w as usize) * (*h as usize) * 4 && *w <= 512 && *h <= 512)
        .min_by_key(|(w, _, _)| if *w >= want { (0, *w - want) } else { (1, want - *w) })?;
    let (w, h, data) = best;
    let mut rgba = Vec::with_capacity((*w * *h * 4) as usize);
    for px in data.chunks_exact(4).take((*w * *h) as usize) {
        // A R G B → R G B A.
        rgba.extend_from_slice(&[px[1], px[2], px[3], px[0]]);
    }
    Some(Image { width: *w as u32, height: *h as u32, rgba })
}

/// Whether `id` (a hit id) belongs to the tray.
pub fn is_tray_hit(id: &str) -> bool {
    id.starts_with("trayi:") || id.starts_with("traym:")
}

/// Spring targets: Glitter's 1.06 hover / 0.88 press for icons; menu rows
/// only squash a little.
pub fn fx_target(id: &str, hovered: bool, pressed: bool) -> Option<f32> {
    if id.starts_with("trayi:") {
        Some(if pressed { 0.88 } else if hovered { 1.06 } else { 1.0 })
    } else if id.starts_with("traym:") {
        Some(if pressed { 0.96 } else if hovered { 1.025 } else { 1.0 })
    } else {
        None
    }
}

/// The flyout's progress now (1 = open), and whether it is done closing.
pub fn morph_state(tray: &Tray, now: Instant) -> (f32, bool) {
    match tray.morph.as_ref() {
        Some(m) => (m.progress(now), m.closed(now)),
        None => (1.0, false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(key: &str) -> TrayItem {
        TrayItem { key: key.into(), id: key.into(), has_menu: true, ..TrayItem::default() }
    }

    #[test]
    fn mnemonics_are_stripped() {
        assert_eq!(MenuItem::clean_label("_Open"), "Open");
        assert_eq!(MenuItem::clean_label("Save __as"), "Save _as");
    }

    #[test]
    fn menus_open_fill_enter_submenus_and_send_picks() {
        let mut tray = Tray::default();
        tray.upsert(item("a"));
        tray.toggle_menu(0);
        assert_eq!(tray.requests, vec![Request::OpenMenu { key: "a".into() }]);
        tray.requests.clear();
        let sub = MenuItem { id: 2, label: "More".into(), enabled: true, visible: true, submenu: true, ..MenuItem::default() };
        let quit = MenuItem { id: 3, label: "Quit".into(), enabled: true, visible: true, ..MenuItem::default() };
        tray.set_menu("a", 0, vec![sub, quit]);
        assert!(!tray.menu.as_ref().unwrap().loading);
        assert!(!tray.pick(2), "a submenu opens in place");
        assert_eq!(tray.requests, vec![Request::SubMenu { key: "a".into(), id: 2 }]);
        let inner = MenuItem { id: 5, label: "Inner".into(), enabled: true, visible: true, ..MenuItem::default() };
        tray.set_menu("a", 2, vec![inner]);
        assert_eq!(tray.menu.as_ref().unwrap().current().len(), 1);
        tray.back();
        assert_eq!(tray.menu.as_ref().unwrap().current().len(), 2);
        tray.requests.clear();
        assert!(tray.pick(3));
        assert_eq!(tray.requests, vec![Request::MenuEvent { key: "a".into(), id: 3 }]);
        assert!(tray.menu.is_none());
    }

    #[test]
    fn passive_items_hide_and_removal_closes_their_menu() {
        let mut tray = Tray::default();
        tray.upsert(item("a"));
        tray.upsert(TrayItem { status: Status::Passive, ..item("b") });
        assert_eq!(tray.shown().count(), 1);
        tray.toggle_menu(0);
        tray.remove("a");
        assert!(tray.menu.is_none());
        assert_eq!(tray.items.len(), 1);
    }

    #[test]
    fn pixmaps_pick_the_nearest_size_and_turn_argb_into_rgba() {
        let small = (16, 16, vec![0xff, 0x10, 0x20, 0x30].repeat(256));
        let big = (32, 32, vec![0x80, 1, 2, 3].repeat(1024));
        let img = pixmap_to_image(&[small, big], 28).unwrap();
        assert_eq!((img.width, img.height), (32, 32));
        assert_eq!(&img.rgba[..4], &[1, 2, 3, 0x80]);
    }
}
